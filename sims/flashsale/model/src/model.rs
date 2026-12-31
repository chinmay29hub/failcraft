//! The FlashSale model: buyers, load balancers, the checkout request flow (D5) and the event
//! loop. Database semantics live in `sql/`, which reports back through `Effect`s.

use std::collections::VecDeque;

use failcraft_engine_core::rand_core::Rng;
use failcraft_engine_core::{
    Ctx, Model, RngStreams, SampleNs, SimTime, Traceable, Xoshiro256PlusPlus, fnv1a64, splitmix64,
    unit_f64,
};
use failcraft_schema::{
    AbortReason, Arrival, Backoff, Broker, FlashSaleParams, GcPause, HistSummary, KvFlavor,
    LbAlgorithm, OnZero, OutboxMode, RejectReason, Scenario, Seed, StockCheck, StockStrategy,
};
use hdrhistogram::Histogram;

use crate::edge::{EdgeState, EdgeStep};
use crate::entities::{
    Attempt, Bot, Buyer, EvKind, Idem, KeyWrite, NONE, Order, OrderStatus, Outcome, Slab, TxnKind,
};
use crate::expiry::Expiry;
use crate::faults::{self, Faults};
use crate::k8s::chaos::{LinkHop, LinkVerdict};
use crate::k8s::mesh::HopKind;
use crate::k8s::{K8sEvent, K8sState};
use crate::kv::{Kv, KvOp, KvReply};
use crate::metrics::{self, Handles};
use crate::outbox::Relay;
use crate::payment::{Caller, PayBox, Payment};
use crate::pooler::Pooler;
use crate::queue::{MsgKind, Producer, Queue};
use crate::reconciler::Reconciler;
use crate::replica::Replicas;
use crate::resources::{Gate, Pool, PoolGrant, Servers};
use crate::sql::{Db, Effect, End, times};
use crate::traffic::bot_schedule;
use crate::truth::{SummaryInput, Truth, build_summary};
use crate::validate::{EdgeCfg, StoreCfg, Target, Topology};
use crate::worker::{Job, Worker};

pub(crate) const MS: u64 = 1_000_000;
/// Unused `Attempt::lb_path` slot.
const NO_HOP: u16 = u16::MAX;

/// Every event of the model. `NextArrival { cursor }` makes buyer `arrivals[cursor]` send its
/// first attempt.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    NextArrival {
        cursor: u32,
    },
    Send {
        attempt: u32,
    },
    ClientTimeout {
        attempt: u32,
        tgen: u32,
    },
    AppDone {
        attempt: u32,
        r#gen: u32,
    },
    StmtDone {
        txn: u32,
        seq: u32,
    },
    WaitTimeout {
        txn: u32,
        seq: u32,
    },
    PoolTimeout {
        attempt: u32,
        r#gen: u32,
    },
    Backoff {
        attempt: u32,
        r#gen: u32,
    },
    ClientRetry {
        buyer: u32,
    },
    PaymentDone {
        attempt: u32,
    },
    PaymentDeadline {
        attempt: u32,
    },
    LateCapture {
        order: u32,
    },
    /// D7: the group-commit window of `(store, sku)` opened as `gen` closes.
    BatchClose {
        store: u16,
        sku: u16,
        r#gen: u32,
    },
    /// D8: txn `txn`'s commit (or a group-commit writer's batch, `seq` 0) clears its Raft
    /// round trip.
    RaftDone {
        txn: u32,
        seq: u32,
    },
    /// D8: TiDB's PD server hands txn `txn` its start timestamp.
    TsoDone {
        txn: u32,
        seq: u32,
    },
    /// D11: replica `replica` of store `store` applies stock row `row`'s committed `value`.
    ReplicaApply {
        store: u16,
        replica: u16,
        row: u32,
        value: i64,
    },
    /// D12: the kv lock that `token` took on kv `kv` reaches its TTL.
    LockExpire {
        kv: u16,
        token: u32,
    },
    /// D13: kv `kv`'s server finished command `cmd`.
    KvDone {
        kv: u16,
        cmd: u32,
    },
    /// D13: replica `replica` of kv `kv` applies the stock writes up to `seq`.
    KvReplicate {
        kv: u16,
        replica: u16,
        seq: u32,
    },
    /// Sync replication: the replicas acked kv `kv`'s write `ack`; its reply goes out.
    KvAck {
        kv: u16,
        ack: u32,
    },
    /// D21: scenario fault `ix` hits its boxes.
    FaultFire {
        ix: u16,
    },
    /// D15: the provider finishes call `n` of payment `payment`.
    PayDone {
        payment: u32,
        n: u32,
    },
    /// D15: the caller's timeout or backoff after call `n` ran out: call again or give up.
    PayRetry {
        payment: u32,
        n: u32,
    },
    /// The saga's Pay attempt of `payment` ended: its activity slot frees (when still on call `n`).
    SagaSlotFree {
        payment: u32,
        n: u32,
    },
    /// The saga's task queue hands its next Pay attempt to a freed slot.
    SagaSlotStart {
        payment: u32,
    },
    /// D15: a webhook copy reaches the caller box; `copy` is the event's index × 2, plus 1 for
    /// the duplicate.
    Webhook {
        payment: u32,
        copy: u32,
    },
    /// D15: status check `n` of a pending payment.
    StatusCheck {
        payment: u32,
        n: u32,
    },
    /// D15: the provider settles a pending payment, or late-authorizes a declined one.
    Settle {
        payment: u32,
    },
    /// D15: the caller captures a delayed-capture authorization.
    Capture {
        payment: u32,
    },
    /// D15: an authorization never captured voids itself.
    AutoVoid {
        payment: u32,
    },
    /// D16: queue `queue` finished publishing `msg`.
    Published {
        queue: u16,
        msg: u32,
    },
    /// D16: queue `queue` finished delivering `msg` (delivery `n`, 1-based).
    Deliver {
        queue: u16,
        msg: u32,
        n: u32,
    },
    /// D18: worker job `job` finished its current step (`gen`).
    JobStep {
        job: u32,
        r#gen: u32,
    },
    /// D16: a NATS or SQS delivery lease (`n` = `lease_gen`) expired without an ack.
    LeaseExpire {
        queue: u16,
        msg: u32,
        n: u32,
    },
    /// D18: crashed worker replica comes back up.
    WorkerRestart {
        worker: u16,
        replica: u16,
    },
    /// D16: a Kafka consumer-group rebalance finished.
    RebalanceDone {
        queue: u16,
        r#gen: u32,
    },
    /// D16: a Redis Streams worker runs `XAUTOCLAIM`.
    Autoclaim {
        queue: u16,
        worker: u16,
    },
    /// D19: outbox relay poll tick or CDC lag delivery.
    RelayTick {
        relay: u16,
        r#gen: u32,
    },
    /// D19: crashed outbox relay restarts and republishes `sending`.
    RelayRestart {
        relay: u16,
        r#gen: u32,
    },
    /// D20: background reservation expiry sweep tick.
    ExpiryTick,
    /// D13/D20: background reconciler sweep tick.
    ReconcileTick {
        reconciler: u16,
    },
    /// K1–K15: Kubernetes control-plane and pod lifecycle events.
    K8s(K8sEvent),
    /// P2c D6/D16: periodic buyer refresh while primary attempt awaits a reply.
    Refresh {
        attempt: u32,
        tgen: u32,
    },
    /// P2c D4/D10/D16: buyer patience expired.
    Abandon {
        attempt: u32,
        tgen: u32,
    },
    /// P2c D3/D16: continue to next edge hop or core front after edge delay.
    EdgeNext {
        attempt: u32,
    },
    /// P2c D7/D16: a bot's next account sends.
    BotNext {
        bot: u32,
    },
    /// P2c D10/D16: shuffled prequeue opens and shuffles its pre-start queue.
    RoomOpen {
        edge: u16,
    },
    /// P2c D10/D16: FIFO / shuffled prequeue waiting-room admission tick.
    RoomTick {
        edge: u16,
    },
    /// P2c D10/D16: waiting-room client poll (`fair_timestamp` / `random`).
    RoomPoll {
        attempt: u32,
        tgen: u32,
    },
    /// P2c D10/D16: waiting-room datacenter active-count sync.
    RoomSync {
        edge: u16,
    },
    /// P2c D10/D16: waiting-room admitted session expired.
    SessionExpire {
        identity: u32,
        r#gen: u32,
    },
    /// P2c D11/D16: lottery entry window closes and winners are drawn.
    LotteryDraw {
        edge: u16,
    },
    /// P2c D11/D16: lottery winner receives token and starts checkout attempt.
    TokenNotify {
        identity: u32,
    },
    /// P2c D12/D16: CDN origin fetch completed.
    OriginDone {
        edge: u16,
        fetch: u32,
    },
    /// P2c D13/D16: timed scenario fault starts.
    FaultStart {
        fault: u16,
    },
    /// P2c D13/D16: timed scenario fault ends.
    FaultEnd {
        fault: u16,
    },
    /// A drain's end of sends, where its fault cut may be due (`FlashSale::cut_due`).
    FaultCut,
    /// A rejection decided at an edge box or proxy reaches the caller after that hop's own time.
    Reply {
        attempt: u32,
        outcome: Outcome,
    },
}

/// `(variant index, entity id, seq or gen)`, so swapping which entity wins changes the hash.
impl Traceable for Event {
    fn trace_key(&self) -> u64 {
        let (kind, id, second): (u64, u32, u32) = match *self {
            Event::NextArrival { cursor } => (0, cursor, 0),
            Event::Send { attempt } => (1, attempt, 0),
            Event::ClientTimeout { attempt, tgen } => (2, attempt, tgen),
            Event::AppDone { attempt, r#gen } => (3, attempt, r#gen),
            Event::StmtDone { txn, seq } => (4, txn, seq),
            Event::WaitTimeout { txn, seq } => (5, txn, seq),
            Event::PoolTimeout { attempt, r#gen } => (6, attempt, r#gen),
            Event::Backoff { attempt, r#gen } => (7, attempt, r#gen),
            Event::ClientRetry { buyer } => (8, buyer, 0),
            Event::PaymentDone { attempt } => (9, attempt, 0),
            Event::PaymentDeadline { attempt } => (10, attempt, 0),
            Event::LateCapture { order } => (11, order, 0),
            Event::BatchClose { store, sku, .. } => (12, u32::from(store), u32::from(sku)),
            Event::RaftDone { txn, seq } => (13, txn, seq),
            Event::TsoDone { txn, seq } => (14, txn, seq),
            // D24: the second field is the low 32 bits of `value`
            Event::ReplicaApply { store, value, .. } => (15, u32::from(store), value as u32),
            Event::LockExpire { kv, token } => (16, u32::from(kv), token),
            Event::KvDone { kv, cmd } => (17, u32::from(kv), cmd),
            Event::KvReplicate { kv, replica, .. } => (18, u32::from(kv), u32::from(replica)),
            Event::FaultFire { ix } => (19, u32::from(ix), 0),
            Event::KvAck { kv, ack } => (52, u32::from(kv), ack),
            Event::PayDone { payment, n } => (20, payment, n),
            Event::PayRetry { payment, n } => (21, payment, n),
            Event::SagaSlotFree { payment, n } => (53, payment, n),
            Event::SagaSlotStart { payment } => (54, payment, 0),
            Event::Webhook { payment, copy } => (22, payment, copy),
            Event::StatusCheck { payment, n } => (23, payment, n),
            Event::Settle { payment } => (24, payment, 0),
            Event::Capture { payment } => (25, payment, 0),
            Event::AutoVoid { payment } => (26, payment, 0),
            Event::Published { queue, msg } => (27, u32::from(queue), msg),
            Event::Deliver { queue, msg, .. } => (28, u32::from(queue), msg),
            Event::JobStep { job, r#gen } => (29, job, r#gen),
            Event::LeaseExpire { queue, msg, .. } => (30, u32::from(queue), msg),
            Event::WorkerRestart { worker, replica } => (31, u32::from(worker), u32::from(replica)),
            Event::RebalanceDone { queue, r#gen } => (32, u32::from(queue), r#gen),
            Event::Autoclaim { queue, worker } => (33, u32::from(queue), u32::from(worker)),
            Event::RelayTick { relay, r#gen } => (34, u32::from(relay), r#gen),
            Event::RelayRestart { relay, r#gen } => (35, u32::from(relay), r#gen),
            Event::ExpiryTick => (36, 0, 0),
            Event::ReconcileTick { reconciler } => (37, u32::from(reconciler), 0),
            Event::Refresh { attempt, tgen } => (38, attempt, tgen),
            Event::Abandon { attempt, tgen } => (39, attempt, tgen),
            Event::EdgeNext { attempt } => (40, attempt, 0),
            Event::BotNext { bot } => (41, bot, 0),
            Event::RoomOpen { edge } => (42, u32::from(edge), 0),
            Event::RoomTick { edge } => (43, u32::from(edge), 0),
            Event::RoomPoll { attempt, tgen } => (44, attempt, tgen),
            Event::RoomSync { edge } => (45, u32::from(edge), 0),
            Event::SessionExpire { identity, r#gen } => (46, identity, r#gen),
            Event::LotteryDraw { edge } => (47, u32::from(edge), 0),
            Event::TokenNotify { identity } => (48, identity, 0),
            Event::OriginDone { edge, fetch } => (49, u32::from(edge), fetch),
            Event::FaultStart { fault } => (50, u32::from(fault), 0),
            Event::FaultEnd { fault } => (51, u32::from(fault), 0),
            Event::FaultCut => (55, 0, 0),
            Event::Reply { attempt, outcome } => (56, attempt, metrics::outcome_ix(outcome) as u32),
            Event::K8s(e) => e.trace_parts(),
        };
        // nested, so `second` never overlaps the bits of `kind` or `id`
        splitmix64(splitmix64((kind << 32) | u64::from(id)) ^ u64::from(second))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StockView {
    pub row_value: i64,
    pub version: u64,
    pub orders_created: u64,
    pub confirmed: u64,
    pub true_remaining: i64,
    pub lost_updates: u64,
}

/// Payment-side counters and the orders' states. `captured` and `failed` count every capture
/// and decline the provider made, late ones included; `late_captures` counts the P2a path's.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaymentView {
    pub captured: u64,
    pub failed: u64,
    pub timed_out: u64,
    pub late_captures: u64,
    pub orders_pending: u64,
    pub orders_confirmed: u64,
    pub orders_cancelled: u64,
    /// D15: refunds, 202 answers, 429s, stored 500s, dropped replies, webhook copies delivered.
    pub refunded: u64,
    pub pending: u64,
    pub rate_limited: u64,
    pub errors: u64,
    pub unknown: u64,
    pub webhooks: u64,
    /// D20: late captures refunded after reservation expiry cancelled the order.
    pub expired_refunds: u64,
}

/// Client-side per-attempt outcomes plus DB counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutcomeCounts {
    pub ok: u64,
    pub sold_out: u64,
    pub payment_failed: u64,
    pub limit_exceeded: u64,
    pub error: u64,
    /// D15: answered `pending`.
    pub pending: u64,
    pub client_timeout: u64,
    pub serialization_failures: u64,
    /// D4: MySQL deadlock victims.
    pub deadlocks: u64,
    pub db_timeouts: u64,
    pub too_many_clients: u64,
    pub unique_violations: u64,
    pub optimistic_conflicts: u64,
    pub checkout_retries: u64,
    pub buyer_retries: u64,
    pub lock_waits: u64,
    pub unresolved_attempts: u64,
    pub throttled: u64,
    pub blocked: u64,
    pub not_selected: u64,
    pub not_started: u64,
    pub entered: u64,
    pub abandoned: u64,
    pub refreshes: u64,
    pub unavailable: u64,
    pub connection_lost: u64,
}

/// P2c D4: `Throttled{retry_after_ms > 0}` overrides planned backoff; otherwise returns `planned_ns`.
pub(crate) fn retry_delay_ns(o: &Outcome, planned_ns: u64) -> u64 {
    match *o {
        Outcome::Throttled { retry_after_ms } if retry_after_ms > 0 => {
            u64::from(retry_after_ms) * MS
        }
        _ => planned_ns,
    }
}

/// `min(cap, base · 2^(retry_no − 1))` ms for exponential and full-jitter backoff; `retry_no`
/// is 1-based. Full jitter and decorrelated jitter draw from `rng`; `prev_ns` is only used by
/// decorrelated jitter.
pub fn backoff_ns(b: &Backoff, retry_no: u32, prev_ns: u64, rng: &mut impl Rng) -> u64 {
    let bound_ms = |base: u32, cap: u32| {
        let factor = 1u64
            .checked_shl(retry_no.saturating_sub(1))
            .unwrap_or(u64::MAX);
        u64::from(base).saturating_mul(factor).min(u64::from(cap))
    };
    match *b {
        Backoff::None {} => 0,
        Backoff::Fixed { ms } => u64::from(ms) * MS,
        Backoff::Exponential { base_ms, cap_ms } => bound_ms(base_ms, cap_ms) * MS,
        Backoff::FullJitter { base_ms, cap_ms } => {
            rng.next_u64() % (bound_ms(base_ms, cap_ms) * MS + 1)
        }
        Backoff::DecorrelatedJitter { base_ms, cap_ms } => {
            let base = u64::from(base_ms) * MS;
            let cap = u64::from(cap_ms) * MS;
            let prev = if prev_ns == 0 { base } else { prev_ns };
            let hi = base.max(prev.saturating_mul(3)).min(cap);
            if hi <= base {
                hi
            } else {
                base + (rng.next_u64() % (hi - base + 1))
            }
        }
    }
}

/// D1: arrival time of buyer `i` from its uniform draw `u`, floored to whole ns.
pub(crate) fn arrival_ns(a: &Arrival, i: u32, u: f64) -> u64 {
    let spike = |window_ms: u32| (window_ms as f64 * 1e6 * (1.0 - libm::sqrt(1.0 - u))) as u64;
    match *a {
        Arrival::Spike { window_ms } => spike(window_ms),
        Arrival::Uniform { window_ms } => (window_ms as f64 * 1e6 * u) as u64,
        Arrival::Waves {
            count,
            window_ms,
            gap_ms,
        } => u64::from(i % count)
            .saturating_mul((u64::from(window_ms) + u64::from(gap_ms)) * MS)
            .saturating_add(spike(window_ms)),
    }
}

/// PD1: one buyer's plan (D1 + D2 draws), a function of seed and scenario only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedBuyer {
    pub buyer: u32,
    /// Position by `(send_ns, buyer)`.
    pub rank: u32,
    pub arrive_ns: u64,
    /// `arrive_ns` + think time: when the first request goes out.
    pub send_ns: u64,
    pub double_click: bool,
    /// Always drawn, so later draws never depend on `double_click`.
    pub double_click_delay_ns: u64,
    /// `max_attempts - 1` entries: the k-th client retry waits `retry_backoff_ns[k - 1]`.
    pub retry_backoff_ns: Vec<u64>,
    #[doc(hidden)]
    pub honest_ns: u64,
}

/// The brief's name for [`PlannedBuyer`] (P6a calls it `PlannedBuyer`).
pub type ScheduledBuyer = PlannedBuyer;

/// PD1, D1 + D2 (common random numbers): every buyer's arrival and behaviour, in buyer-id
/// order. Stream `arrivals` gives one draw per buyer; stream `buyer/{i}` gives think time, the
/// double-click draw, the double-click delay, then the client retry backoffs. These are the
/// streams `ctx.stream` returns for `seed`. It takes no design, so every design and real mode's
/// traffic generator see the same buyers; the model builds its buyers from it.
pub fn buyer_schedule(scenario: &Scenario, seed: Seed) -> Vec<PlannedBuyer> {
    let b = &scenario.buyers;
    let streams = RngStreams::new(seed.0);
    let mut arrivals = streams.stream("arrivals");
    let mut plans: Vec<PlannedBuyer> = (0..b.count)
        .map(|i| {
            let arrive_ns = arrival_ns(&b.arrival, i, unit_f64(&mut arrivals));
            let mut stream = streams.stream(&format!("buyer/{i}"));
            let think = b.think_time.sample_ns(&mut stream);
            let double_click = unit_f64(&mut stream) < b.double_click_prob;
            let double_click_delay_ns = b.double_click_delay.sample_ns(&mut stream);
            // validation caps max_attempts, which bounds this per-buyer Vec
            let mut prev_ns = 0u64;
            let retry_backoff_ns = (1..b.retry.max_attempts)
                .map(|n| {
                    let d = backoff_ns(&b.retry.backoff, n, prev_ns, &mut stream);
                    prev_ns = d;
                    d
                })
                .collect();
            let (send_ns, honest_ns) = crate::traffic::skewed_send_and_honest(
                arrive_ns.saturating_add(think),
                scenario.sale.as_ref(),
                seed,
                i,
            );
            PlannedBuyer {
                buyer: i,
                rank: 0,
                arrive_ns,
                send_ns,
                double_click,
                double_click_delay_ns,
                retry_backoff_ns,
                honest_ns,
            }
        })
        .collect();
    let mut order: Vec<(u64, u32)> = plans.iter().map(|p| (p.honest_ns, p.buyer)).collect();
    order.sort_unstable();
    for (rank, &(_, i)) in order.iter().enumerate() {
        plans[i as usize].rank = rank as u32;
    }
    plans
}

/// Capacity hint, capped so hostile sizes cannot reserve memory up front; Vecs grow past it.
fn reserve(n: u64) -> usize {
    n.min(1 << 16) as usize
}

/// Why `route` found no replica.
enum Route {
    NoEndpoint,
    Parked,
}

pub(crate) struct Lb {
    rr: usize,
    inflight: u32,
    /// `ring_hash`: virtual-node ring over the LB's target indices.
    ring: Vec<(u64, u32)>,
    /// `max_conn_per_backend`: requests waiting for a backend, FIFO, as `(attempt, front, pinned)`.
    queue: VecDeque<(u32, Target, bool)>,
    /// `box/{id}/lb`: p2c draws.
    pub(crate) stream: Xoshiro256PlusPlus,
}

pub(crate) struct Checkout {
    pub(crate) first_replica: usize,
    /// Round-robin over the replicas when this checkout is the front.
    rr: u32,
    app: Xoshiro256PlusPlus,
    retry: Xoshiro256PlusPlus,
    /// D11: `box/{id}/stock_check`, the pre-check's `stmt_time` samples (with a pre-check only).
    check: Option<Xoshiro256PlusPlus>,
    /// D22: `box/{id}/gc`, the GC pause draws (with `gc_pause: pauses` only).
    gc: Option<Xoshiro256PlusPlus>,
}

pub(crate) struct Replica {
    pub(crate) checkout: usize,
    pub(crate) threads: Servers,
    pub(crate) pool: Pool,
    pub(crate) inflight: u32,
    pub(crate) requests: u64,
}

pub struct FlashSale {
    /// No client send starts at or after this time (`duration_ms`); work in flight drains until
    /// the engine's end, like a real run whose generator skips sends intended after its end.
    /// `u64::MAX` without a drain.
    pub(crate) sends_end_ns: u64,
    /// A drain's fault cut: once no client has work left (`cut_due`), as when a real run's
    /// generator returns and its faults are reverted; no fault starts from then on.
    /// `u64::MAX` until then (always without a drain).
    pub(crate) fault_cut_ns: u64,
    /// Client attempts whose reply is awaited (`Attempt::awaiting`).
    awaiting: u32,
    /// Client attempts held in a waiting room (`Attempt::room_held`).
    room_held: u32,
    /// Pending `NextArrival`, `Send`, `ClientRetry`, `BotNext` and `TokenNotify` events.
    pub(crate) client_events: u32,
    pub(crate) topo: Topology,
    pub(crate) scenario: Scenario,
    /// For `buyer_schedule` in `init`.
    pub(crate) seed: Seed,
    pub(crate) buyers: Vec<Buyer>,
    pub(crate) bots: Vec<Bot>,
    pub(crate) edge: EdgeState,
    pub(crate) faults: Faults,
    pub(crate) attempts: Vec<Attempt>,
    pub(crate) orders: Vec<Order>,
    /// `(first_send_ns, buyer)`, sorted: the arrival order and the ranks.
    arrivals: Vec<(u64, u32)>,
    pub(crate) lbs: Vec<Lb>,
    /// Requests parked across all LBs (`max_conn_per_backend`).
    lb_queued: u32,
    /// Smoothed replica latencies; empty unless an LB uses `ewma` or `peak_ewma`.
    ewma: crate::lb::Ewma,
    pub(crate) checkouts: Vec<Checkout>,
    /// Every checkout replica, checkouts in topology order.
    pub(crate) replicas: Vec<Replica>,
    /// The SQL store's `max_connections`, one gate per store.
    pub(crate) gates: Vec<Gate>,
    /// D10: one per `topo.poolers`.
    pub(crate) poolers: Vec<Pooler>,
    /// D11: per store, its read replicas (`None` without replication).
    pub(crate) read_replicas: Vec<Option<Replicas>>,
    /// D12/D13: per store, the command server of a `cache_kv` (`None` for the others).
    pub(crate) kvs: Vec<Option<Kv>>,
    /// D14: one per payment box: the `box/{id}/pay` stream, the provider, the rate limit.
    pub(crate) pay_boxes: Vec<PayBox>,
    /// D15: every payment, by id (`Order.payment`).
    pub(crate) payments: Vec<Payment>,
    /// Per `order_saga`: activity slots in use and the Pay attempts waiting for one.
    pub(crate) saga_slots: Vec<crate::payment::SagaSlots>,
    /// D16: one per `topo.queues`.
    pub(crate) queues: Vec<Queue>,
    /// D18: one per `topo.workers`.
    pub(crate) workers: Vec<Worker>,
    /// D19: one per `topo.relays`.
    pub(crate) relays: Vec<Relay>,
    /// D20: optional reservation expiry job.
    pub(crate) expiry: Option<Expiry>,
    /// D13/D20: one per `topo.reconcilers`.
    pub(crate) reconcilers: Vec<Reconciler>,
    /// D18: live worker jobs.
    pub(crate) jobs: Slab<Job>,
    /// D16: cached `fnv1a64` per SKU id for Kafka `key: sku` partitioning.
    pub(crate) sku_hashes: Vec<u64>,
    pub(crate) db: Db,
    /// Filled by `sql/`, drained at the end of every `handle`.
    pub(crate) effects: VecDeque<Effect>,
    pub(crate) counts: OutcomeCounts,
    /// The payment counters; the `orders_*` fields are filled by `payment_view`.
    pub(crate) pay: PaymentView,
    /// Event ids and the checks' evidence.
    pub(crate) truth: Truth,
    /// Every client-observed attempt latency; a client timeout records `timeout_ms`.
    latency: Histogram<u64>,
    /// Registered in `init`.
    pub(crate) h: Option<Handles>,
    /// K2–K15: Kubernetes cluster, pods, autoscalers, probes, mesh (`None` without k8s boxes).
    pub(crate) k8s: Option<Box<K8sState>>,
}

impl FlashSale {
    /// Stores the config and reserves the slabs; `init` creates the streams and buyers.
    pub fn new(topo: Topology, p: FlashSaleParams, seed: Seed) -> FlashSale {
        let scenario = p.scenario;
        let count = u64::from(scenario.buyers.count);
        let bot_accounts = scenario.bots.as_ref().map_or(0u64, |bt| {
            u64::from(bt.count) * u64::from(bt.accounts_per_bot)
        });
        let identities = count + bot_accounts;
        let bot_attempts = scenario
            .bots
            .as_ref()
            .map_or(0u64, |bt| bot_accounts * u64::from(bt.attempts_per_account));
        let attempts =
            reserve(count * (u64::from(scenario.buyers.retry.max_attempts) + 1) + bot_attempts);
        // a client never waits longer than its timeout, so recording never resizes
        let timeout_ns = u64::from(scenario.buyers.timeout_ms) * MS;
        let latency =
            Histogram::new_with_bounds(1, timeout_ns.max(2), 3).expect("bounds are valid");
        let conns = topo
            .checkouts
            .iter()
            .map(|c| u64::from(c.cfg.replicas) * u64::from(c.cfg.pool_size))
            .sum();
        let open_ns = scenario
            .sale
            .as_ref()
            .map_or(0, |s| u64::from(s.start_ms) * MS);
        let edge = EdgeState::new(&topo, identities as usize, open_ns);
        let faults = Faults::new(topo.box_ids.len(), topo.faults.len());
        let bot_vec = Vec::with_capacity(scenario.bots.as_ref().map_or(0, |b| b.count as usize));
        FlashSale {
            sends_end_ns: u64::MAX,
            fault_cut_ns: u64::MAX,
            awaiting: 0,
            room_held: 0,
            client_events: 0,
            db: Db::new(
                &scenario.skus,
                topo.stores[topo.stock_store].cfg.strategy(),
                reserve(conns),
                reserve(identities),
            ),
            buyers: Vec::with_capacity(identities as usize),
            bots: bot_vec,
            edge,
            faults,
            attempts: Vec::with_capacity(attempts),
            orders: Vec::with_capacity(attempts),
            arrivals: Vec::with_capacity(count as usize),
            lbs: Vec::with_capacity(topo.lbs.len()),
            lb_queued: 0,
            ewma: crate::lb::Ewma::default(),
            checkouts: Vec::with_capacity(topo.checkouts.len()),
            replicas: Vec::new(),
            gates: Vec::with_capacity(topo.stores.len()),
            poolers: Vec::with_capacity(topo.poolers.len()),
            read_replicas: Vec::with_capacity(topo.stores.len()),
            kvs: Vec::with_capacity(topo.stores.len()),
            pay_boxes: Vec::with_capacity(topo.payments.len()),
            payments: Vec::with_capacity(if topo.payments.is_empty() {
                0
            } else {
                reserve(identities)
            }),
            saga_slots: topo.sagas.iter().map(|_| Default::default()).collect(),
            queues: Vec::with_capacity(topo.queues.len()),
            workers: Vec::with_capacity(topo.workers.len()),
            relays: Vec::with_capacity(topo.relays.len()),
            expiry: topo.expiry.as_ref().map(|e| Expiry::new(e.cfg.batch)),
            reconcilers: Vec::with_capacity(topo.reconcilers.len()),
            jobs: Slab::with_capacity(if topo.workers.is_empty() {
                0
            } else {
                reserve(identities)
            }),
            sku_hashes: scenario
                .skus
                .iter()
                .map(|s| fnv1a64(s.id.as_str().as_bytes()))
                .collect(),
            effects: VecDeque::with_capacity(16),
            counts: OutcomeCounts::default(),
            pay: PaymentView::default(),
            truth: Truth::new(identities),
            latency,
            h: None,
            k8s: None,
            topo,
            scenario,
            seed,
        }
    }

    pub fn stock_view(&self, sku: usize) -> StockView {
        self.db.stock_view(sku)
    }

    pub(crate) fn hd(&self) -> &Handles {
        self.h.as_ref().expect("init registers the metric handles")
    }

    /// `queue_depth` of checkout `c`: requests waiting for a thread, over its replicas.
    pub(crate) fn checkout_queue_gauge(&mut self, ctx: &mut Ctx<Event>, c: usize) {
        let first = self.checkouts[c].first_replica;
        let n = self.topo.checkouts[c].cfg.replicas as usize;
        let depth: usize = self.replicas[first..first + n]
            .iter()
            .map(|r| r.threads.queued())
            .sum();
        ctx.metrics
            .set_gauge(self.hd().checkouts[c].queue_depth, depth as f64);
    }

    pub fn outcome_counts(&self) -> OutcomeCounts {
        let unresolved = self.attempts.iter().filter(|a| !a.client_done).count();
        OutcomeCounts {
            unresolved_attempts: unresolved as u64,
            ..self.counts
        }
    }

    pub fn payment_view(&self) -> PaymentView {
        let orders = |s: OrderStatus| self.orders.iter().filter(|o| o.status == s).count() as u64;
        PaymentView {
            orders_pending: orders(OrderStatus::Pending),
            orders_confirmed: orders(OrderStatus::Confirmed),
            orders_cancelled: orders(OrderStatus::Cancelled),
            ..self.pay
        }
    }

    pub fn arrival_order(&self) -> &[(u64, u32)] {
        &self.arrivals
    }

    pub fn room_admissions(&self) -> Vec<(u64, u32)> {
        self.edge.room_admissions()
    }

    pub fn db_locks_held(&self) -> u32 {
        self.db
            .stock
            .locks
            .iter()
            .map(|l| l.holders_count() as u32)
            .sum()
    }

    /// `(rank, double_click, dc_delay_ns)` per buyer, in buyer-id order.
    pub fn buyer_plans(&self) -> Vec<(u32, bool, u64)> {
        self.buyers
            .iter()
            .map(|b| (b.rank, b.double_click, b.dc_delay_ns))
            .collect()
    }

    pub fn confirmed_orders_of(&self, buyer: u32) -> u32 {
        self.orders_of(buyer)
            .filter(|o| o.status == OrderStatus::Confirmed)
            .count() as u32
    }

    /// Creation time of the earliest committed order (`Confirmed` or `Pending`), if any.
    pub fn first_order_ns(&self) -> Option<u64> {
        self.orders
            .iter()
            .filter(|o| matches!(o.status, OrderStatus::Confirmed | OrderStatus::Pending))
            .map(|o| o.created_ev.t_ns)
            .min()
    }

    /// Walks the buyer's intrusive order list, newest first.
    pub(crate) fn orders_of(&self, buyer: u32) -> impl Iterator<Item = &Order> {
        let at = move |id: u32| (id != NONE).then(|| &self.orders[id as usize]);
        std::iter::successors(at(self.buyers[buyer as usize].first_order), move |o| {
            at(o.next_for_buyer)
        })
    }

    /// Requests forwarded to each replica, indexed by global replica in topology order.
    pub fn replica_requests(&self) -> Vec<u64> {
        self.replicas.iter().map(|r| r.requests).collect()
    }

    /// (checkout index, store index) of the replica serving attempt `a`; the store is the one
    /// its transactions run on (`sql_store`).
    pub(crate) fn locate(&self, a: u32) -> (usize, usize) {
        let c = self.replicas[self.attempts[a as usize].replica as usize].checkout;
        (c, self.sql_store(c))
    }

    /// The store checkout `c`'s pool connects to: the stock store, or with kv stock the order
    /// store (D2).
    fn sql_store(&self, c: usize) -> usize {
        let co = &self.topo.checkouts[c];
        co.db.unwrap_or(co.store)
    }

    /// The buyer's first send: `Arrive`, the primary attempt and, for a double-clicker, a
    /// one-shot second attempt with the same key after `dc_delay_ns`.
    fn next_arrival(&mut self, ctx: &mut Ctx<Event>, cursor: u32) {
        let buyer = self.arrivals[cursor as usize].1;
        let a = self.new_attempt(buyer);
        let (now, buyers_box) = (ctx.now().as_ns(), self.topo.buyers as u16);
        self.truth.emit(now, buyers_box, buyer, a, EvKind::Arrive);
        let b = &mut self.buyers[buyer as usize];
        b.tries = 1;
        b.primary = a;
        let (double_click, delay) = (b.double_click, b.dc_delay_ns);
        self.send(ctx, a);
        if double_click {
            let dc = self.new_attempt(buyer);
            self.count_client(now + delay);
            ctx.schedule_in(delay, Event::Send { attempt: dc });
        }
        if let Some(&(t, _)) = self.arrivals.get(cursor as usize + 1) {
            self.count_client(t);
            ctx.schedule_at(SimTime(t), Event::NextArrival { cursor: cursor + 1 });
        }
    }

    /// D7: the next try of the primary chain, with the same key.
    fn client_retry(&mut self, ctx: &mut Ctx<Event>, buyer: u32) {
        let tries = self.buyers[buyer as usize].tries + 1;
        let a = self.new_attempt(buyer);
        let b = &mut self.buyers[buyer as usize];
        b.tries = tries;
        b.primary = a;
        self.send(ctx, a);
    }

    /// The client gave up on `a`; its server-side work carries on (D3).
    fn client_timeout(&mut self, ctx: &mut Ctx<Event>, a: u32, tgen: u32) {
        let at = &mut self.attempts[a as usize];
        if at.client_done || at.tgen != tgen {
            return;
        }
        at.client_done = true;
        let buyer = at.buyer;
        let is_bot = self.buyers[buyer as usize].bot != NONE;
        self.reply_resolved(a);
        self.timeout_http_root(a);
        self.counts.client_timeout += 1;
        let now = ctx.now().as_ns();
        let source_box = if is_bot {
            self.topo.bots.expect("bot needs bots box") as u16
        } else {
            self.topo.buyers as u16
        };
        if !is_bot {
            let timeout_ns = u64::from(self.scenario.buyers.timeout_ms) * MS;
            self.latency.saturating_record(timeout_ns); // censored
            let h = self.hd();
            let (timeout, latency) = (h.buyers[metrics::TIMEOUT], h.buyer_latency);
            ctx.metrics.inc(timeout, 1);
            ctx.metrics.observe_ns(latency, timeout_ns);
        } else if let Some(bots_h) = self.hd().bots {
            ctx.metrics.inc(bots_h[metrics::TIMEOUT], 1);
        }
        let kind = EvKind::Rejected(RejectReason::ClientTimeout);
        self.truth.emit(now, source_box, buyer, a, kind);
        self.next_try(ctx, a, None);
    }

    /// D4/D7: after a client-side result of the primary attempt (`None` = client timeout),
    /// retry when retryable and tries remain. Patience never cuts a retry: the loadgen checks it
    /// only before a waiting-room poll. A bot account is a loadgen buyer too.
    fn next_try(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Option<Outcome>) {
        // the loadgen's retry set: None is `timeout`; Error (5xx), Throttled (429) and NotStarted
        // (the gate's 503) all classify as `error` there (loadgen/classify.go)
        let retryable = matches!(
            o,
            None | Some(Outcome::Error | Outcome::NotStarted | Outcome::Throttled { .. })
        );
        let buyer = self.attempts[a as usize].buyer;
        let retry_counter = self.hd().buyer_retries;
        let b = &mut self.buyers[buyer as usize];
        if b.primary != a {
            return;
        }
        let is_bot = b.bot != NONE;
        if retryable && (b.tries as usize) <= b.retry_backoff_ns.len() {
            let planned = b.retry_backoff_ns[(b.tries - 1) as usize];
            let d = match o.as_ref() {
                Some(out) => retry_delay_ns(out, planned),
                None => planned,
            };
            // a drain: the real buyer would retry after the end, so it records nothing more
            if ctx.now().as_ns().saturating_add(d) >= self.sends_end_ns {
                return;
            }
            if !is_bot {
                self.counts.buyer_retries += 1;
                ctx.metrics.inc(retry_counter, 1);
            }
            self.count_client(ctx.now().as_ns() + d);
            ctx.schedule_in(d, Event::ClientRetry { buyer });
        } else if !matches!(o, Some(Outcome::Entered)) {
            self.end_room_session(ctx, buyer);
        }
    }

    fn refresh_fired(&mut self, ctx: &mut Ctx<Event>, a: u32, tgen: u32) {
        let Some(ref r) = self.scenario.buyers.refresh else {
            return;
        };
        let (after_ms, max_r) = (r.after_ms, r.max);
        let (done, cur_tgen, buyer) = {
            let at = &self.attempts[a as usize];
            (at.client_done, at.tgen, at.buyer)
        };
        if done || cur_tgen != tgen || self.buyers[buyer as usize].primary != a {
            return;
        }
        if self.buyers[buyer as usize].refreshes >= max_r {
            return;
        }
        self.buyers[buyer as usize].refreshes += 1;
        self.counts.refreshes += 1;
        ctx.metrics.inc(self.hd().buyer_refreshes, 1);
        let r_att = self.new_attempt(buyer);
        self.send(ctx, r_att);
        if self.buyers[buyer as usize].refreshes < max_r {
            ctx.schedule_in(
                u64::from(after_ms) * MS,
                Event::Refresh { attempt: a, tgen },
            );
        }
    }

    fn abandon_fired(&mut self, ctx: &mut Ctx<Event>, a: u32, tgen: u32) {
        let (done, cur_tgen, buyer) = {
            let at = &self.attempts[a as usize];
            (at.client_done, at.tgen, at.buyer)
        };
        if done || cur_tgen != tgen {
            return;
        }
        self.attempts[a as usize].client_done = true;
        self.reply_resolved(a);
        self.counts.abandoned += 1;
        ctx.metrics.inc(self.hd().buyer_abandoned, 1);
        let (now, buyers_box) = (ctx.now().as_ns(), self.topo.buyers as u16);
        self.truth.emit(
            now,
            buyers_box,
            buyer,
            a,
            EvKind::Rejected(RejectReason::Abandoned),
        );
        self.truth.respond(
            now,
            buyers_box,
            buyer,
            a,
            failcraft_engine_core::TokenStatus::Failed,
        );
        self.room_on_abandon(ctx, buyer);
        if self.buyers[buyer as usize].primary == a {
            self.end_room_session(ctx, buyer);
        }
    }

    pub(crate) fn new_attempt(&mut self, buyer: u32) -> u32 {
        let a = self.attempts.len() as u32;
        self.attempts.push(Attempt {
            buyer,
            sent_ns: 0,
            tgen: 0,
            last_backoff_ns: 0,
            chain: u8::from(buyer != NONE && self.buyers[buyer as usize].bot != NONE),
            edge_hop: 0,
            // A delayed send has no pod until routing assigns one.
            replica: NONE,
            lb_path: [NO_HOP; 4],
            txn: NONE,
            conn: NONE,
            order: NONE,
            r#gen: 0,
            db_tries: 0,
            opt_tries: 0,
            queued_ns: 0,
            client_done: false,
            next_waiter: NONE,
            phase: TxnKind::Purchase,
            pay_failed: false,
            kv_claimed: false,
            system: false,
            claim_row: 0,
            pay_started_ns: 0,
            server_done: false,
            hop: None,
            hop_try: 0,
            mesh_request: None,
            mesh_retry: None,
            mesh_overflow: false,
            health_probe: None,
            key_write: None,
            app_base_ns: 0,
            app_scaled_ns: 0,
            killed: false,
            awaiting: false,
            room_held: false,
        });
        a
    }

    /// A drain with scenario faults, chaos or an Argo rollout: they end at its fault cut.
    fn cuts_faults(&self) -> bool {
        self.sends_end_ns != u64::MAX
            && !(self.topo.faults.is_empty()
                && self.topo.k8s.chaos.is_empty()
                && !self.topo.k8s.deployments.iter().any(|d| {
                    matches!(
                        d.cfg.rollout,
                        failcraft_schema::Rollout::Canary { .. }
                            | failcraft_schema::Rollout::BlueGreen { .. }
                    )
                }))
    }

    /// A drain's fault cut is due once no client has work left, as the real run's generator
    /// returns once every buyer is done: none awaits a reply and, before the end, none polls a
    /// waiting room or waits for a lottery draw, and no arrival, retry, bot step or token
    /// notification is pending (after the end the generator skips them all).
    fn cut_due(&self, now: u64) -> bool {
        self.fault_cut_ns == u64::MAX
            && self.awaiting == 0
            && self.cuts_faults()
            && (now >= self.sends_end_ns
                || (self.client_events == 0
                    && self.room_held == 0
                    && !self.edge.lottery_waits(self.sends_end_ns)))
    }

    /// Counts a client event for `cut_due`; one due at or after the end is dropped by `handle`,
    /// as the real generator never sends it, so it does not hold the cut back.
    pub(crate) fn count_client(&mut self, due_ns: u64) {
        if due_ns < self.sends_end_ns {
            self.client_events += 1;
        }
    }

    /// The client of `a` waits for its reply.
    fn await_reply(&mut self, a: u32) {
        self.reply_resolved(a); // a room-held attempt is sent on
        let at = &mut self.attempts[a as usize];
        at.awaiting = true;
        self.awaiting += 1;
    }

    /// The client of `a` has its reply or gave up.
    fn reply_resolved(&mut self, a: u32) {
        let at = &mut self.attempts[a as usize];
        if at.awaiting {
            at.awaiting = false;
            self.awaiting -= 1;
        }
        if at.room_held {
            at.room_held = false;
            self.room_held -= 1;
        }
    }

    /// The client of `a` was told to wait in a room: it polls until admitted or it gives up.
    fn hold_in_room(&mut self, a: u32) {
        self.reply_resolved(a);
        self.attempts[a as usize].room_held = true;
        self.room_held += 1;
    }

    /// D15: a webhook or status-check result for `order` runs on the replica that served
    /// attempt `like`, as a system attempt. It queues for a thread (and a confirm or restore
    /// takes a pool connection) like a buyer attempt, but no client waits, no LB counted it and
    /// it skips the idempotency hook.
    pub(crate) fn system_attempt(
        &mut self,
        ctx: &mut Ctx<Event>,
        like: u32,
        order: u32,
        declined: bool,
    ) {
        let g = self.attempts[like as usize].replica;
        let a = self.new_attempt(NONE);
        let at = &mut self.attempts[a as usize];
        at.system = true;
        at.client_done = true;
        at.replica = g;
        at.order = order;
        at.pay_failed = declined;
        let r = &mut self.replicas[g as usize];
        let (granted, c) = (r.threads.acquire(a), r.checkout);
        self.checkout_queue_gauge(ctx, c);
        if granted {
            self.system_granted(ctx, a);
        }
    }

    /// The handler runs (D15): a pending order nobody settles yet is confirmed (captured) or
    /// restored (declined), as `WHERE status = 'pending'` guards it; a capture on a cancelled or
    /// cancelling order is refunded; anything else changes nothing.
    fn system_granted(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let at = &self.attempts[a as usize];
        let (order, declined) = (at.order, at.pay_failed);
        let o = &self.orders[order as usize];
        if o.status == OrderStatus::Pending && o.settling.is_none() {
            let phase = if declined {
                TxnKind::Restore
            } else {
                TxnKind::Confirm
            };
            self.compensate(ctx, a, phase);
            return;
        }
        if !declined && (o.status == OrderStatus::Cancelled || o.settling == Some(TxnKind::Restore))
        {
            self.refund(ctx, order);
        }
        // deferred like a replay, so a run of queued no-op handlers does not recurse
        self.effects.push_back(Effect::Replay {
            attempt: a,
            outcome: Outcome::Ok,
        });
    }

    /// D5 step 1: route through the edge chain then core front. The client waits
    /// `timeout_ms` for the answer.
    fn send(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let (tgen, buyer) = {
            let at = &mut self.attempts[a as usize];
            at.sent_ns = ctx.now().as_ns();
            at.edge_hop = 0;
            (at.tgen, at.buyer)
        };
        let is_bot = self.buyers[buyer as usize].bot != NONE;
        self.attempts[a as usize].chain = u8::from(is_bot);
        let timeout = u64::from(self.scenario.buyers.timeout_ms) * MS;
        ctx.schedule_in(timeout, Event::ClientTimeout { attempt: a, tgen });
        self.await_reply(a);
        if !is_bot
            && let Some(ref r) = self.scenario.buyers.refresh
            && self.buyers[buyer as usize].primary == a
            && self.buyers[buyer as usize].refreshes < r.max
        {
            ctx.schedule_in(
                u64::from(r.after_ms) * MS,
                Event::Refresh { attempt: a, tgen },
            );
        }
        self.edge_next(ctx, a);
    }

    fn edge_next(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let (chain, hop_ix) = {
            let at = &self.attempts[a as usize];
            (usize::from(at.chain), usize::from(at.edge_hop))
        };
        if let Some(&edge_ix) = self.topo.chains[chain].hops.get(hop_ix) {
            match self.step_edge(ctx, edge_ix, a) {
                EdgeStep::Pass { after_ns } => {
                    self.attempts[a as usize].edge_hop += 1;
                    if after_ns == 0 {
                        self.edge_next(ctx, a);
                    } else {
                        ctx.schedule_in(after_ns, Event::EdgeNext { attempt: a });
                    }
                }
                EdgeStep::Held => {
                    // a waiting room answers "queued"; a CDN miss still owes the page, and in a
                    // drain its client keeps the deadline of its send (`release_inner`)
                    let cdn = matches!(self.topo.edges[edge_ix].cfg, EdgeCfg::Cdn(_));
                    if !cdn || self.sends_end_ns == u64::MAX {
                        let at = &mut self.attempts[a as usize];
                        at.tgen = at.tgen.wrapping_add(1);
                    }
                    if !cdn {
                        self.hold_in_room(a);
                    }
                }
                EdgeStep::Reject(o, after_ns) => self.edge_reject(ctx, edge_ix, a, o, after_ns),
            }
        } else {
            let target = self.topo.chains[chain].core;
            self.send_to(ctx, a, target, false);
        }
    }

    /// Admits a client-held waiting-room attempt; the real buyer then sends again (a poll), which
    /// the generator skips after the end, so a drain leaves the attempt held without an outcome.
    pub(crate) fn release(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        if ctx.now().as_ns() >= self.sends_end_ns {
            return;
        }
        self.release_inner(ctx, a, true, 0);
    }

    pub(crate) fn release_after(&mut self, ctx: &mut Ctx<Event>, a: u32, after_ns: u64) {
        self.release_inner(ctx, a, false, after_ns);
    }

    fn release_inner(&mut self, ctx: &mut Ctx<Event>, a: u32, reset_sent: bool, after_ns: u64) {
        let now = ctx.now().as_ns();
        // A drain: the CDN-held attempt's timeout armed at its send still runs, as the real
        // client's does (without a drain the deadline restarts here, kept for the hashes).
        let new_deadline = reset_sent || self.sends_end_ns == u64::MAX;
        let tgen = {
            let at = &mut self.attempts[a as usize];
            if at.client_done {
                return;
            }
            at.edge_hop += 1;
            if reset_sent {
                at.sent_ns = now;
            }
            if new_deadline {
                at.tgen = at.tgen.wrapping_add(1);
            }
            at.tgen
        };
        if new_deadline {
            let timeout = u64::from(self.scenario.buyers.timeout_ms) * MS;
            ctx.schedule_in(timeout, Event::ClientTimeout { attempt: a, tgen });
        }
        self.await_reply(a);
        if after_ns == 0 {
            self.edge_next(ctx, a);
        } else {
            ctx.schedule_in(after_ns, Event::EdgeNext { attempt: a });
        }
    }

    pub(crate) fn edge_reject(
        &mut self,
        ctx: &mut Ctx<Event>,
        edge_ix: usize,
        a: u32,
        o: Outcome,
        after_ns: u64,
    ) {
        let now = ctx.now().as_ns();
        let buyer = self.attempts[a as usize].buyer;
        let box_ix = self.topo.edges[edge_ix].box_ix as u16;
        let reason = match o {
            Outcome::SoldOut => RejectReason::SoldOut,
            Outcome::LimitExceeded => RejectReason::LimitExceeded,
            Outcome::Throttled { .. } => RejectReason::Throttled,
            Outcome::Blocked => RejectReason::Blocked,
            Outcome::NotSelected => RejectReason::NotSelected,
            Outcome::NotStarted => RejectReason::NotStarted,
            _ => RejectReason::Error,
        };
        self.truth
            .emit(now, box_ix, buyer, a, EvKind::Rejected(reason));
        self.reply_after(ctx, a, o, after_ns);
    }

    /// Answers `a` with `o` once `after_ns` of the rejecting hop's own work has passed.
    pub(crate) fn reply_after(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome, after_ns: u64) {
        if after_ns == 0 {
            self.http_result(ctx, a, o);
        } else {
            let ev = Event::Reply {
                attempt: a,
                outcome: o,
            };
            ctx.schedule_in(after_ns, ev);
        }
    }

    /// The bot's next account sends on the real plan's schedule (real.rs `append_bot_plans`):
    /// one gap after the previous account's first send, whatever that account was answered.
    fn handle_bot_next(&mut self, ctx: &mut Ctx<Event>, bot_ix: u32) {
        let Some(bt) = self.scenario.bots.as_ref() else {
            return;
        };
        let b = &mut self.bots[bot_ix as usize];
        if b.next_account >= b.account_count {
            return;
        }
        let acc = b.first_account + b.next_account;
        b.next_account += 1;
        // the real plan's draw order: this account's retry backoffs, then the gap to the next
        let backoff: Vec<u64> = (1..bt.attempts_per_account)
            .map(|_| bt.gap.sample_ns(&mut b.stream))
            .collect();
        let gap = (b.next_account < b.account_count).then(|| bt.gap.sample_ns(&mut b.stream));
        if let Some(gap) = gap {
            self.count_client(ctx.now().as_ns() + gap);
            ctx.schedule_in(gap, Event::BotNext { bot: bot_ix });
        }
        let a = self.new_attempt(acc);
        let buyer = &mut self.buyers[acc as usize];
        buyer.retry_backoff_ns = backoff;
        buyer.tries = 1;
        buyer.primary = a;
        self.send(ctx, a);
    }

    fn handle_token_notify(&mut self, ctx: &mut Ctx<Event>, identity: u32) {
        let a = self.new_attempt(identity);
        let b = &mut self.buyers[identity as usize];
        // shortcut: a bot's notice is one shot beside its account's own sends and retries, where
        // a real lottery poll that errors is retried; make it the primary if notice errors matter
        if b.bot == NONE {
            b.tries = 1;
            b.primary = a;
        }
        self.send(ctx, a);
    }

    pub(crate) fn send_to(
        &mut self,
        ctx: &mut Ctx<Event>,
        a: u32,
        target: Target,
        pinned_static: bool,
    ) {
        let g = match self.route(ctx, a, target, pinned_static) {
            Ok(g) => g,
            Err(Route::Parked) => return,
            Err(Route::NoEndpoint) => {
                self.attempts[a as usize].server_done = true;
                let delay = self.proxy_reject_ns(a);
                self.finish_mesh_request(ctx, a, None, false);
                self.reply_after(ctx, a, Outcome::Error, delay);
                return;
            }
        };
        let c = self.replicas[g].checkout;
        if !self.checkout_accepting(c, g) {
            self.fail_checkout_reset(ctx, a, g, c);
            return;
        }
        if self.bad_release_hit(ctx, c) {
            self.fail_bad_release(ctx, a, g, c);
            return;
        }
        match self.link_verdict(LinkHop::Checkout, ctx.now().as_ns()) {
            LinkVerdict::Pass => self.deliver_to_replica(ctx, a, g, c),
            LinkVerdict::Delay(ns) => {
                ctx.schedule_in(ns, Event::K8s(K8sEvent::CheckoutArrived { attempt: a }))
            }
            LinkVerdict::Lost => {
                self.drop_checkout_request(a, g);
                self.drain_lb_queues(ctx);
                self.finish_mesh_request(ctx, a, None, false);
            }
            LinkVerdict::Reset => self.fail_checkout_reset(ctx, a, g, c),
        }
    }

    fn checkout_accepting(&self, c: usize, g: usize) -> bool {
        self.k8s_pod_slot(c, g)
            .is_none_or(|slot| self.k8s.as_ref().unwrap().pods[slot].accepting)
    }

    pub(crate) fn checkout_arrived(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let at = &self.attempts[a as usize];
        if at.killed || at.server_done {
            return;
        }
        let g = at.replica as usize;
        let c = self.replicas[g].checkout;
        if self.checkout_accepting(c, g) {
            self.deliver_to_replica(ctx, a, g, c);
        } else {
            self.fail_checkout_reset(ctx, a, g, c);
        }
    }

    pub(crate) fn drop_checkout_request(&mut self, a: u32, g: usize) {
        let at = &mut self.attempts[a as usize];
        at.server_done = true;
        self.replicas[g].inflight -= 1;
        for l in at.lb_path.into_iter().take_while(|&l| l != NO_HOP) {
            self.lbs[usize::from(l)].inflight -= 1;
        }
    }

    /// Argo Rollouts: whether the new version serves this request, and answers with a 5xx.
    /// Draws nothing outside a canary or blue-green window.
    fn bad_release_hit(&mut self, ctx: &mut Ctx<Event>, c: usize) -> bool {
        let Some(d) = self.topo.k8s.managing(c) else {
            return false;
        };
        if ctx.now().as_ns() >= self.fault_cut_ns {
            return false; // a drain's fault cut rolled back to the stable version
        }
        let now_ms = ctx.now().as_ns() / MS;
        let Some((weight, error_rate)) =
            crate::k8s::rollout::canary_state(&self.topo.k8s.deployments[d].cfg.rollout, now_ms)
        else {
            return false;
        };
        if weight == 0.0 {
            return false;
        }
        let ds = &mut self.k8s.as_mut().unwrap().deps[d];
        if unit_f64(&mut ds.canary_stream) >= weight {
            return false;
        }
        if let Some(id) = self.hd().k8s.as_ref().and_then(|k| k.deps[d].canary) {
            ctx.metrics.inc(id, 1);
        }
        let ds = &mut self.k8s.as_mut().unwrap().deps[d];
        unit_f64(&mut ds.canary_stream) < error_rate
    }

    fn fail_bad_release(&mut self, ctx: &mut Ctx<Event>, a: u32, g: usize, c: usize) {
        self.drop_checkout_request(a, g);
        self.drain_lb_queues(ctx);
        ctx.metrics
            .inc(self.hd().checkouts[c].errors[metrics::BAD_RELEASE], 1);
        let delay = self.proxy_reject_ns(a);
        self.finish_mesh_request(ctx, a, Some(Outcome::Error), false);
        self.reply_after(ctx, a, Outcome::Error, delay);
    }

    fn fail_checkout_reset(&mut self, ctx: &mut Ctx<Event>, a: u32, g: usize, c: usize) {
        self.drop_checkout_request(a, g);
        self.drain_lb_queues(ctx);
        ctx.metrics
            .inc(self.hd().checkouts[c].errors[metrics::RESET], 1);
        self.truth.emit(
            ctx.now().as_ns(),
            self.topo.checkouts[c].box_ix as u16,
            self.attempts[a as usize].buyer,
            a,
            EvKind::Abort(AbortReason::ConnectionReset),
        );
        let delay = self.proxy_reject_ns(a);
        self.finish_mesh_request(ctx, a, Some(Outcome::Error), false);
        self.reply_after(ctx, a, Outcome::Error, delay);
    }

    fn deliver_to_replica(&mut self, ctx: &mut Ctx<Event>, a: u32, g: usize, c: usize) {
        if !self.sidecar_admit(ctx, a, c, g) {
            self.enter_checkout_threads(ctx, a, g, c);
        }
    }

    pub(crate) fn enter_checkout_threads(
        &mut self,
        ctx: &mut Ctx<Event>,
        a: u32,
        g: usize,
        c: usize,
    ) {
        let granted = self.replicas[g].threads.acquire(a);
        self.checkout_queue_gauge(ctx, c);
        if granted {
            self.thread_granted(ctx, a);
        }
    }

    /// Walks the LB chain from the front to a replica, counting in-flight requests on the way.
    fn route(
        &mut self,
        ctx: &mut Ctx<Event>,
        a: u32,
        mut target: Target,
        mut pinned_static: bool,
    ) -> Result<usize, Route> {
        let (front, front_pinned) = (target, pinned_static);
        let mut path = [NO_HOP; 4];
        let mut hops = 0;
        let g = loop {
            match target {
                Target::Lb(l) => {
                    let Some(j) = self.pick(l, self.attempts[a as usize].buyer) else {
                        // every backend is at its cap: undo the hops above and wait at this LB
                        for &h in path.iter().take(hops) {
                            self.lbs[usize::from(h)].inflight -= 1;
                        }
                        self.lbs[l].queue.push_back((a, front, front_pinned));
                        self.lb_queued += 1;
                        self.lb_queue_gauge(ctx, l);
                        return Err(Route::Parked);
                    };
                    pinned_static = false;
                    path[hops] = l as u16; // validation caps chains at 4 LBs
                    hops += 1;
                    self.lbs[l].inflight += 1;
                    ctx.metrics.inc(self.hd().lb_forwarded[l], 1);
                    target = self.topo.lbs[l].targets[j];
                }
                Target::Replica { checkout, replica } => {
                    let co = &mut self.checkouts[checkout];
                    let replica = if !pinned_static && hops == 0 {
                        // a checkout front round-robins its own replicas
                        let r = co.rr;
                        co.rr = (r + 1) % self.topo.checkouts[checkout].cfg.replicas;
                        r
                    } else {
                        replica
                    };
                    break co.first_replica + replica as usize;
                }
                Target::Pods { checkout } => {
                    self.mesh_open(ctx, a, checkout);
                    let (alg, lb_ix) = if pinned_static || hops == 0 {
                        (LbAlgorithm::RoundRobin, None)
                    } else {
                        let l = usize::from(path[hops - 1]);
                        (self.topo.lbs[l].algorithm, Some(l))
                    };
                    if let Some(g) = self.pick_endpoint(checkout, alg, lb_ix, ctx.now().as_ns()) {
                        break g;
                    }
                    for l in path.into_iter().take_while(|&l| l != NO_HOP) {
                        self.lbs[usize::from(l)].inflight -= 1;
                    }
                    ctx.metrics.inc(
                        self.hd().checkouts[checkout].errors[metrics::NO_ENDPOINTS],
                        1,
                    );
                    self.note_checkout(a, checkout, false);
                    return Err(Route::NoEndpoint);
                }
                Target::Gateway(g) => {
                    self.open_hop(ctx, a, HopKind::Gateway(g));
                    target = self.gateway_target(g);
                    pinned_static = true;
                }
            }
        };
        let r = &mut self.replicas[g];
        r.inflight += 1;
        r.requests += 1;
        let at = &mut self.attempts[a as usize];
        at.replica = g as u32;
        at.lb_path = path;
        self.note_checkout(a, self.replicas[g].checkout, true);
        Ok(g)
    }

    /// Target index chosen by LB `l` for `buyer`; `None` when `max_conn_per_backend` leaves
    /// no backend free. Without a cap every target is free, so the draws are unchanged.
    fn pick(&mut self, l: usize, buyer: u32) -> Option<usize> {
        let lb = &self.topo.lbs[l];
        let n = lb.targets.len();
        let cap = lb.max_conn;
        let free = |s: &Self, j: usize| cap.is_none_or(|c| s.inflight(lb.targets[j]) < c);
        let least = |s: &Self| {
            // min_by_key keeps the first minimum: ties go to the lowest index
            (0..n)
                .filter(|&j| free(s, j))
                .min_by_key(|&j| s.inflight(lb.targets[j]))
        };
        match lb.algorithm {
            LbAlgorithm::RoundRobin => {
                let start = self.lbs[l].rr;
                let j = (0..n).map(|k| (start + k) % n).find(|&j| free(self, j))?;
                self.lbs[l].rr = (j + 1) % n;
                Some(j)
            }
            LbAlgorithm::LeastConn => least(self),
            LbAlgorithm::P2c | LbAlgorithm::Ewma | LbAlgorithm::PeakEwma if n == 1 => {
                free(self, 0).then_some(0)
            }
            LbAlgorithm::P2c | LbAlgorithm::Ewma | LbAlgorithm::PeakEwma => {
                let rng = &mut self.lbs[l].stream;
                let x = (rng.next_u64() % n as u64) as usize;
                let y = (rng.next_u64() % n as u64) as usize;
                let (lo, hi) = (x.min(y), x.max(y));
                let load = |s: &Self, j: usize| {
                    let t = lb.targets[j];
                    if lb.algorithm == LbAlgorithm::P2c {
                        f64::from(s.inflight(t))
                    } else {
                        let e = match t {
                            Target::Replica { checkout, replica } => s
                                .ewma
                                .score(s.checkouts[checkout].first_replica + replica as usize),
                            _ => 0.0,
                        };
                        e * f64::from(s.inflight(t) + 1)
                    }
                };
                let pick = if load(self, hi) < load(self, lo) {
                    hi
                } else {
                    lo
                };
                if free(self, pick) {
                    Some(pick)
                } else {
                    least(self)
                }
            }
            LbAlgorithm::RingHash => crate::lb::ring_walk(&self.lbs[l].ring, buyer)
                .map(|j| j as usize)
                .find(|&j| free(self, j)),
        }
    }

    /// Release waiting requests, oldest first, while their LB has a free backend.
    pub(crate) fn drain_lb_queues(&mut self, ctx: &mut Ctx<Event>) {
        if self.lb_queued == 0 {
            return;
        }
        for l in 0..self.lbs.len() {
            while let Some(&(a, t, p)) = self.lbs[l].queue.front() {
                let lb = &self.topo.lbs[l];
                let cap = lb.max_conn.unwrap_or(u32::MAX);
                if !lb.targets.iter().any(|&t| self.inflight(t) < cap) {
                    break;
                }
                self.lbs[l].queue.pop_front();
                self.lb_queued -= 1;
                self.lb_queue_gauge(ctx, l);
                self.send_to(ctx, a, t, p);
            }
        }
    }

    fn lb_queue_gauge(&self, ctx: &mut Ctx<Event>, l: usize) {
        if let Some(g) = self.hd().lb_queue[l] {
            ctx.metrics.set_gauge(g, self.lbs[l].queue.len() as f64);
        }
    }

    fn inflight(&self, t: Target) -> u32 {
        match t {
            Target::Lb(l) => self.lbs[l].inflight,
            Target::Replica { checkout, replica } => {
                self.replicas[self.checkouts[checkout].first_replica + replica as usize].inflight
            }
            Target::Pods { checkout } => {
                if let Some(d) = self.topo.k8s.managing(checkout)
                    && let Some(k8s) = &self.k8s
                {
                    let first_rep = self.checkouts[checkout].first_replica;
                    k8s.deps[d]
                        .endpoints
                        .iter()
                        .map(|&s| self.replicas[first_rep + s as usize].inflight)
                        .sum()
                } else {
                    0
                }
            }
            Target::Gateway(g) => self.k8s.as_ref().unwrap().http.gateways[g].inflight,
        }
    }

    /// D5 step 2, the idempotency hook (D8), keyed on the buyer: a finished key answers at
    /// once, an in-flight one parks the attempt on its thread, a free one is taken.
    pub(crate) fn thread_granted(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        if let Some(kind) = self.attempts[a as usize].health_probe {
            self.probe_thread_granted(ctx, a, kind);
            return;
        }
        if self.attempts[a as usize].system {
            self.system_granted(ctx, a);
            return;
        }
        let co_ix = self.locate(a).0;
        if self.topo.checkouts[co_ix].cfg.reject_before_start
            && let Some(ref sale) = self.scenario.sale
            && ctx.now().as_ns() < u64::from(sale.start_ms) * MS
        {
            self.respond(ctx, a, Outcome::NotStarted);
            return;
        }
        let buyer = self.attempts[a as usize].buyer;
        if !self.edge.verify_at_checkout(buyer, ctx.now().as_ns()) {
            self.respond(ctx, a, Outcome::Blocked);
            return;
        }
        if self.topo.checkouts[co_ix].cfg.idempotency {
            self.key_write(ctx, a, KeyWrite::Claim);
            return;
        }
        self.claimed(ctx, a);
    }

    /// D8: one autocommit write on the key, the thread held, through the order pool like the
    /// real `side`: the claim's `INSERT … ON CONFLICT DO NOTHING` (every request, owner or
    /// not), or the owner's finish (`UPDATE`/`DELETE`). It runs as a txn of one statement and
    /// its commit, so it waits for a pool connection and a store core and fails on faults.
    fn key_write(&mut self, ctx: &mut Ctx<Event>, a: u32, w: KeyWrite) {
        self.attempts[a as usize].key_write = Some(w);
        self.connect(ctx, a);
    }

    /// D8: a key write ended. A failed claim answers 503 at once, with no retry; a failed
    /// finish is retried after the checkout backoff until it lands (the real `land`).
    fn key_written(&mut self, ctx: &mut Ctx<Event>, a: u32, w: KeyWrite, ok: bool) {
        match (w, ok) {
            (KeyWrite::Claim, true) => self.claimed(ctx, a),
            (KeyWrite::Claim, false) => self.respond(ctx, a, Outcome::Error),
            (KeyWrite::Finish(o), true) => self.respond_now(ctx, a, o),
            (KeyWrite::Finish(_), false) => {
                let c = self.locate(a).0;
                // shortcut: every retry waits the first backoff (land grows it per try); count
                // the finish's tries if a long store outage under idempotency matters.
                let d = self.retry_backoff_ns(c, a, 1).max(MS);
                let at = &mut self.attempts[a as usize];
                at.key_write = Some(w);
                let r#gen = at.r#gen;
                ctx.schedule_in(d, Event::Backoff { attempt: a, r#gen });
            }
        }
    }

    /// D8 once the claim is written: a finished key answers at once, an in-flight one parks
    /// the attempt on its thread, a free one is taken and the purchase starts.
    fn claimed(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        if self.topo.checkouts[self.locate(a).0].cfg.idempotency {
            let buyer = self.attempts[a as usize].buyer as usize;
            match self.buyers[buyer].idem {
                Idem::Done(outcome) => {
                    self.effects.push_back(Effect::Replay {
                        attempt: a,
                        outcome,
                    });
                    return;
                }
                Idem::InFlight {
                    owner,
                    waiters: NONE,
                } => {
                    self.buyers[buyer].idem = Idem::InFlight { owner, waiters: a };
                    return;
                }
                Idem::InFlight {
                    waiters: mut tail, ..
                } => {
                    // FIFO: append at the tail (a key has a handful of waiters at most)
                    while self.attempts[tail as usize].next_waiter != NONE {
                        tail = self.attempts[tail as usize].next_waiter;
                    }
                    self.attempts[tail as usize].next_waiter = a;
                    return;
                }
                Idem::Free => {
                    self.buyers[buyer].idem = Idem::InFlight {
                        owner: a,
                        waiters: NONE,
                    }
                }
            }
        }
        if self.kv_stock() {
            // shortcut: a kv stock store skips `stock_check` (D11 pre-checks SQL rows); add a kv
            // GET pre-check if a design ever needs one.
            // The real kv checkout spends app_time before the reservation, sold-out ones too
            // (checkout/kv.go `Reserve`); `AppDone` then sends `kv_reserve`.
            self.effects.push_back(Effect::App {
                caller: Caller::Attempt(a),
            });
        } else if self.topo.checkouts[self.locate(a).0].cfg.stock_check == StockCheck::None {
            self.connect(ctx, a);
        } else {
            self.stock_check(ctx, a);
        }
    }

    /// D11: before taking a pool connection, the attempt holds its thread for one `stmt_time`
    /// sample, then `stock_check_read` reads the stock.
    fn stock_check(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let (c, s) = self.locate(a);
        let stream = self.checkouts[c]
            .check
            .as_mut()
            .expect("init opens the pre-check stream");
        let d = times(&self.topo.stores[s].cfg).0.sample_ns(stream);
        let at = &mut self.attempts[a as usize];
        at.r#gen += 1;
        let r#gen = at.r#gen;
        // no txn yet: `handle` routes this `AppDone` to `stock_check_read`
        ctx.schedule_in(d, Event::AppDone { attempt: a, r#gen });
    }

    /// D11: the pre-check reads the latest committed stock (`primary`) or the next replica
    /// (`replica`). A value ≤ 0 answers `sold_out` with no transaction, a false one iff truth
    /// is > 0 (witness `[read on the store, rejected]`); otherwise the purchase goes on.
    fn stock_check_read(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        const SKU: usize = 0; // P2a: every buyer buys SKU 0
        let (c, s) = self.locate(a);
        let stock = &self.db.stock;
        let value = match self.topo.checkouts[c].cfg.stock_check {
            StockCheck::Replica => self.read_replicas[s]
                .as_mut()
                .expect("validation requires replication for a replica pre-check")
                .read(SKU),
            _ => stock.row_sum(SKU),
        };
        if value > 0 {
            self.connect(ctx, a);
            return;
        }
        let truth = stock.truth[SKU].true_remaining;
        let (now, buyer) = (ctx.now().as_ns(), self.attempts[a as usize].buyer);
        let (store_box, co) = (
            self.topo.stores[s].box_ix as u16,
            self.topo.checkouts[c].box_ix as u16,
        );
        let sku = SKU as u16;
        let read = self
            .truth
            .emit(now, store_box, buyer, a, EvKind::Read { sku, value });
        let kind = EvKind::Rejected(RejectReason::SoldOut);
        let rejected = self.truth.emit(now, co, buyer, a, kind);
        self.truth.sold_out(truth, read, rejected);
        self.respond(ctx, a, Outcome::SoldOut);
    }

    /// D13: the attempt reserves a unit on the kv stock store: the Lua script, or `DECR`.
    fn kv_reserve(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        const SKU: u16 = 0; // P2a: every buyer buys SKU 0
        let kv = self.topo.stock_store;
        let op = match self.topo.stores[kv].cfg.strategy() {
            StockStrategy::KvDecr { .. } => KvOp::Decr { sku: SKU },
            // the capability matrix admits lua_reservation and kv_decr only
            _ => KvOp::Reserve { sku: SKU },
        };
        self.kv_send(ctx, kv, a, op);
    }

    /// Whether stock reply value `v` won a unit. `on_zero: sold_out`: Memcached's 0 reply refuses
    /// the buyer of the last unit.
    pub(crate) fn kv_won(&self, v: i64) -> bool {
        match self.topo.stores[self.topo.stock_store].cfg.strategy() {
            StockStrategy::KvDecr { on_zero } => v > 0 || (v == 0 && *on_zero != OnZero::SoldOut),
            _ => v == 1,
        }
    }

    /// D13: the kv answered the reservation. A won unit is the attempt's claim (D3, made as the
    /// command ran) and the order write follows on the order store. Otherwise the attempt is
    /// sold out, a false sold-out iff truth is > 0 (witness `[reserved on the kv, rejected]`);
    /// a Valkey/Redis `DECR` below 0 first gives its unit back with `INCR`. Memcached's clamped
    /// `decr` never goes below 0, so every buyer wins (oversell).
    pub(crate) fn kv_stock_reply(&mut self, ctx: &mut Ctx<Event>, a: u32, reply: KvReply) {
        const SKU: usize = 0;
        let KvReply::Ok(v) = reply else {
            unreachable!("stock commands are never busy")
        };
        let (c, kv) = (self.locate(a).0, self.topo.stock_store);
        let strategy = self.topo.stores[kv].cfg.strategy();
        let decr = matches!(strategy, StockStrategy::KvDecr { .. });
        let sold_out_on_zero = matches!(
            strategy,
            StockStrategy::KvDecr {
                on_zero: OnZero::SoldOut
            }
        );
        let won = self.kv_won(v);
        let (now, buyer) = (ctx.now().as_ns(), self.attempts[a as usize].buyer);
        let (kv_box, value) = (self.topo.stores[kv].box_ix as u16, self.stock_value(SKU));
        let sku = SKU as u16;
        let reserved = self
            .truth
            .emit(now, kv_box, buyer, a, EvKind::Reserved { sku, value });
        let h = self.hd().stores[kv]
            .kv
            .as_ref()
            .expect("cache_kv stores register kv counters");
        ctx.metrics
            .inc(if won { h.reserved } else { h.sold_out }, 1);
        if won {
            // truth already dropped when the command ran (see `kv_done`)
            self.sku_gauges(ctx, SKU);
            if let Some(q) = self.topo.checkouts[c].queue {
                self.publish(
                    ctx,
                    q,
                    Producer::Attempt(a),
                    MsgKind::OrderRequested,
                    NONE,
                    0,
                    SKU as u16,
                    buyer,
                    a,
                );
            } else {
                self.attempts[a as usize].kv_claimed = true;
                self.connect(ctx, a);
            }
            return;
        }
        // a clamped Memcached `decr` changed nothing for a refused buyer: nothing to give back
        if decr && !sold_out_on_zero {
            self.kv_send(ctx, kv, NONE, KvOp::Incr { sku });
        }
        let truth = self.db.stock.truth[SKU].true_remaining;
        let co = self.topo.checkouts[c].box_ix as u16;
        let kind = EvKind::Rejected(RejectReason::SoldOut);
        let rejected = self.truth.emit(now, co, buyer, a, kind);
        self.truth.sold_out(truth, reserved, rejected);
        self.respond(ctx, a, Outcome::SoldOut);
    }

    /// D3/D13: a kv stock attempt answers without a committed order (its order write failed or
    /// hit the unique index): its claim goes at once, even if the compensating `INCR` (sent with
    /// nobody waiting) never lands; that gap is drift.
    fn kv_give_up(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        const SKU: usize = 0;
        self.attempts[a as usize].kv_claimed = false;
        self.db.stock.release(SKU);
        self.sku_gauges(ctx, SKU);
        let kv = self.topo.stock_store;
        self.kv_send(ctx, kv, NONE, KvOp::Incr { sku: SKU as u16 });
    }

    /// Takes a pool connection, then starts the attempt's current transaction (`phase`). Behind
    /// a pooler (D10) the connection opens through its `max_client_conn` gate.
    pub(crate) fn connect(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let at = &mut self.attempts[a as usize];
        at.r#gen += 1;
        let (g, buyer, r#gen) = (at.replica as usize, at.buyer, at.r#gen);
        let c = self.replicas[g].checkout;
        let s = self.sql_store(c);
        let pooler = self.topo.checkouts[c].pooler;
        let store_box = self.topo.stores[s].box_ix;
        let down_box = pooler
            .map(|p| self.topo.poolers[p].box_ix)
            .filter(|&pb| self.faults.is_down(pb))
            .or_else(|| self.faults.is_down(store_box).then_some(store_box));
        if let Some(refuser) = down_box {
            let now = ctx.now().as_ns();
            self.truth.emit(
                now,
                refuser as u16,
                buyer,
                a,
                EvKind::Abort(AbortReason::Unavailable),
            );
            self.effects.push_back(Effect::Unavailable {
                caller: Caller::Attempt(a),
            });
            return;
        }
        let gate = match pooler {
            Some(p) => &mut self.poolers[p].client_gate,
            None => &mut self.gates[s],
        };
        let grant = self.replicas[g].pool.acquire(a, gate);
        self.store_gauges(ctx, s); // the gate may have opened a connection
        if let Some(p) = pooler {
            self.pooler_gauges(ctx, p);
        }
        match grant {
            PoolGrant::Granted(conn) => {
                self.attempts[a as usize].conn = conn;
                ctx.metrics.observe_ns(self.hd().checkouts[c].pool_wait, 0);
                self.begin_txn(ctx, a)
            }
            PoolGrant::Queued => {
                self.attempts[a as usize].queued_ns = ctx.now().as_ns();
                // D6: db_timeout_ms bounds the pool wait too
                let timeout = u64::from(self.topo.checkouts[c].cfg.db_timeout_ms) * MS;
                ctx.schedule_in(timeout, Event::PoolTimeout { attempt: a, r#gen });
            }
            PoolGrant::TooManyClients => {
                let refuser = match pooler {
                    Some(p) => self.topo.poolers[p].box_ix,
                    None => self.topo.stores[s].box_ix,
                };
                let now = ctx.now().as_ns();
                self.truth.emit(
                    now,
                    refuser as u16,
                    buyer,
                    a,
                    EvKind::Abort(AbortReason::TooManyClients),
                );
                // the error path runs from the effect queue, not here (see the variant's doc)
                self.effects.push_back(Effect::TooManyClients {
                    caller: Caller::Attempt(a),
                });
            }
        }
    }

    /// The pool wait ran out: leave the queue and take the error path, unless already granted.
    /// Behind a pooler the wait may be the txn's, for a server connection (D10).
    fn pool_timeout(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let g = self.attempts[a as usize].replica as usize;
        if self.replicas[g].pool.remove(a) {
            if self.attempts[a as usize].health_probe.is_some() {
                self.finish_probe(ctx, a, false);
            } else {
                self.db_error(ctx, a, AbortReason::Timeout);
            }
        } else {
            self.server_timeout(ctx, a);
        }
    }

    /// The transaction error path: count the error, then re-run it with a fresh connection
    /// after the checkout backoff. A purchase answers `Error` once `retry.max_attempts` tries
    /// are spent; confirm and restore have no cap (D7: they must land).
    fn db_error(&mut self, ctx: &mut Ctx<Event>, a: u32, reason: AbortReason) {
        let c = self.locate(a).0;
        let code = match reason {
            AbortReason::SerializationFailure => {
                self.counts.serialization_failures += 1;
                metrics::SERIALIZATION
            }
            // D4: retried exactly like 40001
            AbortReason::Deadlock => {
                self.counts.deadlocks += 1;
                metrics::DEADLOCK
            }
            AbortReason::Timeout => {
                self.counts.db_timeouts += 1;
                metrics::DB_TIMEOUT
            }
            AbortReason::TooManyClients => {
                self.counts.too_many_clients += 1;
                metrics::TOO_MANY_CLIENTS
            }
            // D9: retried with the checkout policy
            AbortReason::Throttled => metrics::THROTTLED,
            AbortReason::CasTimeout => metrics::CAS_TIMEOUT,
            AbortReason::HotRowProtection => metrics::HOT_ROW,
            // D12: retried exactly like 40001
            AbortReason::Fencing => metrics::FENCING,
            AbortReason::ConnectionReset => metrics::RESET,
            AbortReason::Unavailable => {
                self.counts.unavailable += 1;
                metrics::UNAVAILABLE
            }
            AbortReason::ConnectionLost => {
                self.counts.connection_lost += 1;
                metrics::UNAVAILABLE
            }
            other => {
                debug_assert!(
                    false,
                    "{other:?} has its own path and never reaches db_error"
                );
                self.respond(ctx, a, Outcome::Error); // answer rather than stall
                return;
            }
        };
        let h = &self.hd().checkouts[c];
        let error = if code == metrics::HOT_ROW {
            h.hot_row.expect("hot_row registered with a Vitess store")
        } else {
            h.errors[code]
        };
        let retries = h.retries;
        ctx.metrics.inc(error, 1);
        if let Some(w) = self.attempts[a as usize].key_write.take() {
            self.key_written(ctx, a, w, false);
            return;
        }
        let retry = &self.topo.checkouts[c].cfg.retry;
        let at = &mut self.attempts[a as usize];
        at.db_tries += 1;
        if at.phase != TxnKind::Purchase || at.db_tries < retry.max_attempts {
            self.counts.checkout_retries += 1;
            ctx.metrics.inc(retries, 1);
            let mut d = backoff_ns(
                &retry.backoff,
                at.db_tries,
                at.last_backoff_ns,
                &mut self.checkouts[c].retry,
            );
            at.last_backoff_ns = d;
            if matches!(
                reason,
                AbortReason::TooManyClients
                    | AbortReason::Unavailable
                    | AbortReason::ConnectionLost
            ) {
                // shortcut: a refused or lost connect costs ≥ 1 ms, so uncapped compensation
                // retries cannot spin at one instant; model the real connect round trip if it matters.
                d = d.max(MS);
            }
            let r#gen = at.r#gen;
            ctx.schedule_in(d, Event::Backoff { attempt: a, r#gen });
        } else {
            self.respond(ctx, a, Outcome::Error);
        }
    }

    /// D22: a GC pause added to one `App` step of checkout `c`: with probability `prob`, a
    /// `duration` sample from `box/{checkout}/gc`. Draws nothing without `gc_pause: pauses`.
    pub(crate) fn gc_pause_ns(&mut self, c: usize) -> u64 {
        let GcPause::Pauses { prob, duration } = &self.topo.checkouts[c].cfg.gc_pause else {
            return 0;
        };
        let rng = self.checkouts[c]
            .gc
            .as_mut()
            .expect("init opens the gc stream with pauses");
        if unit_f64(rng) < *prob {
            duration.sample_ns(rng)
        } else {
            0
        }
    }

    /// Checkout `c`'s `retry.backoff` before its `n`-th retry (1-based), from its retry stream.
    pub(crate) fn retry_backoff_ns(&mut self, c: usize, a: u32, n: u32) -> u64 {
        let b = &self.topo.checkouts[c].cfg.retry.backoff;
        let prev = self.attempts[a as usize].last_backoff_ns;
        let d = backoff_ns(b, n, prev, &mut self.checkouts[c].retry);
        self.attempts[a as usize].last_backoff_ns = d;
        d
    }

    /// D15: checkout `c`'s `payment_retry.backoff` before its `n`-th payment retry, from the
    /// same retry stream.
    pub(crate) fn pay_backoff_ns(&mut self, c: usize, a: u32, n: u32) -> u64 {
        let b = &self.topo.checkouts[c].payment_retry.backoff;
        let prev = self.attempts[a as usize].last_backoff_ns;
        let d = backoff_ns(b, n, prev, &mut self.checkouts[c].retry);
        self.attempts[a as usize].last_backoff_ns = d;
        d
    }

    fn react(&mut self, ctx: &mut Ctx<Event>, e: Effect) {
        let dead = match &e {
            Effect::App {
                caller: Caller::Attempt(a),
            }
            | Effect::Done {
                caller: Caller::Attempt(a),
                ..
            }
            | Effect::TooManyClients {
                caller: Caller::Attempt(a),
            }
            | Effect::Replay { attempt: a, .. }
            | Effect::KvReply { attempt: a, .. }
            | Effect::PayResult {
                caller: Caller::Attempt(a),
                ..
            }
            | Effect::PublishAck {
                producer: Producer::Attempt(a),
                ..
            } => self.attempts[*a as usize].killed,
            _ => false,
        };
        if dead {
            return;
        }
        match e {
            Effect::App { caller } => match caller {
                Caller::Attempt(attempt) => {
                    let (c, _) = self.locate(attempt);
                    let base_d = self.topo.checkouts[c]
                        .cfg
                        .app_time
                        .sample_ns(&mut self.checkouts[c].app)
                        + self.gc_pause_ns(c);
                    let r#gen = self.attempts[attempt as usize].r#gen;
                    let g = self.attempts[attempt as usize].replica as usize;
                    if let Some(slot) = self.k8s_pod_slot(c, g) {
                        let d = self.topo.k8s.managing(c).expect("managed checkout");
                        let scaled = if let Some(limit) =
                            self.topo.k8s.deployments[d].cfg.cpu_limit_millis
                        {
                            let cores = limit.div_ceil(1000);
                            (u128::from(base_d) * u128::from(cores) * 1000)
                                .div_ceil(u128::from(limit)) as u64
                        } else {
                            base_d
                        };
                        let at = &mut self.attempts[attempt as usize];
                        at.app_base_ns = base_d;
                        at.app_scaled_ns = scaled;
                        let queued = self.k8s.as_mut().unwrap().pods[slot]
                            .cpu_slots
                            .as_mut()
                            .is_some_and(|cpu| !cpu.acquire(attempt));
                        if !queued {
                            ctx.schedule_in(scaled, Event::AppDone { attempt, r#gen });
                        }
                    } else {
                        ctx.schedule_in(base_d, Event::AppDone { attempt, r#gen });
                    }
                }
                Caller::Job(j) => self.resume(ctx, Caller::Job(j)),
                Caller::System(_) => {}
            },
            Effect::Done { caller, end } => match caller {
                Caller::Attempt(attempt) => {
                    if matches!(end, End::Aborted(AbortReason::ConnectionLost)) {
                        // a store fault ended the txn under a pending AppDone: make it stale, or
                        // `handle` mistakes it for the pre-check's (txn == NONE) and reconnects
                        self.attempts[attempt as usize].r#gen += 1;
                    }
                    // D5 step 3: the connection goes back to the pool, FIFO.
                    self.release_attempt_conn(ctx, attempt);
                    if self.attempts[attempt as usize].health_probe.is_some() {
                        self.finish_probe(ctx, attempt, matches!(end, End::Committed(_)));
                        return;
                    }
                    if let End::Committed(_) = end
                        && let Some(w) = self.attempts[attempt as usize].key_write.take()
                    {
                        self.key_written(ctx, attempt, w, true);
                        return;
                    }
                    match end {
                        End::Committed(o) => self.committed(ctx, attempt, o),
                        End::Aborted(AbortReason::OptimisticConflict) => {
                            self.optimistic_rerun(ctx, attempt)
                        }
                        // D7: never retried
                        End::Aborted(AbortReason::UniqueViolation) => {
                            self.respond(ctx, attempt, Outcome::LimitExceeded)
                        }
                        End::Aborted(reason) => self.db_error(ctx, attempt, reason),
                    }
                }
                Caller::Job(j) => self.job_done(ctx, j, end),
                Caller::System(box_ix) => {
                    if self.expiry_by_box(box_ix) {
                        self.expiry_done(ctx, end);
                    } else if let Some(rec) = self.reconciler_by_box(box_ix) {
                        self.reconciler_done(ctx, rec, end);
                    } else if let Some(r) = self.relay_by_box(box_ix) {
                        self.relay_poll_done(ctx, r, end);
                    }
                }
            },
            Effect::TooManyClients { caller } => match caller {
                Caller::Attempt(attempt) => {
                    if self.attempts[attempt as usize].health_probe.is_some() {
                        self.finish_probe(ctx, attempt, false);
                    } else {
                        self.db_error(ctx, attempt, AbortReason::TooManyClients);
                    }
                }
                Caller::Job(j) => self.job_db_error(ctx, j, AbortReason::TooManyClients),
                Caller::System(_) => {}
            },
            Effect::Unavailable { caller } => match caller {
                Caller::Attempt(attempt) => {
                    if self.attempts[attempt as usize].health_probe.is_some() {
                        self.finish_probe(ctx, attempt, false);
                    } else {
                        self.db_error(ctx, attempt, AbortReason::Unavailable);
                    }
                }
                Caller::Job(j) => self.job_db_error(ctx, j, AbortReason::Unavailable),
                Caller::System(_) => {}
            },
            Effect::Replay { attempt, outcome } => self.respond(ctx, attempt, outcome),
            Effect::KvReply { attempt, reply } => self.kv_reply(ctx, attempt, reply),
            Effect::PayResult {
                caller,
                order,
                result,
            } => match caller {
                Caller::Attempt(a) => self.pay_result(ctx, a, result),
                Caller::Job(j) => self.job_pay_result(ctx, j, order, result),
                Caller::System(_) => {}
            },
            Effect::PublishAck { producer, msg } => match producer {
                Producer::Attempt(a) => self.respond(ctx, a, Outcome::Ok),
                Producer::Relay(r) => self.relay_publish_ack(ctx, usize::from(r), msg),
            },
        }
    }

    /// A transaction committed. A purchase that left a pending order goes on to payment
    /// (D5 step 6); a direct-path win publishes `OrderRequested`; everything else answers the
    /// client.
    fn committed(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
        let at = &self.attempts[a as usize];
        let (order, claim_row, buyer) = (at.order, at.claim_row, at.buyer);
        if at.phase == TxnKind::Purchase {
            let co = &self.topo.checkouts[self.locate(a).0];
            if order != NONE && co.payment.is_some() {
                self.pay(ctx, Caller::Attempt(a), order);
                return;
            }
            if order == NONE
                && o == Outcome::Ok
                && let Some(q) = self.topo.checkouts[self.locate(a).0].queue
            {
                self.publish(
                    ctx,
                    q,
                    Producer::Attempt(a),
                    MsgKind::OrderRequested,
                    NONE,
                    claim_row,
                    0,
                    buyer,
                    a,
                );
                return;
            }
        }
        self.respond(ctx, a, o);
    }

    /// Re-acquires a connection for the compensating transaction `phase`, which takes the
    /// order: nothing else settles it from now on (D15).
    pub(crate) fn compensate(&mut self, ctx: &mut Ctx<Event>, a: u32, phase: TxnKind) {
        if phase == TxnKind::Restore
            && let Some(g) = self.topo.checkouts[self.locate(a).0].saga
        {
            ctx.metrics.inc(self.hd().sagas[g][1], 1);
        }
        let at = &mut self.attempts[a as usize];
        at.phase = phase;
        at.db_tries = 0;
        at.opt_tries = 0;
        self.orders[at.order as usize].settling = Some(phase);
        self.connect(ctx, a);
    }

    /// 0 rows from `UPDATE … WHERE version = v`: re-run the transaction after the checkout
    /// backoff, a purchase at most `max_retries` times, a restore without cap.
    fn optimistic_rerun(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        self.counts.optimistic_conflicts += 1;
        let (c, s) = self.locate(a);
        let retries = self.hd().checkouts[c].retries;
        let max_retries = match *self.topo.stores[s].cfg.strategy() {
            StockStrategy::Optimistic { max_retries } => max_retries,
            _ => 0,
        };
        let at = &mut self.attempts[a as usize];
        if at.phase == TxnKind::Purchase && at.opt_tries >= max_retries {
            self.respond(ctx, a, Outcome::Error);
            return;
        }
        at.opt_tries += 1;
        self.counts.checkout_retries += 1;
        ctx.metrics.inc(retries, 1);
        let d = backoff_ns(
            &self.topo.checkouts[c].cfg.retry.backoff,
            at.opt_tries,
            at.last_backoff_ns,
            &mut self.checkouts[c].retry,
        );
        at.last_backoff_ns = d;
        ctx.schedule_in(
            d,
            Event::Backoff {
                attempt: a,
                r#gen: at.r#gen,
            },
        );
    }

    pub(crate) fn release_attempt_conn(&mut self, ctx: &mut Ctx<Event>, attempt: u32) {
        let at = &self.attempts[attempt as usize];
        let (g, conn) = (at.replica as usize, at.conn);
        if let Some(next) = self.replicas[g].pool.release(conn) {
            self.attempts[next as usize].conn = conn;
            let waited = ctx.now().as_ns() - self.attempts[next as usize].queued_ns;
            let c = self.replicas[g].checkout;
            ctx.metrics
                .observe_ns(self.hd().checkouts[c].pool_wait, waited);
            self.begin_txn(ctx, next);
        }
    }

    /// D8: the key owner writes its finish before it answers, its thread held.
    pub(crate) fn respond(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
        let at = &self.attempts[a as usize];
        if !at.killed
            && !at.system
            && at.buyer != NONE
            && matches!(self.buyers[at.buyer as usize].idem, Idem::InFlight { owner, .. } if owner == a)
        {
            if at.kv_claimed {
                self.kv_give_up(ctx, a); // the real checkout returns the unit before the finish
            }
            self.key_write(ctx, a, KeyWrite::Finish(o));
            return;
        }
        self.respond_now(ctx, a, o);
    }

    /// D5 step 4: release the thread (a waiter starts at step 2) and record the outcome. The
    /// key owner settles its key first (D8), then its waiters get the same answer, FIFO. A
    /// system attempt (D15) only gives its thread back.
    fn respond_now(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
        if self.attempts[a as usize].killed {
            return;
        }
        if self.attempts[a as usize].system {
            let g = self.attempts[a as usize].replica as usize;
            let (next, c) = (
                self.replicas[g].threads.release(),
                self.replicas[g].checkout,
            );
            self.checkout_queue_gauge(ctx, c);
            if let Some(next) = next {
                self.thread_granted(ctx, next);
            }
            return;
        }
        if self.attempts[a as usize].kv_claimed {
            self.kv_give_up(ctx, a);
        }
        let at = &self.attempts[a as usize];
        let (g, path, buyer) = (at.replica as usize, at.lb_path, at.buyer as usize);
        let mut waiter = NONE;
        if let Idem::InFlight { owner, waiters } = self.buyers[buyer].idem
            && owner == a
        {
            waiter = waiters;
            // an error drops the key, so a retry re-executes (ruling P2a-8)
            self.buyers[buyer].idem = if o == Outcome::Error {
                Idem::Free
            } else {
                Idem::Done(o)
            };
        }
        self.replicas[g].inflight -= 1;
        self.attempts[a as usize].server_done = true;
        if self.ewma.enabled() && path[0] != NO_HOP {
            let peak = self.topo.lbs[usize::from(path[0])].algorithm == LbAlgorithm::PeakEwma;
            let now = ctx.now().as_ns();
            let sample = now - self.attempts[a as usize].sent_ns;
            self.ewma.observe(g, sample, now, peak);
        }
        for l in path.into_iter().take_while(|&l| l != NO_HOP) {
            self.lbs[usize::from(l)].inflight -= 1;
        }
        let next = self.replicas[g].threads.release();
        let c = self.replicas[g].checkout;
        self.checkout_queue_gauge(ctx, c);
        // ruling P2b-11: checkouts count the first five outcomes plus P2c blocked/not_started
        if let Some(ix) = metrics::checkout_outcome_ix(o) {
            ctx.metrics.inc(self.hd().checkouts[c].requests[ix], 1);
        }
        if let Some(next) = next {
            self.thread_granted(ctx, next);
        }
        self.finish_mesh_request(ctx, a, Some(o), true);
        self.drain_lb_queues(ctx);
        self.http_result(ctx, a, o);
        while waiter != NONE {
            let next = self.attempts[waiter as usize].next_waiter;
            self.respond(ctx, waiter, o); // a waiter owns no key: no deeper recursion
            waiter = next;
        }
    }

    /// K7/K12/K11: fails an active attempt whose pod died (`ConnectionReset`).
    pub(crate) fn kill_attempt(&mut self, ctx: &mut Ctx<Event>, a: u32, co: usize, co_box: u16) {
        let now = ctx.now().as_ns();
        let (txn, conn, buyer, path, system) = {
            let at = &mut self.attempts[a as usize];
            at.killed = true;
            at.server_done = true;
            at.r#gen += 1;
            let res = (at.txn, at.conn, at.buyer as usize, at.lb_path, at.system);
            at.conn = NONE;
            at.txn = NONE;
            res
        };
        if conn != NONE
            && let Some(p) = self.topo.checkouts[co].pooler
        {
            if txn != NONE {
                self.poolers[p].unpin(conn);
            } else {
                self.release_pinned(ctx, p, conn);
            }
        }
        if txn != NONE {
            self.kill_txn(ctx, txn);
        }
        for l in path.into_iter().take_while(|&l| l != NO_HOP) {
            self.lbs[usize::from(l)].inflight -= 1;
        }
        ctx.metrics
            .inc(self.hd().checkouts[co].errors[metrics::RESET], 1);
        self.truth.emit(
            now,
            co_box,
            buyer as u32,
            a,
            EvKind::Abort(AbortReason::ConnectionReset),
        );
        if system {
            return;
        }
        let mut waiter = NONE;
        if let Idem::InFlight { owner, waiters } = self.buyers[buyer].idem
            && owner == a
        {
            waiter = waiters;
            self.buyers[buyer].idem = Idem::Free;
        }
        self.finish_mesh_request(ctx, a, None, false);
        self.http_result(ctx, a, Outcome::Error);
        while waiter != NONE {
            let next = self.attempts[waiter as usize].next_waiter;
            // The pod cleanup loop handles its own waiters without releasing dead resources.
            if self.attempts[waiter as usize].replica != self.attempts[a as usize].replica {
                self.respond(ctx, waiter, Outcome::Error);
            }
            waiter = next;
        }
    }

    /// The answer reaches the client, unless it already gave up: a late response only
    /// updated server-side state.
    pub(crate) fn client_result(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
        let at = &mut self.attempts[a as usize];
        if at.client_done {
            return;
        }
        at.client_done = true;
        let mut waited = ctx.now().as_ns() - at.sent_ns;
        let (buyer, edge_hop) = (at.buyer, usize::from(at.edge_hop));
        // an answer from the core crossed every hop to it; an edge answer is charged none
        if edge_hop >= self.topo.chains[0].hops.len() {
            waited += self.topo.core_net_hops(0) * self.topo.hop_ns;
        }
        self.reply_resolved(a);
        let is_bot = self.buyers[buyer as usize].bot != NONE;
        let source_box = if is_bot {
            self.topo.bots.expect("bot needs bots box") as u16
        } else {
            self.topo.buyers as u16
        };
        self.truth
            .respond(ctx.now().as_ns(), source_box, buyer, a, o.into());
        match o {
            Outcome::Ok => self.counts.ok += 1,
            Outcome::SoldOut => self.counts.sold_out += 1,
            Outcome::PaymentFailed => self.counts.payment_failed += 1,
            Outcome::LimitExceeded => self.counts.limit_exceeded += 1,
            Outcome::Error => self.counts.error += 1,
            Outcome::Pending => self.counts.pending += 1,
            Outcome::Throttled { .. } => self.counts.throttled += 1,
            Outcome::Blocked => self.counts.blocked += 1,
            Outcome::NotSelected => self.counts.not_selected += 1,
            Outcome::NotStarted => self.counts.not_started += 1,
            Outcome::Entered => self.counts.entered += 1,
        }
        if !is_bot {
            self.latency.saturating_record(waited);
            let h = self.hd();
            let (outcome, latency) = (h.buyers[metrics::outcome_ix(o)], h.buyer_latency);
            ctx.metrics.inc(outcome, 1);
            ctx.metrics.observe_ns(latency, waited);
        } else if let Some(bots_h) = self.hd().bots {
            ctx.metrics.inc(bots_h[metrics::outcome_ix(o)], 1);
        }
        self.next_try(ctx, a, Some(o));
    }
}

impl Model for FlashSale {
    type Event = Event;

    fn init(&mut self, ctx: &mut Ctx<Event>) {
        let key = |ix: usize, what: &str| format!("box/{}/{what}", self.topo.box_ids[ix].as_str());
        for lb in &self.topo.lbs {
            self.lbs.push(Lb {
                rr: 0,
                inflight: 0,
                ring: if lb.algorithm == LbAlgorithm::RingHash {
                    crate::lb::build_ring(lb.targets.len())
                } else {
                    Vec::new()
                },
                queue: VecDeque::with_capacity(if lb.max_conn.is_some() { 256 } else { 0 }),
                stream: ctx.stream(&key(lb.box_ix, "lb")),
            });
        }
        let count = u64::from(self.scenario.buyers.count);
        let replicas: u64 = self
            .topo
            .checkouts
            .iter()
            .map(|c| u64::from(c.cfg.replicas))
            .sum();
        let per_replica = count / replicas.max(1);
        for (c, co) in self.topo.checkouts.iter().enumerate() {
            self.checkouts.push(Checkout {
                first_replica: self.replicas.len(),
                rr: 0,
                app: ctx.stream(&key(co.box_ix, "app")),
                retry: ctx.stream(&key(co.box_ix, "retry")),
                check: (co.cfg.stock_check != StockCheck::None)
                    .then(|| ctx.stream(&key(co.box_ix, "stock_check"))),
                gc: matches!(co.cfg.gc_pause, GcPause::Pauses { .. })
                    .then(|| ctx.stream(&key(co.box_ix, "gc"))),
            });
            let slots = self.topo.k8s.managing(c).map_or(co.cfg.replicas, |d| {
                self.topo.k8s.deployments[d].pod_slots()
            });
            let waiters = reserve(per_replica.min(u64::from(co.cfg.threads_per_replica)));
            for _ in 0..slots {
                self.replicas.push(Replica {
                    checkout: c,
                    threads: Servers::new(co.cfg.threads_per_replica, reserve(per_replica)),
                    pool: Pool::new(co.cfg.pool_size, waiters),
                    inflight: 0,
                    requests: 0,
                });
            }
        }
        if self
            .topo
            .lbs
            .iter()
            .any(|l| matches!(l.algorithm, LbAlgorithm::Ewma | LbAlgorithm::PeakEwma))
        {
            self.ewma = crate::lb::Ewma::new(self.replicas.len());
        }
        let per_store = reserve(count / self.topo.stores.len().max(1) as u64);
        for store in &self.topo.stores {
            // D9: a NoSQL store has no connection limit
            let max_connections = store.cfg.max_connections().unwrap_or(u32::MAX);
            let stream = ctx.stream(&key(store.box_ix, "db"));
            let bucket = matches!(store.cfg.strategy(), StockStrategy::Bucketed { .. })
                .then(|| ctx.stream(&key(store.box_ix, "bucket")));
            // D8: `nodes × cores_per_node` cores, plus TiDB's PD server
            self.db.open_store(&store.cfg, stream, bucket, per_store);
            self.gates.push(Gate::new(max_connections));
            let replica_streams = |n: u32| -> Vec<Xoshiro256PlusPlus> {
                (0..n)
                    .map(|r| ctx.stream(&key(store.box_ix, &format!("replica/{r}"))))
                    .collect()
            };
            // D13: a kv replicates its own values, not the stock rows
            let kv_cfg = match &store.cfg {
                StoreCfg::CacheKv(c) => Some(c),
                _ => None,
            };
            let replicas = match store.cfg.replication().parts() {
                Some((replicas, _)) if kv_cfg.is_none() => Some(Replicas::new(
                    &self.db.stock,
                    (0..replicas)
                        .map(|r| ctx.stream(&key(store.box_ix, &format!("replica/{r}"))))
                        .collect(),
                )),
                _ => None,
            };
            self.read_replicas.push(replicas);
            let kv = kv_cfg.map(|c| {
                let stock = self.scenario.skus.iter().map(|s| s.stock as i64).collect();
                let reps = c
                    .replication
                    .parts()
                    .map_or_else(Vec::new, |(n, _)| replica_streams(n));
                let memcached = c.flavor == KvFlavor::Memcached;
                let stream = ctx.stream(&key(store.box_ix, "kv"));
                Kv::new(stock, memcached, stream, reps, per_store)
            });
            self.kvs.push(kv);
        }
        for p in &self.topo.poolers {
            let c = &p.cfg;
            let pin = ctx.stream(&key(p.box_ix, "pin"));
            let pooler = Pooler::new(c.max_client_conn, c.pool_size, c.mode, pin, per_store);
            self.poolers.push(pooler);
        }
        for (ix, cfg) in &self.topo.payments {
            let stream = ctx.stream(&key(*ix, "pay"));
            self.pay_boxes
                .push(PayBox::new(stream, cfg, reserve(count)));
        }
        for q in &self.topo.queues {
            self.queues.push(Queue::new(
                &q.cfg.broker,
                ctx.stream(&key(q.box_ix, "publish")),
                ctx.stream(&key(q.box_ix, "deliver")),
                reserve(count),
            ));
        }
        for (w, wt) in self.topo.workers.iter().enumerate() {
            let dep = self.topo.k8s.managing_worker(w);
            let slots = dep.map_or(wt.cfg.replicas, |d| {
                self.topo.k8s.deployments[d].pod_slots()
            });
            self.workers.push(Worker::new(
                &wt.cfg,
                slots as usize,
                dep.is_none(),
                [
                    ctx.stream(&key(wt.box_ix, "process")),
                    ctx.stream(&key(wt.box_ix, "crash")),
                    ctx.stream(&key(wt.box_ix, "poison")),
                    ctx.stream(&key(wt.box_ix, "retry")),
                ],
                reserve(count),
            ));
            for r in 0..slots {
                self.queues[wt.queue].add_consumer(w as u16, r as u16);
            }
            if let Broker::RedisStreams {
                autoclaim_interval_ms,
                ..
            } = self.topo.queues[wt.queue].cfg.broker
            {
                ctx.schedule_in(
                    u64::from(autoclaim_interval_ms) * MS,
                    Event::Autoclaim {
                        queue: wt.queue as u16,
                        worker: w as u16,
                    },
                );
            }
        }
        for (r, rt) in self.topo.relays.iter().enumerate() {
            self.relays.push(Relay::new(
                ctx.stream(&key(rt.box_ix, "crash")),
                ctx.stream(&key(rt.box_ix, "lag")),
                reserve(count),
            ));
            if let OutboxMode::Polling { interval_ms, .. } = rt.cfg.mode {
                ctx.schedule_in(
                    u64::from(interval_ms) * MS,
                    Event::RelayTick {
                        relay: r as u16,
                        r#gen: 0,
                    },
                );
            }
        }
        if let Some(et) = &self.topo.expiry {
            ctx.schedule_in(u64::from(et.cfg.interval_ms) * MS, Event::ExpiryTick);
        }
        for (r, rt) in self.topo.reconcilers.iter().enumerate() {
            self.reconcilers
                .push(Reconciler::new(self.scenario.skus.len()));
            ctx.schedule_in(
                u64::from(rt.cfg.interval_ms) * MS,
                Event::ReconcileTick {
                    reconciler: r as u16,
                },
            );
        }

        // D1 + D2 through PD1: the same buyers in every design (common random numbers).
        let plans = buyer_schedule(&self.scenario, self.seed);
        self.arrivals.reserve(plans.len());
        for p in plans {
            self.arrivals.push((p.send_ns, p.buyer));
            self.buyers.push(Buyer {
                rank: p.rank,
                retry_backoff_ns: p.retry_backoff_ns,
                double_click: p.double_click,
                dc_delay_ns: p.double_click_delay_ns,
                tries: 0,
                primary: NONE,
                refreshes: 0,
                owner: p.buyer,
                bot: NONE,
                first_order: NONE,
                idem: Idem::Free,
            });
        }
        self.arrivals.sort_unstable();
        if let Some(ref bt) = self.scenario.bots {
            let human_count = self.scenario.buyers.count;
            let per_bot = bt.accounts_per_bot;
            for b in 0..bt.count {
                let first_acc = human_count + b * per_bot;
                for _ in 0..per_bot {
                    self.buyers.push(Buyer {
                        rank: u32::MAX,
                        retry_backoff_ns: Vec::new(),
                        double_click: false,
                        dc_delay_ns: 0,
                        tries: 0,
                        primary: NONE,
                        refreshes: 0,
                        owner: first_acc,
                        bot: b,
                        first_order: NONE,
                        idem: Idem::Free,
                    });
                }
                self.bots.push(Bot {
                    first_account: first_acc,
                    account_count: per_bot,
                    next_account: 0,
                    stream: ctx.stream(&format!("bot/{b}")),
                });
            }
            for p in bot_schedule(&self.scenario, self.seed) {
                self.count_client(p.arrive_ns);
                ctx.schedule_at(SimTime(p.arrive_ns), Event::BotNext { bot: p.bot });
            }
        }
        let sku_ids: Vec<_> = self.scenario.skus.iter().map(|s| s.id.clone()).collect();
        self.h = Some(Handles::register(&mut ctx.metrics, &self.topo, &sku_ids));
        self.edge.init(ctx, &self.topo);
        self.faults.init(ctx, &self.topo.faults, &self.topo.box_ids);
        for sku in 0..sku_ids.len() {
            self.sku_gauges(ctx, sku);
        }
        faults::schedule(ctx, &self.topo.faults); // D21: none without scenario faults (D1)
        self.init_k8s(ctx);
        if self.cuts_faults() {
            ctx.schedule_at(SimTime(self.sends_end_ns), Event::FaultCut);
        }
        for q in 0..self.queues.len() {
            self.kafka_assign_initial(q);
        }
        if let Some(&(t, _)) = self.arrivals.first() {
            self.count_client(t);
            ctx.schedule_at(SimTime(t), Event::NextArrival { cursor: 0 });
        }
    }

    fn handle(&mut self, ctx: &mut Ctx<Event>, event: Event) {
        // Never true without a drain (`sends_end_ns`, `fault_cut_ns` are u64::MAX). In a drain, as
        // in a real run: no client send or give-up after the end, no fault starts after the cut,
        // and the ones running end at it (`cut_faults`).
        let now = ctx.now().as_ns();
        if matches!(
            event,
            Event::NextArrival { .. }
                | Event::Send { .. }
                | Event::ClientRetry { .. }
                | Event::BotNext { .. }
                | Event::TokenNotify { .. }
        ) && now < self.sends_end_ns
        {
            self.client_events -= 1;
        }
        if (now >= self.sends_end_ns
            && matches!(
                event,
                Event::NextArrival { .. }
                    | Event::Send { .. }
                    | Event::ClientRetry { .. }
                    | Event::Refresh { .. }
                    | Event::BotNext { .. }
                    | Event::RoomPoll { .. }
                    | Event::TokenNotify { .. }
                    | Event::Abandon { .. }
            ))
            || (now >= self.fault_cut_ns
                && matches!(
                    event,
                    Event::FaultStart { .. }
                        | Event::FaultFire { .. }
                        | Event::K8s(K8sEvent::ChaosStart { .. })
                ))
            || (now > self.fault_cut_ns
                && matches!(
                    event,
                    Event::FaultEnd { .. } | Event::K8s(K8sEvent::ChaosEnd { .. })
                ))
        {
            return;
        }
        if self.faults.was_released(&event, now) {
            return; // the drain's fault cut ran it early (`Faults::hold`)
        }
        match event {
            Event::NextArrival { cursor } => self.next_arrival(ctx, cursor),
            Event::Send { attempt } => self.send(ctx, attempt),
            Event::AppDone { attempt, r#gen }
                if r#gen == self.attempts[attempt as usize].r#gen
                    && !self.attempts[attempt as usize].killed =>
            {
                if self.attempts[attempt as usize].txn == NONE && self.kv_stock() {
                    self.k8s_app_done(ctx, attempt);
                    self.kv_reserve(ctx, attempt);
                } else if self.attempts[attempt as usize].txn == NONE {
                    self.stock_check_read(ctx, attempt) // D11: the pre-check's hold is over
                } else {
                    self.k8s_app_done(ctx, attempt);
                    self.resume(ctx, Caller::Attempt(attempt))
                }
            }
            Event::Backoff { attempt, r#gen }
                if r#gen == self.attempts[attempt as usize].r#gen
                    && !self.attempts[attempt as usize].killed =>
            {
                self.connect(ctx, attempt)
            }
            Event::PoolTimeout { attempt, r#gen }
                if r#gen == self.attempts[attempt as usize].r#gen
                    && !self.attempts[attempt as usize].killed =>
            {
                self.pool_timeout(ctx, attempt)
            }
            Event::PaymentDone { attempt } => self.payment_done(ctx, attempt),
            Event::PaymentDeadline { attempt } => self.payment_deadline(ctx, attempt),
            Event::LateCapture { order } => self.late_capture(ctx, order),
            Event::StmtDone { txn, seq } => self.stmt_done(ctx, txn, seq),
            Event::WaitTimeout { txn, seq } => self.wait_timeout(ctx, txn, seq),
            Event::BatchClose { store, sku, r#gen } => {
                self.batch_close(ctx, usize::from(store), usize::from(sku), r#gen)
            }
            Event::RaftDone { txn, seq } => self.raft_done(ctx, txn, seq),
            Event::TsoDone { txn, seq } => self.tso_done(ctx, txn, seq),
            Event::ReplicaApply {
                store,
                replica,
                row,
                value,
            } => self.replica_apply(usize::from(store), usize::from(replica), row, value),
            Event::LockExpire { kv, token } => self.lock_expire(ctx, usize::from(kv), token),
            Event::KvDone { kv, cmd } => self.kv_done(ctx, usize::from(kv), cmd),
            Event::KvReplicate { kv, replica, seq } => {
                self.kv_replicate_apply(usize::from(kv), usize::from(replica), seq)
            }
            Event::FaultFire { ix } => self.fire_fault(ctx, usize::from(ix)),
            Event::KvAck { kv, ack } => self.kv_ack(usize::from(kv), ack),
            Event::PayDone { payment, n } => self.pay_done(ctx, payment, n),
            Event::PayRetry { payment, n } => self.pay_retry(ctx, payment, n),
            Event::SagaSlotFree { payment, n } => self.saga_slot_free(ctx, payment, n),
            Event::SagaSlotStart { payment } => self.saga_slot_start(ctx, payment),
            Event::Webhook { payment, copy } => self.webhook(ctx, payment, copy),
            Event::StatusCheck { payment, n } => self.status_check(ctx, payment, n),
            Event::Settle { payment } => self.settle(ctx, payment),
            Event::Capture { payment } => self.capture_call(ctx, payment),
            Event::AutoVoid { payment } => self.auto_void(payment),
            Event::Published { queue, msg } => self.queue_published(ctx, usize::from(queue), msg),
            Event::Deliver { queue, msg, n } => {
                self.queue_deliver_done(ctx, usize::from(queue), msg, n)
            }
            Event::JobStep { job, r#gen } => self.job_step(ctx, job, r#gen),
            Event::LeaseExpire { queue, msg, n } => {
                self.lease_expire(ctx, usize::from(queue), msg, n)
            }
            Event::WorkerRestart { worker, replica } => {
                self.worker_restart(ctx, usize::from(worker), usize::from(replica))
            }
            Event::RebalanceDone { queue, r#gen } => {
                self.rebalance_done(ctx, usize::from(queue), r#gen)
            }
            Event::Autoclaim { queue, worker } => {
                self.streams_autoclaim(ctx, usize::from(queue), usize::from(worker))
            }
            Event::RelayTick { relay, r#gen } => self.relay_tick(ctx, usize::from(relay), r#gen),
            Event::RelayRestart { relay, r#gen } => {
                self.relay_restart(ctx, usize::from(relay), r#gen)
            }
            Event::ExpiryTick => self.expiry_tick(ctx),
            Event::ReconcileTick { reconciler } => {
                self.reconcile_tick(ctx, usize::from(reconciler))
            }
            Event::K8s(e) => self.handle_k8s(ctx, e),
            Event::Refresh { attempt, tgen } => self.refresh_fired(ctx, attempt, tgen),
            Event::Abandon { attempt, tgen } => self.abandon_fired(ctx, attempt, tgen),
            Event::EdgeNext { attempt } => self.edge_next(ctx, attempt),
            Event::BotNext { bot } => self.handle_bot_next(ctx, bot),
            Event::RoomOpen { edge } => self.handle_room_open(ctx, usize::from(edge)),
            Event::RoomTick { edge } => self.handle_room_tick(ctx, usize::from(edge)),
            Event::RoomPoll { attempt, tgen } => self.handle_room_poll(ctx, attempt, tgen),
            Event::RoomSync { edge } => self.handle_room_sync(ctx, usize::from(edge)),
            Event::SessionExpire { identity, r#gen } => {
                self.handle_session_expire(ctx, identity, r#gen)
            }
            Event::LotteryDraw { edge } => self.handle_lottery_draw(ctx, usize::from(edge)),
            Event::TokenNotify { identity } => self.handle_token_notify(ctx, identity),
            Event::OriginDone { edge, fetch } => {
                self.handle_origin_done(ctx, usize::from(edge), fetch)
            }
            Event::FaultStart { fault } => self.fault_start(ctx, usize::from(fault)),
            Event::FaultEnd { fault } => self.fault_end(ctx, usize::from(fault)),
            Event::FaultCut => {} // `cut_due` below
            Event::Reply { attempt, outcome } => self.http_result(ctx, attempt, outcome),
            Event::AppDone { .. } | Event::Backoff { .. } | Event::PoolTimeout { .. } => {} // stale
            Event::ClientTimeout { attempt, tgen } => self.client_timeout(ctx, attempt, tgen),
            Event::ClientRetry { buyer } => self.client_retry(ctx, buyer),
        }
        loop {
            while let Some(e) = self.effects.pop_front() {
                self.react(ctx, e);
            }
            // after the event, not inside it; at most once, as the cut sets `fault_cut_ns`
            if !self.cut_due(now) {
                break;
            }
            self.cut_faults(ctx);
        }
    }

    fn sim_summary(&self) -> serde_json::Value {
        let h = &self.latency;
        let summary = build_summary(SummaryInput {
            orders: &self.orders,
            buyers: &self.buyers,
            skus: &self.scenario.skus,
            stock: (0..self.scenario.skus.len())
                .map(|i| self.db.stock_view(i))
                .collect(),
            cache_values: (0..self.scenario.skus.len())
                .map(|i| self.cache_value(i))
                .collect(),
            box_ids: &self.topo.box_ids,
            latency: HistSummary {
                count: h.len(),
                p50_ns: h.value_at_quantile(0.50),
                p95_ns: h.value_at_quantile(0.95),
                p99_ns: h.value_at_quantile(0.99),
                max_ns: h.max(),
            },
            truth: &self.truth,
            k8s: self.k8s_summary(),
        });
        serde_json::to_value(summary).expect("the summary serializes")
    }

    fn take_tokens(&mut self) -> Vec<u8> {
        self.truth.tokens.take_packed()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_after_is_honoured_exactly() {
        let planned = 123_000_000;
        assert_eq!(
            retry_delay_ns(
                &Outcome::Throttled {
                    retry_after_ms: 750
                },
                planned
            ),
            750_000_000
        );
        assert_eq!(
            retry_delay_ns(&Outcome::Throttled { retry_after_ms: 0 }, planned),
            planned
        );
    }
}
