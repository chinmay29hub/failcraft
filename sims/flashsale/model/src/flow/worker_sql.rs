//! Timed worker purchases on order stores with a SQL fault timeline.

use std::collections::{BTreeMap, VecDeque};

use failcraft_schema::{Broker, KafkaConsumer, OffsetCommit};

use super::faults::Effect;
use super::server::{backoff_mean_s, service};
use crate::validate::Topology;

pub(super) fn supports_worker(topo: &Topology, index: usize) -> bool {
    let worker = &topo.workers[index];
    worker.pooler.is_none()
        && topo.k8s.managing_worker(index).is_none()
        && topo
            .workers
            .iter()
            .filter(|w| w.queue == worker.queue)
            .count()
            == 1
}

fn ticks(seconds: f64, dt_s: f64) -> usize {
    ((seconds / dt_s).ceil() as usize).max(1)
}

#[derive(Clone, Copy)]
pub(super) struct Delivery {
    pub(super) mass: [f64; 2], // fresh, duplicate
    attempts: u32,
    started: usize,
}

impl Delivery {
    pub(super) fn total(self) -> f64 {
        self.mass.iter().sum()
    }
}

#[derive(Clone, Copy)]
struct Purchase {
    delivery: Delivery,
    tries: usize,
    queued: usize,
    committing: bool,
}

#[derive(Default)]
pub(super) struct Results {
    pub(super) committed: [f64; 2],
    pub(super) latency_s: f64,
    pub(super) unavailable: f64,
    pub(super) timed_out: f64,
    pub(super) failed: f64,
    pub(super) dead_letters: f64,
    pub(super) redelivered: [f64; 2],
}

pub(super) struct WorkerSql {
    pub(super) box_ix: usize,
    dt_s: f64,
    insert_s: f64,
    commit_s: f64,
    slots: f64,
    timeout: usize,
    backoffs: Vec<usize>,
    generation: usize,
    processing: BTreeMap<usize, Vec<Delivery>>,
    waiting: VecDeque<Purchase>,
    active: BTreeMap<usize, Vec<Purchase>>,
    retries: BTreeMap<usize, Vec<Purchase>>,
    redeliver_at: BTreeMap<usize, Vec<Delivery>>,
    redeliver_ready: VecDeque<Delivery>,
}

impl WorkerSql {
    pub(super) fn new(topo: &Topology, index: usize, dt_s: f64) -> Option<Self> {
        let worker = &topo.workers[index];
        if !supports_worker(topo, index)
            || !(super::async_sql::has_fault(topo, worker.db)
                || (super::queue::has_worker_restart(topo, index)
                    && super::queue::supports_paid_restart(topo, index)))
            || topo.relays.iter().any(|relay| relay.queue == worker.queue)
        {
            return None;
        }
        let store = &topo.stores[worker.db];
        let (insert, commit) = crate::sql::times(&store.cfg);
        Some(Self {
            box_ix: store.box_ix,
            dt_s,
            insert_s: service(insert).mean_s,
            commit_s: service(commit).mean_s,
            slots: f64::from(worker.cfg.replicas * worker.cfg.pool_size),
            timeout: ticks(f64::from(worker.cfg.db_timeout_ms) / 1e3, dt_s),
            backoffs: (1..worker.cfg.retry.max_attempts as usize)
                .map(|try_ix| {
                    ticks(
                        backoff_mean_s(&worker.cfg.retry.backoff, try_ix).max(0.001),
                        dt_s,
                    )
                })
                .collect(),
            generation: 0,
            processing: BTreeMap::new(),
            waiting: VecDeque::new(),
            active: BTreeMap::new(),
            retries: BTreeMap::new(),
            redeliver_at: BTreeMap::new(),
            redeliver_ready: VecDeque::new(),
        })
    }

    fn live(&self) -> impl Iterator<Item = Delivery> + '_ {
        self.processing.values().flatten().copied().chain(
            self.active
                .values()
                .chain(self.retries.values())
                .flatten()
                .chain(self.waiting.iter())
                .map(|purchase| purchase.delivery),
        )
    }

    pub(super) fn in_flight(&self) -> f64 {
        self.live().map(Delivery::total).sum()
    }

    pub(super) fn interrupt_worker(&mut self) -> [f64; 2] {
        let mut lost = [0.0; 2];
        for job in self.live() {
            for (sum, part) in lost.iter_mut().zip(job.mass) {
                *sum += part;
            }
        }
        self.processing.clear();
        self.waiting.clear();
        self.active.clear();
        self.retries.clear();
        lost
    }

    pub(super) fn process(&mut self, k: usize, mut pulled: [f64; 2], time_s: f64) -> Vec<Delivery> {
        let at = k.saturating_add(ticks(time_s, self.dt_s));
        if pulled.iter().sum::<f64>() > 0.0 {
            let queue = self.processing.entry(at).or_default();
            self.redeliver_ready.retain_mut(|job| {
                let mut mass = [0.0; 2];
                for ((taking, remaining), available) in
                    mass.iter_mut().zip(&mut job.mass).zip(&mut pulled)
                {
                    *taking = remaining.min(*available);
                    *remaining -= *taking;
                    *available -= *taking;
                }
                if mass.iter().sum::<f64>() > 0.0 {
                    queue.push(Delivery {
                        mass,
                        started: k,
                        ..*job
                    });
                }
                job.total() > 0.0
            });
            if pulled.iter().sum::<f64>() > 0.0 {
                queue.push(Delivery {
                    mass: pulled,
                    attempts: 1,
                    started: k,
                });
            }
        }
        self.processing.remove(&k).unwrap_or_default()
    }

    pub(super) fn enqueue(&mut self, k: usize, delivery: Delivery) {
        if delivery.total() > 0.0 {
            self.waiting.push_back(Purchase {
                delivery,
                tries: 0,
                queued: k,
                committing: false,
            });
        }
    }

    fn start_statement(&mut self, k: usize, job: Purchase, effect: Effect) {
        let service_s = if job.committing {
            self.commit_s
        } else {
            self.insert_s
        };
        let at = k.saturating_add(ticks(service_s + effect.delay_ns as f64 / 1e9, self.dt_s));
        self.active.entry(at).or_default().push(job);
    }

    fn fail(
        &mut self,
        k: usize,
        mut job: Purchase,
        reason: &mut f64,
        result: &mut Results,
        broker: &Broker,
    ) {
        let mass = job.delivery.total();
        *reason += mass;
        if let Some(&backoff) = self.backoffs.get(job.tries) {
            job.tries += 1;
            job.committing = false;
            self.retries
                .entry(k.saturating_add(backoff))
                .or_default()
                .push(job);
            return;
        }
        result.failed += mass;
        match *broker {
            Broker::Rabbitmq {
                delivery_limit,
                dead_letter,
                ..
            } if job.delivery.attempts >= delivery_limit => {
                result.dead_letters += mass * f64::from(dead_letter);
            }
            Broker::Nats { max_deliver, .. } if job.delivery.attempts >= max_deliver => {}
            Broker::Sqs {
                max_receive_count,
                dead_letter: true,
                ..
            } if job.delivery.attempts >= max_receive_count => {
                result.dead_letters += mass;
            }
            Broker::Kafka {
                consumer: KafkaConsumer::Share,
                ..
            } if job.delivery.attempts >= crate::queue::kafka::SHARE_DELIVERY_LIMIT => {
                result.dead_letters += mass;
            }
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                commit: OffsetCommit::BeforeProcess,
                ..
            } => {}
            _ => {
                job.delivery.attempts += 1;
                self.redeliver_at
                    .entry(k + 1)
                    .or_default()
                    .push(job.delivery);
            }
        }
    }

    pub(super) fn advance(&mut self, k: usize, effect: Effect, broker: &Broker) -> Results {
        let mut result = Results::default();
        let mut unavailable = 0.0;
        let mut timed_out = 0.0;
        if effect.disruption != self.generation {
            self.generation = effect.disruption;
            for job in std::mem::take(&mut self.active).into_values().flatten() {
                self.fail(k, job, &mut unavailable, &mut result, broker);
            }
        }
        for job in self.redeliver_at.remove(&k).unwrap_or_default() {
            for (sum, part) in result.redelivered.iter_mut().zip(job.mass) {
                *sum += part;
            }
            self.redeliver_ready.push_back(job);
        }
        if let Some(due) = self.active.remove(&k) {
            if effect.pause_ns > 0 {
                let at = k.saturating_add(ticks(effect.pause_ns as f64 / 1e9, self.dt_s));
                self.active.entry(at).or_default().extend(due);
            } else {
                for mut job in due {
                    if job.committing {
                        for (sum, part) in result.committed.iter_mut().zip(job.delivery.mass) {
                            *sum += part;
                        }
                        result.latency_s +=
                            job.delivery.total() * (k - job.delivery.started) as f64 * self.dt_s;
                    } else {
                        job.committing = true;
                        self.start_statement(k, job, effect);
                    }
                }
            }
        }
        for mut job in self.retries.remove(&k).unwrap_or_default() {
            job.queued = k;
            self.waiting.push_back(job);
        }
        while self
            .waiting
            .front()
            .is_some_and(|job| k - job.queued >= self.timeout)
        {
            let job = self.waiting.pop_front().expect("checked queue front");
            self.fail(k, job, &mut timed_out, &mut result, broker);
        }
        result.unavailable = unavailable;
        result.timed_out = timed_out;
        result
    }

    pub(super) fn pool_busy(&self) -> f64 {
        self.active
            .values()
            .flatten()
            .map(|job| job.delivery.total())
            .sum()
    }

    pub(super) fn start_waiting(&mut self, k: usize, effect: Effect, reserved: f64) {
        let mut free = self.slots - self.pool_busy() - reserved;
        while free > 1e-12 {
            let Some(mut job) = self.waiting.pop_front() else {
                break;
            };
            let total = job.delivery.total();
            if total > free {
                let share = free / total;
                let mut remaining = job;
                job.delivery.mass = job.delivery.mass.map(|mass| mass * share);
                for (remainder, started) in
                    remaining.delivery.mass.iter_mut().zip(job.delivery.mass)
                {
                    *remainder -= started;
                }
                self.waiting.push_front(remaining);
            }
            free -= job.delivery.total();
            // Exact's worker pool admits new work even while checkout connections are refused.
            self.start_statement(k, job, effect);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_write_retries_preserve_deadline_and_delivery_limit() {
        let broker = Broker::Rabbitmq {
            prefetch: 4,
            delivery_limit: 1,
            dead_letter: true,
            memory_alarm_msgs: 100,
        };
        for retry in [false, true] {
            let mut sql = WorkerSql {
                box_ix: 0,
                dt_s: 0.001,
                insert_s: 0.02,
                commit_s: 0.01,
                slots: 2.0,
                timeout: 100,
                backoffs: if retry { vec![50] } else { Vec::new() },
                generation: 0,
                processing: BTreeMap::new(),
                waiting: VecDeque::new(),
                active: BTreeMap::new(),
                retries: BTreeMap::new(),
                redeliver_at: BTreeMap::new(),
                redeliver_ready: VecDeque::new(),
            };
            let effect = Effect {
                down: true,
                disruption: 1,
                ..Effect::default()
            };
            sql.enqueue(
                0,
                Delivery {
                    mass: [2.0, 0.0],
                    attempts: 1,
                    started: 0,
                },
            );
            sql.start_waiting(0, Effect::default(), 0.0);
            let interrupted = sql.advance(10, effect, &broker);
            assert_eq!(interrupted.unavailable, 2.0);
            assert_eq!(interrupted.committed, [0.0, 0.0]);
            if retry {
                for k in 11..90 {
                    let result = sql.advance(k, effect, &broker);
                    assert_eq!(result.committed, [0.0, 0.0]);
                    sql.start_waiting(k, effect, 0.0);
                }
                assert_eq!(sql.advance(90, effect, &broker).committed, [2.0, 0.0]);
            } else {
                assert_eq!(interrupted.failed, 2.0);
                assert_eq!(interrupted.dead_letters, 2.0);
                assert_eq!(sql.in_flight(), 0.0);
                assert_eq!(sql.advance(11, effect, &broker).redelivered, [0.0, 0.0]);
            }
        }
    }
}
