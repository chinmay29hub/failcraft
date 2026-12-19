//! Async flow models (P5 T8b):
//! - `RelayFlow`: `OutboxRelay` (polling + CDC, WAL lag, crash/restart republish duplicates).
//! - `QueueFlow` & `WorkerFlow`: `QueueStream` (RabbitMQ, Kafka, NATS, SQS, RedisStreams) + `Worker`
//!   (processing station, DB insert/confirm/restore load, payment call, crash/poison/lease redelivery,
//!   dead-lettering, and broker-specific inflight/partition/memory-alarm bounds).
//! - `ReconcilerFlow`: periodic `Reconciler` (`repair_stock` against live orders, `repair_payments`).

use std::collections::VecDeque;

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::cdf_s;
use failcraft_engine_flow::series::{Carry, DelayLine};
use failcraft_engine_flow::station::{Service, Station};
use failcraft_schema::{
    Broker, Capture, KafkaConsumer, OutboxMode, PartitionKey, PendingMode, Rebalance,
    ReservationExpiryConfig, Role, Scenario, Webhooks,
};
use std::collections::BTreeMap;

use super::async_sql::{
    PaymentSettlement, PaymentSettlementKey, Settled, SettlementSql, Status, Timing, Transaction,
};
use super::faults::{Effect, Timeline};
use super::payment::PaymentStage;
use super::server::{add_counter, service, var};
use super::worker_sql::WorkerSql;
use crate::entities::TxnKind;
use crate::metrics::{
    DB_TIMEOUT, Handles, RECON_CANCEL, RECON_CONFIRM, UNAVAILABLE, WORKER_DUPLICATE, WORKER_FAILED,
    WORKER_OK, WORKER_POISON,
};
use crate::sql::programs::{confirm, order_only, program_of, system_read};
use crate::validate::{ReconcilerTopo, StoreCfg, Topology, WorkerTopo};

pub(super) fn has_worker_restart(topo: &Topology, index: usize) -> bool {
    let queue = topo.queues[topo.workers[index].queue].box_ix;
    topo.faults
        .iter()
        .any(|fault| fault.fault.target == Role::QueueConsumer && fault.targets.contains(&queue))
}

pub(super) fn supports_paid_restart(topo: &Topology, index: usize) -> bool {
    let worker = &topo.workers[index];
    worker.payment.is_some_and(|pay| {
        super::worker_sql::supports_worker(topo, index)
            && worker.cfg.idempotent
            && (topo.expiry.is_none() || super::async_sql::supports_expiry(topo))
            && [
                topo.stock_store,
                worker.db,
                worker.stock_store.unwrap_or(worker.db),
            ]
            .iter()
            .all(|&s| {
                !matches!(
                    topo.stores[s].cfg,
                    StoreCfg::CacheKv(_) | StoreCfg::Nosql(_)
                )
            })
            && (!topo
                .reconcilers
                .iter()
                .any(|r| r.cfg.repair_payments && r.payment == Some(pay))
                || supports_reconciler_sql(topo))
    })
}

fn ticks(s: f64, dt_s: f64) -> usize {
    if s <= 0.0 {
        0
    } else {
        ((s / dt_s).ceil() as usize).max(1)
    }
}

pub(super) fn normalize_order_mass(mass: f64) -> f64 {
    let whole = mass.round();
    if (mass - whole).abs() <= 1e-12 {
        whole
    } else {
        mass
    }
}

/// Output produced by all async queues/workers in tick `k`, to apply to DB CPU, stock, & facts.
#[derive(Default)]
pub(crate) struct AsyncTickDelta {
    pub db_stmts: f64,
    pub db_commits: f64,
    pub order_creates: f64,
    pub confirmed: f64,
    pub early_confirmed: f64,
    pub duplicates: f64,
    pub stock_restore: f64,
    pub pay_captured: [f64; 16],
    pub pay_failed: [f64; 16],
    pub pay_timeout: [f64; 16],
    pub pay_errors: [f64; 16],
    pub pay_rate_limited: [f64; 16],
    pub pay_unknown: [f64; 16],
    pub pay_pending: [f64; 16],
    pub pay_refunded: [f64; 16],
    pub pay_replays: [f64; 16],
    pub webhooks: [f64; 16],
    pub late_captures_delta: f64,
    pub expired: f64,
    pub recon_stock_due: bool,
    pub recon_payments_due: bool,
    pub recon_ix: usize,
    pub recon_settle_ticks: usize,
    pub recon_interval_s: f64,
    pub recon_payments: Vec<ReconciledPayment>,
}

/// Outbox relay (`OutboxMode::Polling` or `OutboxMode::Cdc`).
pub(crate) struct RelayFlow {
    pub ix: usize,
    pub source: usize,
    pub queue: usize,
    polling: Option<(usize, f64)>, // (interval_ticks, batch)
    poll_sql: Option<PollSql>,
    cdc_ticks: usize,
    cdc_line: Option<DelayLine<1>>,
    crash_prob: f64,
    restart_ticks: usize,
    restart_line: Option<DelayLine<1>>,
    pub unsent: f64,
    published: Carry,
}

struct PollSql {
    timing: Timing,
    next: usize,
    active: Option<Transaction>,
}

impl PollSql {
    fn committed(&mut self, k: usize, interval: usize, faults: &Timeline) -> bool {
        let effect = faults.effect(self.timing.box_ix);
        if let Some(active) = &mut self.active {
            let status = active.advance(k, self.timing, effect);
            if !matches!(status, Status::Active) {
                self.active = None;
                self.next = k.saturating_add(interval);
                return matches!(status, Status::Committed);
            }
        } else if k >= self.next {
            // Pollers check out a system connection even when application connects are refused.
            self.active = Some(self.timing.start(k, effect));
        }
        false
    }
}

impl RelayFlow {
    pub(crate) fn new(ix: usize, topo: &Topology, dt_s: f64, horizon_ticks: usize) -> RelayFlow {
        let rt = &topo.relays[ix];
        let (polling, cdc_ticks, cdc_line) = match &rt.cfg.mode {
            OutboxMode::Polling { interval_ms, batch } => (
                Some((
                    ticks(f64::from(*interval_ms) / 1e3, dt_s).max(1),
                    f64::from(*batch),
                )),
                0,
                None,
            ),
            OutboxMode::Cdc { lag } => {
                let l = service(lag);
                let reach = ticks(l.mean_s, dt_s).max(1).min(horizon_ticks);
                (None, reach, Some(DelayLine::new(reach)))
            }
        };
        let restart_ticks = ticks(f64::from(rt.cfg.restart_ms) / 1e3, dt_s)
            .max(1)
            .min(horizon_ticks);
        let restart_line = (rt.cfg.crash_prob > 0.0).then(|| DelayLine::new(restart_ticks));
        let poll_sql = polling
            .filter(|_| super::async_sql::has_fault(topo, rt.source))
            .map(|(interval, _)| {
                let program = crate::sql::programs::system_read(&topo.stores[rt.source].cfg);
                let statements = program
                    .iter()
                    .filter(|step| !matches!(step, crate::sql::programs::Step::Commit))
                    .count();
                PollSql {
                    timing: Timing::new(topo, rt.source, dt_s, statements),
                    next: interval,
                    active: None,
                }
            });
        RelayFlow {
            ix,
            source: rt.source,
            queue: rt.queue,
            polling,
            poll_sql,
            cdc_ticks,
            cdc_line,
            crash_prob: rt.cfg.crash_prob,
            restart_ticks,
            restart_line,
            unsent: 0.0,
            published: Carry::default(),
        }
    }

    /// `(fresh, dup, poll_commits, poll_stmts)` released to queue `self.queue` this tick.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(
        &mut self,
        k: usize,
        new_orders: f64,
        horizon_ticks: usize,
        faults: &Timeline,
        m: &mut Metrics,
        h: &Handles,
    ) -> (f64, f64, f64, f64) {
        self.unsent += new_orders;
        if let Some(cdc) = &mut self.cdc_line
            && new_orders > 0.0
        {
            let at = k.saturating_add(self.cdc_ticks);
            if at < horizon_ticks {
                cdc.add(k, at, [new_orders]);
            }
        }
        let (released, poll_c, poll_s) = if let Some((iv, batch)) = self.polling {
            let committed = self.poll_sql.as_mut().map_or_else(
                || k > 0 && k.is_multiple_of(iv),
                |sql| sql.committed(k, iv, faults),
            );
            if committed {
                let n = self.unsent.min(batch);
                self.unsent -= n;
                (n, 1.0, 1.0)
            } else {
                (0.0, 0.0, 0.0)
            }
        } else if let Some(cdc) = &mut self.cdc_line {
            let n = cdc.take(k)[0];
            self.unsent = (self.unsent - n).max(0.0);
            (n, 0.0, 0.0)
        } else {
            (0.0, 0.0, 0.0)
        };

        let mut dup_out = 0.0;
        let fresh_out = released;
        if let Some(rl) = &mut self.restart_line {
            dup_out = rl.take(k)[0];
            if released > 0.0 && self.crash_prob > 0.0 {
                let crashed = released * self.crash_prob;
                let at = k.saturating_add(self.restart_ticks);
                if at < horizon_ticks {
                    rl.add(k, at, [crashed]);
                }
            }
        }

        let rh = &h.relays[self.ix];
        add_counter(m, rh.published, &mut self.published, released);
        m.set_gauge(rh.outbox_pending, self.unsent);
        if let Some(wal) = rh.wal_retained_rows {
            m.set_gauge(wal, self.unsent);
        }
        (fresh_out, dup_out, poll_c, poll_s)
    }

    pub(crate) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(self.unsent);
        push(self.published.total());
        if let Some(sql) = &self.poll_sql {
            push(sql.next as f64);
            push(sql.active.as_ref().map_or(0.0, |active| active.due as f64));
        }
    }
}

/// Queue + its downstream workers.
pub(crate) struct QueueWorkerFlow {
    pub q_ix: usize,
    pub box_ix: usize,
    pub broker: Broker,
    pub pub_svc: Service,
    pub del_svc: Service,
    pub has_relay: bool,
    pub workers: Vec<WorkerInstance>,
    /// Blocked publishers waiting on RabbitMQ `memory_alarm_msgs`.
    pub pub_blocked: f64,
    pub pub_wait_s: f64,
    /// `[fresh, dup]` messages in flight through `publish_time`.
    pub_line: DelayLine<2>,
    pub_ticks: usize,
    pub ready_fresh: f64,
    pub ready_dup: f64,
    pub pending_age: VecDeque<(usize, f64)>,
    pub cancelled_in_q: f64,
    pub cancelled_ahead: f64,
    pub poison_blocked: f64,
    pub dlq_pending: DelayLine<1>,
    published_c: Carry,
    redeliv_c: Carry,
    dlq_c: Carry,
    rebal_c: Carry,
    restart_generation: usize,
}

pub(crate) struct WorkerInstance {
    pub w_ix: usize,
    pub topo: WorkerTopo,
    pub proc_svc: Service,
    pub station: Station,
    pub pay: Option<PaymentStage>,
    relay_processing: Option<BTreeMap<usize, [f64; 2]>>,
    sql: Option<WorkerSql>,
    settlement: Option<SettlementSql>,
    sql_unavailable: Carry,
    sql_timeout: Carry,
    pub restart_ticks: usize,
    pub down_slots_line: DelayLine<1>,
    pub down_slots: f64,
    fault_restart_until: usize,
    fault_rejoin: Option<(usize, f64)>,
    fault_kafka_uncommitted: [f64; 2],
    fault_redeliveries: BTreeMap<usize, [f64; 2]>,
    waiting_dup: f64,
    pub reb_ticks: usize,
    pub reb_line: DelayLine<1>,
    pub reb_down_slots: f64,
    pub claim_ticks: usize,
    pub autoclaim_line: DelayLine<2>,
    ok_c: Carry,
    fail_c: Carry,
    dup_c: Carry,
    poison_c: Carry,
    crash_c: Carry,
    lat_c: Carry,
}

impl QueueWorkerFlow {
    pub(crate) fn new(
        q_ix: usize,
        topo: &Topology,
        s: &Scenario,
        exp_cfg: Option<&ReservationExpiryConfig>,
        dt_s: f64,
        horizon_ticks: usize,
        max_pay_delay_s: f64,
    ) -> QueueWorkerFlow {
        let qt = &topo.queues[q_ix];
        let pub_svc = service(&qt.cfg.publish_time);
        let pub_ticks = ticks(pub_svc.mean_s, dt_s).max(1).min(horizon_ticks);
        let del_svc = service(&qt.cfg.deliver_time);
        let has_relay = topo.relays.iter().any(|r| r.queue == q_ix);
        let workers: Vec<WorkerInstance> = topo
            .workers
            .iter()
            .enumerate()
            .filter(|(_, w)| w.queue == q_ix)
            .map(|(w_ix, wt)| {
                let track_pay = has_worker_restart(topo, w_ix) && supports_paid_restart(topo, w_ix);
                let proc_svc = service(&wt.cfg.process_time);
                let total_slots = f64::from(wt.cfg.replicas * wt.cfg.concurrency).max(1.0);
                let restart_t = ticks(f64::from(wt.cfg.restart_ms) / 1e3, dt_s)
                    .max(1)
                    .min(horizon_ticks);
                let reb_t = match &qt.cfg.broker {
                    Broker::Kafka { rebalance_ms, .. } => {
                        ticks(f64::from(*rebalance_ms) / 1e3, dt_s)
                            .max(1)
                            .min(horizon_ticks)
                    }
                    _ => 1,
                };
                let claim_t = match &qt.cfg.broker {
                    Broker::RedisStreams {
                        autoclaim_idle_ms,
                        autoclaim_interval_ms,
                    } => ticks(
                        f64::from(*autoclaim_idle_ms + *autoclaim_interval_ms / 2) / 1e3,
                        dt_s,
                    )
                    .max(1)
                    .min(horizon_ticks),
                    _ => 1,
                };
                let pay = wt.payment.map(|p| {
                    PaymentStage::new(
                        &topo.payments[p].1,
                        s.payment_window_ms,
                        &wt.cfg.payment_retry,
                        exp_cfg,
                        dt_s,
                        horizon_ticks,
                    )
                    .for_worker()
                    .track_worker_restarts(track_pay)
                    .with_expiry_sql(topo)
                    .with_max_chaos(max_pay_delay_s)
                });
                WorkerInstance {
                    w_ix,
                    topo: wt.clone(),
                    proc_svc,
                    station: Station::new(total_slots),
                    pay,
                    relay_processing: (track_pay && has_relay).then(BTreeMap::new),
                    sql: WorkerSql::new(topo, w_ix, dt_s),
                    settlement: SettlementSql::new(topo, w_ix, dt_s),
                    sql_unavailable: Carry::default(),
                    sql_timeout: Carry::default(),
                    restart_ticks: restart_t,
                    down_slots_line: DelayLine::new(restart_t),
                    down_slots: 0.0,
                    fault_restart_until: 0,
                    fault_rejoin: None,
                    fault_kafka_uncommitted: [0.0; 2],
                    fault_redeliveries: BTreeMap::new(),
                    waiting_dup: 0.0,
                    reb_ticks: reb_t,
                    reb_line: DelayLine::new(reb_t),
                    reb_down_slots: 0.0,
                    claim_ticks: claim_t,
                    autoclaim_line: DelayLine::new(claim_t),
                    ok_c: Carry::default(),
                    fail_c: Carry::default(),
                    dup_c: Carry::default(),
                    poison_c: Carry::default(),
                    crash_c: Carry::default(),
                    lat_c: Carry::default(),
                }
            })
            .collect();

        QueueWorkerFlow {
            q_ix,
            box_ix: qt.box_ix,
            broker: qt.cfg.broker.clone(),
            pub_svc,
            del_svc,
            has_relay,
            workers,
            pub_blocked: 0.0,
            pub_wait_s: 0.0,
            pub_line: DelayLine::new(pub_ticks),
            pub_ticks,
            ready_fresh: 0.0,
            ready_dup: 0.0,
            pending_age: VecDeque::new(),
            cancelled_in_q: 0.0,
            cancelled_ahead: 0.0,
            poison_blocked: 0.0,
            dlq_pending: DelayLine::new(2),
            published_c: Carry::default(),
            redeliv_c: Carry::default(),
            dlq_c: Carry::default(),
            rebal_c: Carry::default(),
            restart_generation: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(
        &mut self,
        k: usize,
        fresh_in: f64,
        dup_in: f64,
        is_kv_stock: bool,
        dt_s: f64,
        horizon_ticks: usize,
        faults: &Timeline,
        m: &mut Metrics,
        h: &Handles,
        out: &mut AsyncTickDelta,
    ) {
        let qh = &h.queues[self.q_ix];
        let restart_generation = faults.effect(self.box_ix).disruption;

        // 1. Memory alarm backpressure on RabbitMQ
        let total_pub_in = fresh_in + dup_in;
        let mem_limit = match self.broker {
            Broker::Rabbitmq {
                memory_alarm_msgs, ..
            } => f64::from(memory_alarm_msgs),
            _ => f64::INFINITY,
        };
        let drain_cap = if self.workers.is_empty() {
            0.0
        } else {
            self.workers
                .iter()
                .map(|w| w.station.servers / w.proc_svc.mean_s.max(dt_s))
                .sum::<f64>()
        };
        let admitted_pub = if mem_limit.is_finite() {
            let room = (mem_limit - self.ready_fresh - self.ready_dup).max(0.0);
            let avail = self.pub_blocked + total_pub_in;
            let adm = avail.min(room);
            self.pub_blocked = (avail - adm).max(0.0);
            self.pub_wait_s = if drain_cap > 0.0 {
                self.pub_blocked / drain_cap
            } else {
                0.0
            };
            adm
        } else {
            self.pub_wait_s = 0.0;
            total_pub_in
        };
        let dup_share_in = if total_pub_in > 0.0 {
            dup_in / (fresh_in + dup_in)
        } else {
            0.0
        };
        if admitted_pub > 0.0 {
            let at = k
                .saturating_add(self.pub_ticks)
                .min(horizon_ticks.saturating_sub(1));
            self.pub_line.add(
                k,
                at,
                [
                    admitted_pub * (1.0 - dup_share_in),
                    admitted_pub * dup_share_in,
                ],
            );
        }
        let [arr_fresh, arr_dup] = self.pub_line.take(k);
        let arr_tot = arr_fresh + arr_dup;
        add_counter(m, qh.published, &mut self.published_c, arr_tot);
        self.ready_fresh += arr_fresh;
        self.ready_dup += arr_dup;

        let dlq_extra = self.dlq_pending.take(k)[0];
        if dlq_extra > 0.0 {
            add_counter(m, qh.dead_letters, &mut self.dlq_c, dlq_extra);
        }

        // 2. Worker step (assume 1 primary worker group per queue in FlashSale)
        let Some(w) = self.workers.first_mut() else {
            m.set_gauge(qh.queue_depth, self.ready_fresh + self.ready_dup);
            return;
        };
        let tracks_pay = w
            .pay
            .as_ref()
            .is_some_and(PaymentStage::tracks_worker_restarts);
        let tracks_outbox_age = w.relay_processing.is_some();

        // Recover crashed / rebalancing slots
        let recovered = w.down_slots_line.take(k)[0];
        w.down_slots = (w.down_slots - recovered).max(0.0);
        let reb_rec = w.reb_line.take(k)[0];
        w.reb_down_slots = (w.reb_down_slots - reb_rec).max(0.0);
        let [pel_fresh, pel_dup] = w.autoclaim_line.take(k);
        self.ready_fresh += pel_fresh;
        self.ready_dup += pel_dup;
        if pel_fresh + pel_dup > 0.0 {
            add_counter(m, qh.redeliveries, &mut self.redeliv_c, pel_fresh + pel_dup);
        }
        if let Some((at, replicas)) = w.fault_rejoin
            && at == k
        {
            w.fault_rejoin = None;
            add_counter(m, qh.rebalances, &mut self.rebal_c, replicas);
        }
        let kafka_group = matches!(
            self.broker,
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                ..
            }
        );
        if restart_generation != self.restart_generation {
            self.restart_generation = restart_generation;
            let worker_online = if kafka_group {
                w.fault_rejoin.is_none()
            } else {
                k >= w.fault_restart_until
            };
            if worker_online {
                w.fault_restart_until = k.saturating_add(w.restart_ticks);
                let wh = &h.workers[w.w_ix];
                let replicas_up = (f64::from(w.topo.cfg.replicas)
                    - w.down_slots / f64::from(w.topo.cfg.concurrency))
                .max(0.0);
                add_counter(m, wh.crashes, &mut w.crash_c, replicas_up);
                let mut lost = std::mem::take(&mut w.station.backlog);
                let mut duplicate = std::mem::take(&mut w.waiting_dup).min(lost);
                if let Some(sql) = &mut w.sql {
                    let [sql_fresh, sql_dup] = sql.interrupt_worker();
                    lost += sql_fresh + sql_dup;
                    duplicate += sql_dup;
                }
                if let Some(processing) = &mut w.relay_processing {
                    for [fresh, dup] in std::mem::take(processing).into_values() {
                        lost += fresh + dup;
                        duplicate += dup;
                    }
                }
                if let Some(stage) = &mut w.pay
                    && stage.tracks_worker_restarts()
                {
                    let aborted = w
                        .settlement
                        .as_mut()
                        .map_or_else(Settled::default, SettlementSql::interrupt_worker);
                    let interrupted = stage.interrupt_worker(k, aborted) + aborted.broker_total();
                    lost += interrupted;
                    duplicate += interrupted;
                    out.late_captures_delta += aborted.confirmed - aborted.authorized;
                    let fresh = normalize_order_mass(lost - duplicate);
                    duplicate = normalize_order_mass(duplicate);
                    lost = fresh + duplicate;
                }
                // Unacked work is assigned again on reconnect, lease expiry or autoclaim.
                let requeue = match &self.broker {
                    Broker::Rabbitmq { .. } => Some(0),
                    Broker::Nats { ack_wait_ms, .. } => {
                        Some(ticks(f64::from(*ack_wait_ms) / 1e3, dt_s))
                    }
                    Broker::Sqs {
                        visibility_timeout_ms,
                        ..
                    } => Some(ticks(f64::from(*visibility_timeout_ms) / 1e3, dt_s)),
                    Broker::RedisStreams { .. } => Some(w.claim_ticks),
                    Broker::Kafka {
                        consumer: KafkaConsumer::Share,
                        ..
                    } => Some(ticks(30.0, dt_s)),
                    Broker::Kafka {
                        consumer: KafkaConsumer::Group,
                        commit,
                        ..
                    } => {
                        // Losing and regaining consumers both trigger a group rebalance.
                        add_counter(m, qh.rebalances, &mut self.rebal_c, replicas_up);
                        w.fault_rejoin = Some((w.fault_restart_until, replicas_up));
                        w.fault_restart_until = w.fault_restart_until.saturating_add(w.reb_ticks);
                        if *commit == failcraft_schema::OffsetCommit::AfterProcess {
                            w.fault_kafka_uncommitted[0] += lost - duplicate;
                            w.fault_kafka_uncommitted[1] += duplicate;
                        }
                        None
                    }
                };
                if let Some(delay) = requeue
                    && lost > 0.0
                {
                    let due = w
                        .fault_redeliveries
                        .entry(k.saturating_add(delay))
                        .or_default();
                    due[0] += lost - duplicate;
                    due[1] += duplicate;
                }
            }
        }
        if let Some([fresh, duplicate]) = w.fault_redeliveries.remove(&k) {
            self.ready_fresh += fresh;
            self.ready_dup += duplicate;
            add_counter(m, qh.redeliveries, &mut self.redeliv_c, fresh + duplicate);
        }
        if kafka_group && k == w.fault_restart_until {
            let [fresh, duplicate] = std::mem::take(&mut w.fault_kafka_uncommitted);
            self.ready_fresh += fresh;
            self.ready_dup += duplicate;
            add_counter(m, qh.redeliveries, &mut self.redeliv_c, fresh + duplicate);
        }

        if let Some(sql) = &mut w.sql {
            let settled = sql.advance(k, faults.effect(sql.box_ix), &self.broker);
            let wh = &h.workers[w.w_ix];
            let committed: f64 = settled.committed.iter().sum();
            if !tracks_pay {
                add_counter(m, wh.requests[WORKER_OK], &mut w.ok_c, committed);
            }
            add_counter(m, wh.requests[WORKER_FAILED], &mut w.fail_c, settled.failed);
            add_counter(
                m,
                wh.errors[UNAVAILABLE],
                &mut w.sql_unavailable,
                settled.unavailable,
            );
            add_counter(
                m,
                wh.errors[DB_TIMEOUT],
                &mut w.sql_timeout,
                settled.timed_out,
            );
            add_counter(m, qh.dead_letters, &mut self.dlq_c, settled.dead_letters);
            let [fresh, duplicate] = settled.redelivered;
            self.ready_fresh += fresh;
            self.ready_dup += duplicate;
            add_counter(m, qh.redeliveries, &mut self.redeliv_c, fresh + duplicate);
            if committed > 0.0 {
                let observations = w.lat_c.add(committed);
                if observations > 0 {
                    m.observe_ns_n(
                        wh.latency,
                        (settled.latency_s * 1e9 / committed).round() as u64,
                        observations,
                    );
                }
                out.order_creates += committed;
                out.duplicates += settled.committed[1];
                out.db_stmts += committed;
                out.db_commits += committed;
                if let Some(stage) = &mut w.pay {
                    let paying = if tracks_pay {
                        normalize_order_mass(committed)
                    } else {
                        committed
                    };
                    stage.start(k, paying, 1.0);
                } else {
                    out.confirmed += committed;
                    out.early_confirmed += committed;
                }
            }
        }

        // Advance worker payment stages
        if let (Some(pay_ix), Some(stage)) = (w.topo.payment, w.pay.as_mut()) {
            stage.apply_expiry_fault(faults);
            let d = stage.due_worker(k, k >= w.fault_restart_until);
            out.pay_captured[pay_ix] += d.pay_captured;
            out.pay_failed[pay_ix] += d.pay_failed;
            out.pay_timeout[pay_ix] += d.pay_timed_out;
            out.pay_errors[pay_ix] += d.pay_errors;
            out.pay_rate_limited[pay_ix] += d.rate_limited;
            out.pay_unknown[pay_ix] += d.unknown;
            out.pay_pending[pay_ix] += d.pending;
            out.pay_refunded[pay_ix] += d.refunded;
            out.pay_replays[pay_ix] += d.replays;
            out.webhooks[pay_ix] += d.webhooks;
            out.late_captures_delta += d.late_cap_delta;
            if stage.has_expiry {
                out.expired += if tracks_pay {
                    normalize_order_mass(d.expired)
                } else {
                    d.expired
                };
                out.stock_restore += d.expired;
                out.db_commits += d.expiry_txn;
                out.db_stmts += d.expiry_txn * 2.0;
                let mut expired = stage.take_expired_unpaid();
                if !expired.is_empty() {
                    self.pending_age.retain_mut(|(created, queued)| {
                        if let Some(expired) = expired.get_mut(created) {
                            let removed = queued.min(*expired);
                            *queued -= removed;
                            *expired -= removed;
                            self.cancelled_in_q += removed;
                        }
                        *queued > 1e-12
                    });
                }
            }
            let due = Settled {
                confirmed: d.confirmed,
                early: d.early_confirmed,
                restored: d.restored,
                captured_restore: d.worker_captured_restore,
                system_confirmed: d.system_confirmed,
                system_restored: d.system_restored,
                authorized: 0.0,
            };
            let (settled, statements) = if let Some(sql) = &mut w.settlement {
                let purchase_busy = w.sql.as_ref().map_or(0.0, WorkerSql::pool_busy);
                let result = sql.step(
                    k,
                    due,
                    stage.take_payment_settlements(),
                    purchase_busy,
                    faults,
                );
                for payment in result.payments {
                    out.late_captures_delta += stage.commit_payment_settlement(payment);
                }
                let wh = &h.workers[w.w_ix];
                add_counter(
                    m,
                    wh.errors[UNAVAILABLE],
                    &mut w.sql_unavailable,
                    result.interrupted,
                );
                add_counter(
                    m,
                    wh.errors[DB_TIMEOUT],
                    &mut w.sql_timeout,
                    result.timed_out,
                );
                (result.orders, result.statements)
            } else {
                (due, due.confirmed + due.restored * 2.0)
            };
            out.confirmed += settled.confirmed;
            out.early_confirmed += settled.early;
            out.stock_restore += settled.restored;
            out.db_commits += settled.confirmed + settled.restored;
            out.db_stmts += statements;
            if tracks_pay {
                stage.finish_worker_restores(settled.captured_restore);
                add_counter(
                    m,
                    h.workers[w.w_ix].requests[WORKER_OK],
                    &mut w.ok_c,
                    settled.broker_total() + d.worker_acked,
                );
            }
        }

        let nom_conc = f64::from(w.topo.cfg.replicas * w.topo.cfg.concurrency).max(1.0);
        let (inflight_cap, part_cap, part_blocked_frac) = match &self.broker {
            Broker::Rabbitmq { prefetch, .. } => {
                (f64::from(w.topo.cfg.replicas * *prefetch), nom_conc, 0.0)
            }
            Broker::Nats {
                max_ack_pending, ..
            } => (f64::from(*max_ack_pending), nom_conc, 0.0),
            Broker::Kafka {
                partitions,
                key,
                consumer: KafkaConsumer::Group,
                ..
            } => {
                let p = if *key == PartitionKey::Sku {
                    1.0
                } else {
                    f64::from(*partitions)
                };
                // Each Kafka consumer-group partition processes one un-committed message at a time.
                let blk = (self.poison_blocked / p).min(1.0);
                let eff_c = p * (1.0 - blk);
                (nom_conc, eff_c.max(0.0), blk)
            }
            _ => (nom_conc, nom_conc, 0.0),
        };
        let eff_servers = (nom_conc - w.down_slots - w.reb_down_slots)
            .min(inflight_cap)
            .min(part_cap)
            .max(0.0);
        let eff_servers = if k < w.fault_restart_until {
            0.0
        } else {
            eff_servers
        };
        w.station.servers = eff_servers;

        let pay_hold = w
            .pay
            .as_ref()
            .filter(|p| !p.tracks_worker_restarts())
            .map_or(0.0, |p| p.mean_held_s() + 0.0013);
        let ready_tot = self.ready_fresh + self.ready_dup;
        let already_pulled = w.sql.as_ref().map_or_else(
            || {
                w.relay_processing
                    .as_ref()
                    .map_or(w.station.backlog, |processing| {
                        processing.values().flatten().sum()
                    })
            },
            WorkerSql::in_flight,
        );
        let settling = w.settlement.as_ref().map_or(0.0, SettlementSql::in_flight);
        let paying = w.pay.as_ref().map_or(0.0, PaymentStage::worker_in_flight);
        let max_pull = (eff_servers - already_pulled - settling - paying).max(0.0);
        let peek_pull = ready_tot.min(max_pull);
        let peek_dup_frac = if ready_tot > 0.0 {
            self.ready_dup / ready_tot
        } else {
            0.0
        };
        let peek_fresh = peek_pull * (1.0 - peek_dup_frac);
        let q_cancel_share = if peek_fresh > 0.0 && w.pay.is_some() {
            (self.cancelled_in_q / peek_fresh).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let live_pay_frac = 1.0 - q_cancel_share;
        let pay_add = live_pay_frac * pay_hold;
        let exec_mean = self.del_svc.mean_s + w.proc_svc.mean_s + pay_add;
        let exec_m2 = var(self.del_svc)
            + self.del_svc.mean_s * self.del_svc.mean_s
            + var(w.proc_svc)
            + (w.proc_svc.mean_s + pay_add) * (w.proc_svc.mean_s + pay_add)
            + 2.0 * self.del_svc.mean_s * (w.proc_svc.mean_s + pay_add);
        let svc = Service {
            mean_s: exec_mean,
            scv: if exec_mean * exec_mean > 0.0 {
                (exec_m2 / (exec_mean * exec_mean) - 1.0).max(0.0)
            } else {
                0.0
            },
        };

        // Drain from ready pool up to inflight / station concurrency (FIFO: cancelled prefix first)
        let pulled = peek_pull;
        let pull_dup_frac = peek_dup_frac;
        let pulled_dup = pulled * pull_dup_frac;
        let pulled_fresh = pulled - pulled_dup;
        self.ready_fresh = (self.ready_fresh - pulled_fresh).max(0.0);
        self.ready_dup = (self.ready_dup - pulled_dup).max(0.0);
        let cancel_pulled = if w.pay.is_some() && !tracks_outbox_age {
            pulled_fresh.min(self.cancelled_in_q)
        } else {
            0.0
        };
        self.cancelled_in_q = (self.cancelled_in_q - cancel_pulled).max(0.0);
        self.cancelled_ahead = if pulled_fresh > 0.0 {
            cancel_pulled / pulled_fresh
        } else {
            0.0
        };
        let mut live_drain = if tracks_outbox_age {
            0.0
        } else {
            pulled_fresh - cancel_pulled
        };
        while live_drain > 1e-12
            && let Some((_, m_front)) = self.pending_age.front_mut()
        {
            if *m_front <= live_drain {
                live_drain -= *m_front;
                self.pending_age.pop_front();
            } else {
                *m_front -= live_drain;
                live_drain = 0.0;
            }
        }

        let mut processed = Vec::new();
        let (served, dup_frac, wait_s, worker_inflight) = if let Some(processing) =
            &mut w.relay_processing
        {
            if pulled > 0.0 {
                let due =
                    k.saturating_add(ticks(self.del_svc.mean_s + w.proc_svc.mean_s, dt_s).max(1));
                let [fresh, dup] = processing.entry(due).or_default();
                *fresh += pulled_fresh - cancel_pulled;
                *dup += pulled_dup + cancel_pulled;
            }
            self.cancelled_ahead = 0.0;
            let [mut fresh, mut dup] = processing.remove(&k).unwrap_or_default();
            if tracks_outbox_age {
                let cancelled = fresh.min(self.cancelled_in_q);
                self.cancelled_in_q -= cancelled;
                fresh -= cancelled;
                dup += cancelled;
            }
            let served = fresh + dup;
            let dup_frac = if served > 0.0 { dup / served } else { 0.0 };
            (served, dup_frac, 0.0, processing.values().flatten().sum())
        } else if let Some(sql) = &mut w.sql {
            processed = sql.process(
                k,
                [pulled_fresh, pulled_dup],
                self.del_svc.mean_s + w.proc_svc.mean_s,
            );
            let served: f64 = processed.iter().map(|delivery| delivery.total()).sum();
            let dup_frac = if served > 0.0 {
                processed
                    .iter()
                    .map(|delivery| delivery.mass[1])
                    .sum::<f64>()
                    / served
            } else {
                0.0
            };
            (served, dup_frac, 0.0, 0.0)
        } else {
            let incoming = w.station.backlog + pulled;
            let result = w.station.step(pulled, svc, dt_s, None);
            w.waiting_dup = if incoming > 0.0 {
                (w.waiting_dup + pulled_dup) * w.station.backlog / incoming
            } else {
                0.0
            };
            (
                result.served,
                pull_dup_frac,
                result.wait.mean_s(),
                result.busy + w.station.backlog,
            )
        };
        let poison_p = w.topo.cfg.poison_prob;
        let crash_p = w.topo.cfg.crash_prob;

        // Handle lease timeout redeliveries (NATS ack_wait, SQS visibility_timeout)
        let lease_s = match &self.broker {
            Broker::Nats { ack_wait_ms, .. } => Some(f64::from(*ack_wait_ms) / 1e3),
            Broker::Sqs {
                visibility_timeout_ms,
                ..
            } => Some(f64::from(*visibility_timeout_ms) / 1e3),
            Broker::Kafka {
                consumer: KafkaConsumer::Share,
                ..
            } => Some(30.0),
            _ => None,
        };
        let p_lease = lease_s
            .map(|ls| {
                1.0 - cdf_s(
                    &w.topo.cfg.process_time,
                    (ls - self.del_svc.mean_s).max(0.0),
                )
            })
            .unwrap_or(0.0);

        // Process outcomes on `served`
        let poison_m = served * poison_p;
        let non_poison = served - poison_m;
        let crashed_m = non_poison * crash_p;
        let ok_raw = non_poison - crashed_m;

        // Poison handling per broker
        if poison_m > 0.0 {
            let wh = &h.workers[w.w_ix];
            add_counter(m, wh.requests[WORKER_POISON], &mut w.poison_c, poison_m);
            match &self.broker {
                Broker::Kafka {
                    consumer: KafkaConsumer::Group,
                    ..
                } => {
                    // Partition head-of-line block on poison
                    self.poison_blocked += poison_m;
                }
                Broker::Rabbitmq {
                    delivery_limit,
                    dead_letter,
                    ..
                } => {
                    let dl = f64::from((*delivery_limit).max(1));
                    add_counter(
                        m,
                        qh.redeliveries,
                        &mut self.redeliv_c,
                        poison_m * (dl - 1.0),
                    );
                    if *dead_letter {
                        self.dlq_pending.add(k, k + 1, [poison_m]);
                    }
                }
                Broker::Kafka {
                    consumer: KafkaConsumer::Share,
                    ..
                } => {
                    add_counter(m, qh.redeliveries, &mut self.redeliv_c, poison_m * 4.0);
                    self.dlq_pending.add(k, k + 1, [poison_m]);
                }
                Broker::Sqs {
                    max_receive_count,
                    dead_letter,
                    ..
                } => {
                    let mr = f64::from((*max_receive_count).max(1));
                    add_counter(
                        m,
                        qh.redeliveries,
                        &mut self.redeliv_c,
                        poison_m * (mr - 1.0),
                    );
                    if *dead_letter {
                        self.dlq_pending.add(k, k + 1, [poison_m]);
                    }
                }
                Broker::Nats { max_deliver, .. } => {
                    let md = f64::from((*max_deliver).max(1));
                    add_counter(
                        m,
                        qh.redeliveries,
                        &mut self.redeliv_c,
                        poison_m * (md - 1.0),
                    );
                }
                Broker::RedisStreams { .. } => {
                    add_counter(m, qh.redeliveries, &mut self.redeliv_c, poison_m);
                }
            }
        }

        // Crash handling: worker crashes down slots + broker redeliveries / Kafka rebalance
        if crashed_m > 0.0 {
            let wh = &h.workers[w.w_ix];
            add_counter(m, wh.crashes, &mut w.crash_c, crashed_m);
            add_counter(m, wh.requests[WORKER_FAILED], &mut w.fail_c, crashed_m);
            w.down_slots += crashed_m.min(eff_servers);
            let at = k.saturating_add(w.restart_ticks);
            w.down_slots_line.add(k, at, [crashed_m.min(eff_servers)]);

            let commit_before = matches!(
                self.broker,
                Broker::Kafka {
                    commit: failcraft_schema::OffsetCommit::BeforeProcess,
                    ..
                }
            );
            if !commit_before {
                let crash_after_commit = if !self.has_relay { 0.5 } else { 0.0 };
                let red_fresh = crashed_m * (1.0 - crash_after_commit);
                let red_dup = crashed_m * crash_after_commit;
                match &self.broker {
                    Broker::RedisStreams { .. } => {
                        let at_p = k.saturating_add(w.claim_ticks);
                        w.autoclaim_line.add(k, at_p, [red_fresh, red_dup]);
                    }
                    Broker::Kafka { rebalance, .. } => {
                        add_counter(m, qh.redeliveries, &mut self.redeliv_c, crashed_m);
                        add_counter(m, qh.rebalances, &mut self.rebal_c, crashed_m);
                        let rb_slots = match rebalance {
                            Rebalance::Classic => nom_conc,
                            Rebalance::Consumer => {
                                (nom_conc / f64::from(w.topo.cfg.replicas).max(1.0)).max(1.0)
                            }
                        };
                        let at_r = k.saturating_add(w.reb_ticks);
                        w.reb_down_slots += rb_slots;
                        w.reb_line.add(k, at_r, [rb_slots]);
                        self.ready_fresh += red_fresh;
                        self.ready_dup += red_dup;
                    }
                    _ => {
                        add_counter(m, qh.redeliveries, &mut self.redeliv_c, crashed_m);
                        self.ready_fresh += red_fresh;
                        self.ready_dup += red_dup;
                    }
                }
            }
        }

        // Slow live workers exceeding lease_s trigger redeliveries + SQS DLQ
        if p_lease > 0.0 && ok_raw > 0.0 {
            let timed = ok_raw * p_lease;
            match &self.broker {
                Broker::Sqs {
                    max_receive_count,
                    dead_letter,
                    ..
                } => {
                    let mr = f64::from((*max_receive_count).max(1));
                    let reds = timed * (mr - 1.0).min(2.0);
                    add_counter(m, qh.redeliveries, &mut self.redeliv_c, reds);
                    if *dead_letter {
                        self.dlq_pending.add(k, k + 1, [timed]);
                    }
                    self.ready_dup += reds;
                }
                Broker::Nats { max_deliver, .. } => {
                    let mr = f64::from((*max_deliver).max(1));
                    let reds = timed * (mr - 1.0).min(2.0);
                    add_counter(m, qh.redeliveries, &mut self.redeliv_c, reds);
                    self.ready_dup += reds;
                }
                _ => {}
            }
        }

        // Delivered completed messages split into unique vs duplicate deliveries
        let dup_m = ok_raw * dup_frac;
        let cancelled_m = (ok_raw - dup_m) * self.cancelled_ahead;
        let fresh_m = ok_raw - dup_m - cancelled_m;
        let wh = &h.workers[w.w_ix];
        if w.sql.is_none() && !tracks_pay {
            add_counter(m, wh.requests[WORKER_OK], &mut w.ok_c, fresh_m);
        }
        if dup_m + cancelled_m > 0.0 {
            if w.topo.cfg.idempotent || cancelled_m > 0.0 {
                let d_amt = if w.topo.cfg.idempotent { dup_m } else { 0.0 } + cancelled_m;
                add_counter(m, wh.requests[WORKER_DUPLICATE], &mut w.dup_c, d_amt);
            }
            if dup_m > 0.0 && !w.topo.cfg.idempotent && w.sql.is_none() {
                add_counter(m, wh.requests[WORKER_OK], &mut w.ok_c, dup_m);
                out.duplicates += dup_m;
            }
        }

        // Latency observation for worker
        let wh = &h.workers[w.w_ix];
        if w.sql.is_none() {
            let lat_n = w.lat_c.add(ok_raw);
            if lat_n > 0 {
                let lat_ns = ((wait_s + exec_mean) * 1e9).round() as u64;
                m.observe_ns_n(wh.latency, lat_ns, lat_n);
            }
        }

        // Downstream DB & payment calls for `fresh_m` (plus non-idempotent duplicates)
        let active_jobs = if w.topo.cfg.idempotent {
            fresh_m
        } else {
            fresh_m + dup_m
        };
        if let Some(sql) = &mut w.sql {
            if active_jobs > 0.0 {
                let ok_share = ok_raw / served;
                for mut delivery in processed {
                    delivery.mass[0] *= ok_share;
                    delivery.mass[1] *= if w.topo.cfg.idempotent { 0.0 } else { ok_share };
                    sql.enqueue(k, delivery);
                }
            }
            let reserved = w.settlement.as_ref().map_or(0.0, SettlementSql::pool_busy);
            sql.start_waiting(k, faults.effect(sql.box_ix), reserved);
        } else if active_jobs > 0.0 {
            if !self.has_relay {
                // MsgKind::OrderRequested -> worker creates the order
                out.order_creates += active_jobs;
                if is_kv_stock {
                    out.db_stmts += active_jobs;
                    out.db_commits += active_jobs;
                } else {
                    // Direct SQL path already claimed stock; worker inserts order
                    out.db_stmts += active_jobs;
                    out.db_commits += active_jobs;
                }
            }
            if let Some(stage) = &mut w.pay {
                let mut paying = if tracks_pay {
                    normalize_order_mass(active_jobs)
                } else {
                    active_jobs
                };
                if tracks_outbox_age {
                    while paying > 1e-12
                        && let Some((created, available)) = self.pending_age.front_mut()
                    {
                        let mass = if (paying - *available).abs() <= 1e-12 {
                            paying
                        } else {
                            paying.min(*available)
                        };
                        stage.start_delivery(k, Some(*created), mass, 1.0);
                        paying -= mass;
                        *available -= mass;
                        if *available <= 1e-12 {
                            self.pending_age.pop_front();
                        }
                    }
                }
                if paying > 1e-12 {
                    stage.start(k, paying, 1.0);
                }
            } else if !self.has_relay {
                out.confirmed += active_jobs;
                out.early_confirmed += active_jobs;
            }
        }

        let tot_depth = self.ready_fresh + self.ready_dup + part_blocked_frac * 100.0;
        let paying = w.pay.as_ref().map_or(0.0, PaymentStage::worker_in_flight);
        let inflight_now =
            (w.sql.as_ref().map_or(worker_inflight, WorkerSql::in_flight) + settling + paying)
                .min(inflight_cap);
        m.set_gauge(qh.queue_depth, self.ready_fresh + self.ready_dup);
        m.set_gauge(qh.inflight, inflight_now);
        if let Some(lag_g) = qh.consumer_lag {
            m.set_gauge(lag_g, tot_depth + inflight_now);
        }
    }

    pub(crate) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(self.pub_blocked);
        push(self.ready_fresh);
        push(self.ready_dup);
        push(self.poison_blocked);
        for w in &self.workers {
            push(w.station.backlog);
            push(w.down_slots);
            push(w.reb_down_slots);
            if let Some(s) = &w.pay {
                s.state_bits(push);
            }
            if let Some(processing) = &w.relay_processing {
                for (&due, &[fresh, dup]) in processing {
                    push(due as f64);
                    push(fresh);
                    push(dup);
                }
            }
            if let Some(sql) = &w.sql {
                push(sql.in_flight());
            }
            if let Some(sql) = &w.settlement {
                push(sql.in_flight());
            }
            if w.sql.is_some() || w.settlement.is_some() {
                push(w.sql_unavailable.total());
                push(w.sql_timeout.total());
            }
        }
    }
}

/// Periodic `Reconciler` (`interval_ms`, `repair_stock`, `repair_payments`, `settle_after_ms`).
pub(crate) struct ReconcilerFlow {
    pub r_ix: usize,
    pub interval_ticks: usize,
    pub interval_s: f64,
    pub settle_after_ticks: usize,
    pub repair_stock: bool,
    pub repair_payments: bool,
    pub stock_c: Carry,
    pub cancel_c: Carry,
    pub confirm_c: Carry,
    pub refund_c: Carry,
    pub(super) payment: Option<usize>,
    pub(super) sql: Option<ReconcilerSql>,
}

pub(super) fn supports_reconciler_sql(topo: &Topology) -> bool {
    let active = topo
        .reconcilers
        .iter()
        .filter(|r| r.cfg.repair_stock || r.cfg.repair_payments);
    // Flow currently selects from one provider's late captures and queued orders.
    active.clone().count() <= 1
        && active.filter_map(|r| r.order_store).all(|store| {
            !matches!(
                topo.stores[store].cfg,
                StoreCfg::Nosql(_) | StoreCfg::CacheKv(_)
            )
        })
        && topo.payments.len() <= 1
        && (topo.expiry.is_none()
            || (super::async_sql::supports_expiry(topo)
                && topo.payments.iter().enumerate().all(|(pay, (_, cfg))| {
                    (matches!(cfg.capture, Capture::Immediate {})
                        && matches!(cfg.pending, PendingMode::Off {})
                        && matches!(cfg.webhooks, Webhooks::Off {}))
                        || (!topo.checkouts.iter().any(|c| c.payment == Some(pay))
                            && topo.workers.iter().enumerate().all(|(w, worker)| {
                                worker.payment != Some(pay) || has_worker_restart(topo, w)
                            }))
                })
                && topo
                    .checkouts
                    .iter()
                    .filter(|c| c.payment.is_some())
                    .all(|c| c.cfg.payment_retry.max_attempts <= 1)
                && topo
                    .workers
                    .iter()
                    .enumerate()
                    .filter(|(_, worker)| worker.payment.is_some())
                    .all(|(w, worker)| {
                        worker.cfg.payment_retry.max_attempts <= 1 || has_worker_restart(topo, w)
                    })))
}

fn has_reconciliation_fault(rt: &ReconcilerTopo, topo: &Topology) -> bool {
    rt.order_store
        .is_some_and(|store| super::async_sql::has_fault(topo, store))
        || (rt.cfg.repair_payments
            && rt.payment.is_some_and(|pay| {
                topo.faults.iter().any(|fault| {
                    fault.fault.target == Role::PaymentProvider
                        && fault.targets.contains(&topo.payments[pay].0)
                }) || topo.workers.iter().enumerate().any(|(w, worker)| {
                    worker.payment == Some(pay)
                        && has_worker_restart(topo, w)
                        && supports_paid_restart(topo, w)
                })
            }))
}

pub(super) fn reconciles_expiry(topo: &Topology) -> bool {
    topo.expiry.is_some()
        && supports_reconciler_sql(topo)
        && topo
            .reconcilers
            .iter()
            .any(|r| r.cfg.repair_payments && has_reconciliation_fault(r, topo))
}

#[derive(Clone, Copy)]
pub(crate) struct ReconciledPayment {
    pub(super) worker: usize,
    pub(super) settlement: PaymentSettlement,
}

pub(super) struct ReconcilerSql {
    scan: Timing,
    confirm: Timing,
    restore: Timing,
    active_scan: Option<Transaction>,
    active_confirm: Option<(f64, Transaction)>,
    active_payments: Vec<ReconciledPayment>,
    active_restore: Option<(f64, Transaction)>,
    waiting: VecDeque<(Settled, Option<ReconciledPayment>)>,
    /// Captured orders that remain claimed until a successful confirmation.
    pub(super) claimed_captures: f64,
}

impl ReconcilerSql {
    fn new(rt: &ReconcilerTopo, topo: &Topology, dt_s: f64) -> Option<Self> {
        let store = rt.order_store?;
        if !has_reconciliation_fault(rt, topo) || !supports_reconciler_sql(topo) {
            return None;
        }
        let cfg = &topo.stores[store].cfg;
        let restore = if matches!(topo.stores[topo.stock_store].cfg, StoreCfg::CacheKv(_)) {
            order_only(TxnKind::Restore, false)
        } else {
            program_of(cfg, TxnKind::Restore)
        };
        Some(Self {
            scan: Timing::for_program(topo, store, dt_s, system_read(cfg)),
            confirm: Timing::for_program(topo, store, dt_s, confirm(cfg, topo.expiry.is_some())),
            restore: Timing::for_program(topo, store, dt_s, restore),
            active_scan: None,
            active_confirm: None,
            active_payments: Vec::new(),
            active_restore: None,
            waiting: VecDeque::new(),
            claimed_captures: 0.0,
        })
    }

    pub(super) fn start_writes(
        &mut self,
        k: usize,
        ordered: impl IntoIterator<Item = (Settled, Option<ReconciledPayment>)>,
        faults: &Timeline,
    ) {
        for (orders, payment) in ordered {
            self.claimed_captures += orders.confirmed - orders.authorized;
            self.waiting.push_back((orders, payment));
        }
        self.start_next(k, faults.effect(self.scan.box_ix));
    }

    fn start_next(&mut self, k: usize, effect: Effect) {
        let mut next = Settled::default();
        while next.total() < 1.0 - 1e-9
            && let Some((front, payment)) = self.waiting.front_mut()
        {
            let total = front.total();
            if total <= 1e-12 {
                self.waiting.pop_front();
                continue;
            }
            let share = ((1.0 - next.total()) / total).min(1.0);
            let confirmed = front.confirmed * share;
            let restored = front.restored * share;
            next.confirmed += confirmed;
            next.restored += restored;
            front.confirmed -= confirmed;
            front.restored -= restored;
            if let Some(payment) = payment {
                let mut started = *payment;
                let orders = &mut started.settlement.orders;
                orders.confirmed = confirmed;
                orders.authorized = confirmed;
                orders.restored = restored;
                self.active_payments.push(started);
            }
        }
        let mass = next.total();
        if (mass - 1.0).abs() <= 1e-12 {
            // Summing cohort fractions can put a full order just below the counter boundary.
            next.confirmed /= mass;
            next.restored /= mass;
            for payment in &mut self.active_payments {
                payment.settlement.orders = payment.settlement.orders.scaled(1.0 / mass);
            }
        }
        // These are mutually exclusive outcomes for one order's worth of demand.
        self.active_confirm =
            (next.confirmed > 1e-12).then(|| (next.confirmed, self.confirm.start(k, effect)));
        self.active_restore =
            (next.restored > 1e-12).then(|| (next.restored, self.restore.start(k, effect)));
    }

    fn advance_write(
        active: &mut Option<(f64, Transaction)>,
        k: usize,
        timing: Timing,
        effect: Effect,
    ) -> f64 {
        let Some((mass, txn)) = active else {
            return 0.0;
        };
        match txn.advance(k, timing, effect) {
            Status::Active => 0.0,
            status => {
                let committed = if matches!(status, Status::Committed) {
                    *mass
                } else {
                    0.0
                };
                *active = None;
                committed
            }
        }
    }

    fn step(
        &mut self,
        k: usize,
        scheduled: bool,
        faults: &Timeline,
        payments: &mut Vec<ReconciledPayment>,
    ) -> (bool, Settled) {
        let effect = faults.effect(self.scan.box_ix);
        if self.active_confirm.is_some() || self.active_restore.is_some() {
            let mut completed = Settled {
                confirmed: Self::advance_write(&mut self.active_confirm, k, self.confirm, effect),
                restored: Self::advance_write(&mut self.active_restore, k, self.restore, effect),
                ..Settled::default()
            };
            self.active_payments
                .retain(|payment| match payment.settlement.key {
                    PaymentSettlementKey::Authorization(_) if self.active_confirm.is_none() => {
                        if completed.confirmed > 0.0 {
                            completed.authorized += payment.settlement.orders.authorized;
                            payments.push(*payment);
                        }
                        false
                    }
                    PaymentSettlementKey::Restore(_) if self.active_restore.is_none() => {
                        if completed.restored > 0.0 {
                            payments.push(*payment);
                        }
                        false
                    }
                    _ => true,
                });
            self.claimed_captures =
                (self.claimed_captures - completed.confirmed + completed.authorized).max(0.0);
            if self.active_confirm.is_none() && self.active_restore.is_none() {
                self.start_next(k, effect);
            }
            if completed.total() > 0.0
                || self.active_confirm.is_some()
                || self.active_restore.is_some()
            {
                return (false, completed);
            }
        }
        if let Some(active) = &mut self.active_scan {
            match active.advance(k, self.scan, effect) {
                Status::Active => return (false, Settled::default()),
                Status::Committed => {
                    self.active_scan = None;
                    return (true, Settled::default());
                }
                Status::Interrupted => self.active_scan = None,
            }
        }
        if scheduled {
            self.active_scan = Some(self.scan.start(k, effect));
        }
        (false, Settled::default())
    }

    pub(super) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        for (orders, _) in &self.waiting {
            push(orders.confirmed);
            push(orders.restored);
        }
        push(self.claimed_captures);
        push(self.active_scan.as_ref().map_or(0.0, |txn| txn.due as f64));
        for (mass, txn) in [self.active_confirm.as_ref(), self.active_restore.as_ref()]
            .into_iter()
            .flatten()
        {
            push(*mass);
            push(txn.due as f64);
        }
    }
}

impl ReconcilerFlow {
    pub(crate) fn new(r_ix: usize, topo: &Topology, dt_s: f64) -> ReconcilerFlow {
        let rt = &topo.reconcilers[r_ix];
        let interval_s = f64::from(rt.cfg.interval_ms) / 1e3;
        ReconcilerFlow {
            r_ix,
            interval_ticks: ticks(interval_s, dt_s).max(1),
            interval_s,
            settle_after_ticks: ticks(f64::from(rt.cfg.settle_after_ms) / 1e3, dt_s),
            repair_stock: rt.cfg.repair_stock,
            repair_payments: rt.cfg.repair_payments,
            stock_c: Carry::default(),
            cancel_c: Carry::default(),
            confirm_c: Carry::default(),
            refund_c: Carry::default(),
            payment: rt.payment,
            sql: ReconcilerSql::new(rt, topo, dt_s),
        }
    }

    pub(crate) fn step(
        &mut self,
        k: usize,
        faults: &Timeline,
        m: &mut Metrics,
        h: &Handles,
        out: &mut AsyncTickDelta,
    ) {
        if !self.repair_stock && !self.repair_payments {
            return;
        }
        let scheduled = k > 0 && k.is_multiple_of(self.interval_ticks);
        if let Some(sql) = &mut self.sql {
            let (scanned, completed) = sql.step(k, scheduled, faults, &mut out.recon_payments);
            out.stock_restore += completed.restored;
            out.confirmed += completed.confirmed;
            out.late_captures_delta -= completed.confirmed - completed.authorized;
            out.db_commits += completed.restored + completed.confirmed;
            out.db_stmts += completed.restored * sql.restore.statements as f64
                + completed.confirmed * sql.confirm.statements as f64;
            add_counter(
                m,
                h.reconcilers[self.r_ix][RECON_CANCEL],
                &mut self.cancel_c,
                completed.restored,
            );
            add_counter(
                m,
                h.reconcilers[self.r_ix][RECON_CONFIRM],
                &mut self.confirm_c,
                completed.confirmed,
            );
            if !scanned {
                return;
            }
        } else if !scheduled {
            return;
        }
        out.db_commits += 1.0;
        out.db_stmts += 1.0;
        out.recon_ix = self.r_ix;
        if self.repair_stock {
            out.recon_stock_due = true;
        }
        if self.repair_payments {
            out.recon_payments_due = true;
            out.recon_settle_ticks = self.settle_after_ticks;
            out.recon_interval_s = self.interval_s;
        }
    }
}
