//! D18: async workers and their job pipeline (process time → optional order insert → optional
//! payment + confirm/restore → ack), crash/restart and poison handling.

use failcraft_engine_core::rand_core::Rng;
use failcraft_engine_core::{Ctx, SampleNs, Xoshiro256PlusPlus, unit_f64};
use failcraft_schema::{AbortReason, WorkerConfig};

use crate::entities::{EvKind, NONE, OrderStatus, TxnKind};
use crate::metrics;
use crate::model::{Event, FlashSale, MS, backoff_ns};
use crate::payment::{Caller, PayResult};
use crate::queue::MsgKind;
use crate::resources::{Pool, PoolGrant, Servers};
use crate::sql::End;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobWait {
    None,
    Process,
    PoolTimeout,
    ServerTimeout,
    Backoff,
}

pub(crate) struct Job {
    pub msg: u32,
    pub lease_gen: u32,
    pub worker: u16,
    pub replica: u16,
    pub step: u8,
    pub r#gen: u32,
    pub wait: JobWait,
    pub txn: u32,
    pub conn: u32,
    pub order: u32,
    pub phase: TxnKind,
    pub db_tries: u32,
    pub queued_ns: u64,
    pub started_ns: u64,
    process_cpu_ns: u64,
    pub system: bool,
    pub declined: bool,
    /// D18: 0 = no crash; 1..=4 = crash just before step `k`.
    pub crash_step: u8,
}

pub(crate) struct Worker {
    pub replica_slots: Vec<Servers>,
    pub pools: Vec<Pool>,
    pub up: Vec<bool>,
    pub process: Xoshiro256PlusPlus,
    pub crash: Xoshiro256PlusPlus,
    pub poison: Xoshiro256PlusPlus,
    pub retry: Xoshiro256PlusPlus,
}

impl Worker {
    pub(crate) fn new(
        cfg: &WorkerConfig,
        n: usize,
        initially_up: bool,
        streams: [Xoshiro256PlusPlus; 4],
        reserve: usize,
    ) -> Worker {
        let [process, crash, poison, retry] = streams;
        let per_replica = reserve.div_ceil(n.max(1));
        Worker {
            replica_slots: (0..n)
                .map(|_| Servers::new(cfg.concurrency, per_replica))
                .collect(),
            pools: (0..n)
                .map(|_| Pool::new(cfg.pool_size, per_replica))
                .collect(),
            up: vec![initially_up; n],
            process,
            crash,
            poison,
            retry,
        }
    }
}

impl FlashSale {
    pub(crate) fn worker_deliver(&mut self, ctx: &mut Ctx<Event>, w: usize, r: usize, msg_id: u32) {
        let q = self.topo.workers[w].queue;
        let cfg = &self.topo.workers[w].cfg;
        let (deliveries, lease_gen) = {
            let m = &mut self.queues[q].msgs[msg_id as usize];
            if m.deliveries == 1
                && cfg.poison_prob > 0.0
                && unit_f64(&mut self.workers[w].poison) < cfg.poison_prob
            {
                m.poison = true;
            }
            (m.deliveries, m.lease_gen)
        };
        let _ = deliveries;
        let crash_step =
            if cfg.crash_prob > 0.0 && unit_f64(&mut self.workers[w].crash) < cfg.crash_prob {
                1 + (self.workers[w].crash.next_u64() % 4) as u8
            } else {
                0
            };
        let j = self.jobs.insert(Job {
            msg: msg_id,
            lease_gen,
            worker: w as u16,
            replica: r as u16,
            step: 1,
            r#gen: 0,
            wait: JobWait::None,
            txn: NONE,
            conn: NONE,
            order: NONE,
            phase: TxnKind::Purchase,
            db_tries: 0,
            queued_ns: 0,
            started_ns: ctx.now().as_ns(),
            process_cpu_ns: 0,
            system: false,
            declined: false,
            crash_step,
        });
        if self.workers[w].replica_slots[r].acquire(j) {
            self.job_start_slot(ctx, j);
        }
    }

    /// Starts a worker-side system job (D15 webhook or status check) on replica 0.
    pub(crate) fn worker_system_attempt(
        &mut self,
        ctx: &mut Ctx<Event>,
        w: usize,
        order: u32,
        declined: bool,
    ) {
        let r = if self.topo.k8s.managing_worker(w).is_some() {
            let Some(r) = self.workers[w].up.iter().position(|&up| up) else {
                return;
            };
            r
        } else {
            if !self.workers[w].up[0] {
                return;
            }
            0
        };
        let j = self.jobs.insert(Job {
            msg: NONE,
            lease_gen: 0,
            worker: w as u16,
            replica: r as u16,
            step: 3,
            r#gen: 0,
            wait: JobWait::None,
            txn: NONE,
            conn: NONE,
            order,
            phase: if declined {
                TxnKind::Restore
            } else {
                TxnKind::Confirm
            },
            db_tries: 0,
            queued_ns: 0,
            started_ns: ctx.now().as_ns(),
            process_cpu_ns: 0,
            system: true,
            declined,
            crash_step: 0,
        });
        if self.workers[w].replica_slots[r].acquire(j) {
            self.job_start_slot(ctx, j);
        }
    }

    fn job_start_slot(&mut self, ctx: &mut Ctx<Event>, j: u32) {
        let (w, r, system, crash_step) = {
            let job = self.jobs.get(j);
            (
                usize::from(job.worker),
                usize::from(job.replica),
                job.system,
                job.crash_step,
            )
        };
        if system {
            self.job_system_granted(ctx, j);
            return;
        }
        if crash_step == 1 {
            self.worker_crash(ctx, w, r);
            return;
        }
        let d = self.topo.workers[w]
            .cfg
            .process_time
            .sample_ns(&mut self.workers[w].process);
        let job = self.jobs.get_mut(j);
        job.r#gen += 1;
        job.wait = JobWait::Process;
        job.process_cpu_ns = d;
        if let Some(slot) = self.worker_pod_slot(w, r) {
            let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
            if pod.cpu_slots.as_mut().is_some_and(|cpu| !cpu.acquire(j)) {
                return;
            }
        }
        self.schedule_job_process(ctx, j);
    }

    fn worker_pod_slot(&self, w: usize, r: usize) -> Option<usize> {
        let d = self.topo.k8s.managing_worker(w)?;
        Some(self.k8s.as_ref()?.deps[d].first_pod + r)
    }

    fn schedule_job_process(&self, ctx: &mut Ctx<Event>, j: u32) {
        let job = self.jobs.get(j);
        let base = job.process_cpu_ns;
        let limit = self
            .topo
            .k8s
            .managing_worker(usize::from(job.worker))
            .and_then(|d| self.topo.k8s.deployments[d].cfg.cpu_limit_millis);
        let duration = limit.map_or(base, |limit| {
            let scaled = (u128::from(base) * u128::from(limit.div_ceil(1000)) * 1000)
                .div_ceil(u128::from(limit));
            scaled.min(u128::from(u64::MAX)) as u64
        });
        ctx.schedule_in(
            duration,
            Event::JobStep {
                job: j,
                r#gen: job.r#gen,
            },
        );
    }

    fn finish_worker_cpu(&mut self, ctx: &mut Ctx<Event>, j: u32, w: usize, r: usize) {
        let Some(slot) = self.worker_pod_slot(w, r) else {
            return;
        };
        let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
        pod.app_cpu_ns = pod
            .app_cpu_ns
            .saturating_add(self.jobs.get(j).process_cpu_ns);
        if let Some(next) = pod.cpu_slots.as_mut().and_then(Servers::release) {
            self.schedule_job_process(ctx, next);
        }
    }

    fn job_system_granted(&mut self, ctx: &mut Ctx<Event>, j: u32) {
        let (order, declined) = {
            let job = self.jobs.get(j);
            (job.order, job.declined)
        };
        let o = &self.orders[order as usize];
        if o.status == OrderStatus::Pending && o.settling.is_none() {
            let phase = if declined {
                TxnKind::Restore
            } else {
                TxnKind::Confirm
            };
            self.job_settle(ctx, j, phase);
            return;
        }
        if !declined && (o.status == OrderStatus::Cancelled || o.settling == Some(TxnKind::Restore))
        {
            self.refund(ctx, order);
        }
        self.job_finish_system(ctx, j);
    }

    pub(crate) fn job_step(&mut self, ctx: &mut Ctx<Event>, j: u32, r#gen: u32) {
        if !self.jobs.is_live(j) || self.jobs.get(j).r#gen != r#gen {
            return;
        }
        let wait = self.jobs.get(j).wait;
        self.jobs.get_mut(j).wait = JobWait::None;
        match wait {
            JobWait::Process => {
                let (w, r, msg_id, crash_step) = {
                    let job = self.jobs.get(j);
                    (
                        usize::from(job.worker),
                        usize::from(job.replica),
                        job.msg,
                        job.crash_step,
                    )
                };
                self.finish_worker_cpu(ctx, j, w, r);
                let q = self.topo.workers[w].queue;
                let (kind, order, poison) = {
                    let m = &self.queues[q].msgs[msg_id as usize];
                    (m.kind, m.order, m.poison)
                };
                if poison {
                    self.job_nack(ctx, j, metrics::WORKER_POISON);
                    return;
                }
                match kind {
                    MsgKind::OrderRequested => {
                        if crash_step == 2 {
                            self.worker_crash(ctx, w, r);
                            return;
                        }
                        let job = self.jobs.get_mut(j);
                        job.step = 2;
                        job.phase = TxnKind::Purchase;
                        job.db_tries = 0;
                        self.job_connect(ctx, j);
                    }
                    MsgKind::OrderCreated => {
                        self.jobs.get_mut(j).order = order;
                        self.job_step_pay(ctx, j);
                    }
                }
            }
            JobWait::PoolTimeout => {
                let (w, r) = {
                    let job = self.jobs.get(j);
                    (usize::from(job.worker), usize::from(job.replica))
                };
                if self.workers[w].pools[r].remove(j) {
                    self.job_db_error(ctx, j, AbortReason::Timeout);
                }
            }
            JobWait::ServerTimeout => self.server_timeout_caller(ctx, Caller::Job(j)),
            JobWait::Backoff => self.job_connect(ctx, j),
            JobWait::None => {}
        }
    }

    pub(crate) fn job_sql_store(&self, w: usize, phase: TxnKind) -> usize {
        let wt = &self.topo.workers[w];
        if phase == TxnKind::Restore {
            if self.kv_stock() {
                wt.db
            } else {
                wt.stock_store.unwrap_or(wt.db)
            }
        } else {
            wt.db
        }
    }

    fn job_connect(&mut self, ctx: &mut Ctx<Event>, j: u32) {
        let (w, r, phase) = {
            let job = self.jobs.get_mut(j);
            job.r#gen += 1;
            (usize::from(job.worker), usize::from(job.replica), job.phase)
        };
        let s = self.job_sql_store(w, phase);
        let pooler = (s == self.topo.workers[w].db)
            .then_some(self.topo.workers[w].pooler)
            .flatten();
        let gate = match pooler {
            Some(p) => &mut self.poolers[p].client_gate,
            None => &mut self.gates[s],
        };
        let grant = self.workers[w].pools[r].acquire(j, gate);
        self.store_gauges(ctx, s);
        if let Some(p) = pooler {
            self.pooler_gauges(ctx, p);
        }
        match grant {
            PoolGrant::Granted(conn) => {
                self.jobs.get_mut(j).conn = conn;
                self.begin_txn_for(ctx, Caller::Job(j));
            }
            PoolGrant::Queued => {
                let timeout = u64::from(self.topo.workers[w].cfg.db_timeout_ms) * MS;
                let job = self.jobs.get_mut(j);
                job.queued_ns = ctx.now().as_ns();
                job.wait = JobWait::PoolTimeout;
                let r#gen = job.r#gen;
                ctx.schedule_in(timeout, Event::JobStep { job: j, r#gen });
            }
            PoolGrant::TooManyClients => {
                let refuser = match pooler {
                    Some(p) => self.topo.poolers[p].box_ix,
                    None => self.topo.stores[s].box_ix,
                };
                let (buyer, attempt) = self.job_buyer_attempt(j);
                self.truth.emit(
                    ctx.now().as_ns(),
                    refuser as u16,
                    buyer,
                    attempt,
                    EvKind::Abort(AbortReason::TooManyClients),
                );
                self.effects.push_back(crate::sql::Effect::TooManyClients {
                    caller: Caller::Job(j),
                });
            }
        }
    }

    pub(crate) fn job_buyer_attempt(&self, j: u32) -> (u32, u32) {
        let job = self.jobs.get(j);
        if job.msg == NONE {
            let o = &self.orders[job.order as usize];
            return (o.buyer, o.created_ev.attempt);
        }
        let q = self.topo.workers[usize::from(job.worker)].queue;
        let m = &self.queues[q].msgs[job.msg as usize];
        (m.buyer, m.created_by)
    }

    pub(crate) fn job_done(&mut self, ctx: &mut Ctx<Event>, j: u32, end: End) {
        if !self.jobs.is_live(j) {
            return;
        }
        let (w, r, conn, phase, system) = {
            let job = self.jobs.get(j);
            (
                usize::from(job.worker),
                usize::from(job.replica),
                job.conn,
                job.phase,
                job.system,
            )
        };
        if conn != NONE {
            if let Some(next) = self.workers[w].pools[r].release(conn) {
                self.jobs.get_mut(next).conn = conn;
                self.begin_txn_for(ctx, Caller::Job(next));
            }
            self.jobs.get_mut(j).conn = NONE;
        }
        match end {
            End::Committed(_) => {
                if system {
                    self.job_finish_system(ctx, j);
                    return;
                }
                match phase {
                    TxnKind::Purchase => self.job_step_pay(ctx, j),
                    TxnKind::Confirm | TxnKind::Restore => self.job_ack(ctx, j, metrics::WORKER_OK),
                }
            }
            End::Aborted(AbortReason::OptimisticConflict) => {
                self.job_db_error(ctx, j, AbortReason::OptimisticConflict);
            }
            End::Aborted(AbortReason::UniqueViolation) => {
                if system {
                    self.job_finish_system(ctx, j);
                } else {
                    self.job_nack(ctx, j, metrics::WORKER_FAILED);
                }
            }
            End::Aborted(reason) => self.job_db_error(ctx, j, reason),
        }
    }

    pub(crate) fn job_db_error(&mut self, ctx: &mut Ctx<Event>, j: u32, reason: AbortReason) {
        if !self.jobs.is_live(j) {
            return;
        }
        let (w, phase, system) = {
            let job = self.jobs.get(j);
            (usize::from(job.worker), job.phase, job.system)
        };
        if let Some(code) = match reason {
            AbortReason::SerializationFailure => Some(metrics::SERIALIZATION),
            AbortReason::Deadlock => Some(metrics::DEADLOCK),
            AbortReason::Timeout => Some(metrics::DB_TIMEOUT),
            AbortReason::TooManyClients => Some(metrics::TOO_MANY_CLIENTS),
            AbortReason::Throttled => Some(metrics::THROTTLED),
            AbortReason::CasTimeout => Some(metrics::CAS_TIMEOUT),
            AbortReason::HotRowProtection => Some(metrics::HOT_ROW),
            AbortReason::Fencing => Some(metrics::FENCING),
            AbortReason::ConnectionReset => Some(metrics::RESET),
            AbortReason::Unavailable | AbortReason::ConnectionLost => Some(metrics::UNAVAILABLE),
            _ => None,
        } {
            let h = &self.hd().workers[w];
            let c = if code == metrics::HOT_ROW {
                h.hot_row.expect("hot_row registered with a Vitess store")
            } else {
                h.errors[code]
            };
            ctx.metrics.inc(c, 1);
        }
        let max = self.topo.workers[w].cfg.retry.max_attempts;
        let backoff = self.topo.workers[w].cfg.retry.backoff.clone();
        let job = self.jobs.get_mut(j);
        job.db_tries += 1;
        if system || phase != TxnKind::Purchase || job.db_tries < max {
            let mut d = backoff_ns(&backoff, job.db_tries, 0, &mut self.workers[w].retry);
            if matches!(
                reason,
                AbortReason::TooManyClients
                    | AbortReason::Unavailable
                    | AbortReason::ConnectionLost
            ) {
                d = d.max(MS);
            }
            job.wait = JobWait::Backoff;
            let r#gen = job.r#gen;
            ctx.schedule_in(d, Event::JobStep { job: j, r#gen });
        } else {
            self.job_nack(ctx, j, metrics::WORKER_FAILED);
        }
    }

    fn job_step_pay(&mut self, ctx: &mut Ctx<Event>, j: u32) {
        let (w, r, order, crash_step) = {
            let job = self.jobs.get(j);
            (
                usize::from(job.worker),
                usize::from(job.replica),
                job.order,
                job.crash_step,
            )
        };
        if crash_step == 3 {
            self.worker_crash(ctx, w, r);
            return;
        }
        if self.topo.workers[w].payment.is_none() || order == NONE {
            self.job_ack(ctx, j, metrics::WORKER_OK);
            return;
        }
        let o = &self.orders[order as usize];
        if o.status != OrderStatus::Pending || o.settling.is_some() || o.payment != NONE {
            self.job_ack(ctx, j, metrics::WORKER_DUPLICATE);
            return;
        }
        self.jobs.get_mut(j).step = 3;
        self.pay(ctx, Caller::Job(j), order);
    }

    pub(crate) fn job_pay_result(
        &mut self,
        ctx: &mut Ctx<Event>,
        j: u32,
        order: u32,
        result: PayResult,
    ) {
        if !self.jobs.is_live(j) || self.jobs.get(j).order != order {
            return;
        }
        match result {
            PayResult::Captured | PayResult::Authorized => {
                self.job_settle(ctx, j, TxnKind::Confirm)
            }
            PayResult::Pending => self.job_ack(ctx, j, metrics::WORKER_OK),
            PayResult::Unknown => {
                let w = usize::from(self.jobs.get(j).worker);
                let pay = self.topo.workers[w]
                    .payment
                    .expect("worker paying has a payment link");
                self.pay.timed_out += 1;
                self.pay_count(ctx, pay, metrics::PAY_TIMEOUT);
                let (buyer, attempt) = self.job_buyer_attempt(j);
                let wb = self.topo.workers[w].box_ix as u16;
                self.truth.emit(
                    ctx.now().as_ns(),
                    wb,
                    buyer,
                    attempt,
                    EvKind::Abort(AbortReason::PaymentTimeout),
                );
                if self.topo.expiry.is_some() {
                    self.job_ack(ctx, j, metrics::WORKER_OK);
                } else {
                    self.job_settle(ctx, j, TxnKind::Restore);
                }
            }
            PayResult::Declined | PayResult::Failed => self.job_settle(ctx, j, TxnKind::Restore),
        }
    }

    fn job_settle(&mut self, ctx: &mut Ctx<Event>, j: u32, phase: TxnKind) {
        let (order, system) = {
            let job = self.jobs.get(j);
            (job.order, job.system)
        };
        let o = &self.orders[order as usize];
        if o.status == OrderStatus::Pending && o.settling.is_none() {
            let job = self.jobs.get_mut(j);
            job.phase = phase;
            job.db_tries = 0;
            self.orders[order as usize].settling = Some(phase);
            self.job_connect(ctx, j);
        } else if system {
            self.job_finish_system(ctx, j);
        } else {
            self.job_ack(ctx, j, metrics::WORKER_OK);
        }
    }

    fn job_ack(&mut self, ctx: &mut Ctx<Event>, j: u32, outcome: usize) {
        let (w, r, msg, lease_gen, started, crash_step) = {
            let job = self.jobs.get(j);
            (
                usize::from(job.worker),
                usize::from(job.replica),
                job.msg,
                job.lease_gen,
                job.started_ns,
                job.crash_step,
            )
        };
        if crash_step == 4 {
            self.worker_crash(ctx, w, r);
            return;
        }
        let q = self.topo.workers[w].queue;
        let h = &self.hd().workers[w];
        ctx.metrics.inc(h.requests[outcome], 1);
        ctx.metrics
            .observe_ns(h.latency, ctx.now().as_ns().saturating_sub(started));
        self.jobs.remove(j);
        if let Some(next) = self.workers[w].replica_slots[r].release() {
            self.job_start_slot(ctx, next);
        }
        self.ack(ctx, q, msg, lease_gen);
    }

    fn job_nack(&mut self, ctx: &mut Ctx<Event>, j: u32, outcome: usize) {
        let (w, r, msg, lease_gen, started) = {
            let job = self.jobs.get(j);
            (
                usize::from(job.worker),
                usize::from(job.replica),
                job.msg,
                job.lease_gen,
                job.started_ns,
            )
        };
        let q = self.topo.workers[w].queue;
        let h = &self.hd().workers[w];
        ctx.metrics.inc(h.requests[outcome], 1);
        ctx.metrics
            .observe_ns(h.latency, ctx.now().as_ns().saturating_sub(started));
        self.jobs.remove(j);
        if let Some(next) = self.workers[w].replica_slots[r].release() {
            self.job_start_slot(ctx, next);
        }
        self.nack(ctx, q, msg, lease_gen);
    }

    fn job_finish_system(&mut self, ctx: &mut Ctx<Event>, j: u32) {
        let (w, r) = {
            let job = self.jobs.get(j);
            (usize::from(job.worker), usize::from(job.replica))
        };
        self.jobs.remove(j);
        if let Some(next) = self.workers[w].replica_slots[r].release() {
            self.job_start_slot(ctx, next);
        }
    }

    /// D18: worker replica `(w, r)` crashes: cancels its in-flight jobs and open txns, tells its
    /// queue so RabbitMQ requeues immediately (NATS/SQS rely on lease expiry), and schedules a
    /// restart after `restart_ms`.
    pub(crate) fn worker_crash(&mut self, ctx: &mut Ctx<Event>, w: usize, r: usize) {
        if !self.workers[w].up[r] {
            return;
        }
        ctx.metrics.inc(self.hd().workers[w].crashes, 1);
        self.worker_offline(ctx, w, r);
        let delay = u64::from(self.topo.workers[w].cfg.restart_ms) * MS;
        if let Some(slot) = self.worker_pod_slot(w, r) {
            let pod = &self.k8s.as_ref().unwrap().pods[slot];
            let r#gen = pod.r#gen;
            self.pod_not_ready(ctx, slot);
            ctx.schedule_in(
                delay,
                Event::K8s(crate::k8s::K8sEvent::WorkerRestartDone {
                    pod: slot as u32,
                    r#gen,
                }),
            );
        } else {
            ctx.schedule_in(
                delay,
                Event::WorkerRestart {
                    worker: w as u16,
                    replica: r as u16,
                },
            );
        }
    }

    pub(crate) fn worker_offline(&mut self, ctx: &mut Ctx<Event>, w: usize, r: usize) {
        if !self.workers[w].up[r] {
            return;
        }
        self.workers[w].up[r] = false;
        let managed = self.topo.k8s.managing_worker(w).is_some();
        let pooler = self.topo.workers[w].pooler;
        if let Some(slot) = self.worker_pod_slot(w, r)
            && let Some(cpu) = self.k8s.as_mut().unwrap().pods[slot].cpu_slots.as_mut()
        {
            cpu.clear();
        }
        self.workers[w].replica_slots[r].clear();
        self.workers[w].pools[r].drain_waiters();
        let cap = self.jobs.capacity_len();
        for j in 0..cap {
            if !self.jobs.is_live(j) {
                continue;
            }
            let (jw, jr, txn, conn) = {
                let job = self.jobs.get(j);
                (
                    usize::from(job.worker),
                    usize::from(job.replica),
                    job.txn,
                    job.conn,
                )
            };
            if jw != w || jr != r {
                continue;
            }
            if txn != NONE {
                if managed
                    && conn != NONE
                    && let Some(p) = pooler
                {
                    self.poolers[p].unpin(conn);
                }
                self.cancel_txn(ctx, txn);
            }
            if conn != NONE {
                let _ = self.workers[w].pools[r].release(conn);
            }
            if managed {
                self.jobs.retire(j);
            } else {
                self.jobs.remove(j);
            }
        }
        if managed {
            let store = self.topo.workers[w].db;
            if let Some(p) = pooler {
                let idle = self.workers[w].pools[r].idle_connections().to_vec();
                for conn in idle {
                    self.release_pinned(ctx, p, conn);
                }
                self.workers[w].pools[r].close_all(&mut self.poolers[p].client_gate);
                self.pooler_gauges(ctx, p);
            } else {
                self.workers[w].pools[r].close_all(&mut self.gates[store]);
            }
            self.store_gauges(ctx, store);
        }
        let q = self.topo.workers[w].queue;
        self.queue_consumer_down(ctx, q, w, r);
    }

    pub(crate) fn worker_restart(&mut self, ctx: &mut Ctx<Event>, w: usize, r: usize) {
        self.worker_online(ctx, w, r);
    }

    pub(crate) fn worker_online(&mut self, ctx: &mut Ctx<Event>, w: usize, r: usize) {
        self.workers[w].up[r] = true;
        let q = self.topo.workers[w].queue;
        self.queue_consumer_up(ctx, q);
    }
}
