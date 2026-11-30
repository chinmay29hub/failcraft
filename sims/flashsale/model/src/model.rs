//! The FlashSale model: buyers, load balancers, the checkout request flow (D5) and the event
//! loop. Database semantics live in `sql/`, which reports back through `Effect`s.

use std::collections::VecDeque;

use failcraft_engine_core::rand_core::Rng;
use failcraft_engine_core::{
    Ctx, Model, RngStreams, SampleNs, SimTime, Traceable, Xoshiro256PlusPlus, splitmix64, unit_f64,
};
use failcraft_schema::{
    AbortReason, Arrival, Backoff, FlashSaleParams, GcPause, HistSummary, LbAlgorithm,
    RejectReason, Replication, Scenario, Seed, StockCheck, StockStrategy,
};
use hdrhistogram::Histogram;

use crate::entities::{Attempt, Buyer, EvKind, Idem, NONE, Order, OrderStatus, Outcome, TxnKind};
use crate::kv::Kv;
use crate::metrics::{self, Handles};
use crate::pooler::Pooler;
use crate::replica::Replicas;
use crate::resources::{Gate, Pool, PoolGrant, Servers};
use crate::sql::{Db, Effect, End, times};
use crate::truth::{SummaryInput, Truth, build_summary};
use crate::validate::{StoreCfg, Target, Topology};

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
}

/// `(variant index, entity id, seq or gen)`, so swapping which entity wins changes the hash.
impl Traceable for Event {
    fn trace_key(&self) -> u64 {
        let (kind, id, second): (u64, u32, u32) = match *self {
            Event::NextArrival { cursor } => (0, cursor, 0),
            Event::Send { attempt } => (1, attempt, 0),
            Event::ClientTimeout { attempt } => (2, attempt, 0),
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

/// Payment-side counters and the orders' states. `captured` counts every capture the provider
/// made, late ones included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PaymentView {
    pub captured: u64,
    pub failed: u64,
    pub timed_out: u64,
    pub late_captures: u64,
    pub orders_pending: u64,
    pub orders_confirmed: u64,
    pub orders_cancelled: u64,
}

/// Client-side per-attempt outcomes plus DB counters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutcomeCounts {
    pub ok: u64,
    pub sold_out: u64,
    pub payment_failed: u64,
    pub limit_exceeded: u64,
    pub error: u64,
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
}

/// `min(cap, base · 2^(retry_no − 1))` ms for exponential and full-jitter backoff; `retry_no`
/// is 1-based. Only full jitter draws from `rng`.
pub fn backoff_ns(b: &Backoff, retry_no: u32, rng: &mut impl Rng) -> u64 {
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
    }
}

/// D1: arrival time of buyer `i` from its uniform draw `u`, floored to whole ns.
fn arrival_ns(a: &Arrival, i: u32, u: f64) -> u64 {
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
            let retry_backoff_ns = (1..b.retry.max_attempts)
                .map(|n| backoff_ns(&b.retry.backoff, n, &mut stream))
                .collect();
            PlannedBuyer {
                buyer: i,
                rank: 0,
                arrive_ns,
                send_ns: arrive_ns.saturating_add(think),
                double_click,
                double_click_delay_ns,
                retry_backoff_ns,
            }
        })
        .collect();
    let mut order: Vec<(u64, u32)> = plans.iter().map(|p| (p.send_ns, p.buyer)).collect();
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

struct Lb {
    rr: usize,
    inflight: u32,
    /// `box/{id}/lb`: p2c draws.
    stream: Xoshiro256PlusPlus,
}

struct Checkout {
    first_replica: usize,
    /// Round-robin over the replicas when this checkout is the front.
    rr: u32,
    app: Xoshiro256PlusPlus,
    retry: Xoshiro256PlusPlus,
    /// D11: `box/{id}/stock_check`, the pre-check's `stmt_time` samples (with a pre-check only).
    check: Option<Xoshiro256PlusPlus>,
    /// D22: `box/{id}/gc`, the GC pause draws (with `gc_pause: pauses` only).
    gc: Option<Xoshiro256PlusPlus>,
}

struct Replica {
    checkout: usize,
    threads: Servers,
    pool: Pool,
    inflight: u32,
    requests: u64,
}

pub struct FlashSale {
    pub(crate) topo: Topology,
    pub(crate) scenario: Scenario,
    /// For `buyer_schedule` in `init`.
    seed: Seed,
    pub(crate) buyers: Vec<Buyer>,
    pub(crate) attempts: Vec<Attempt>,
    pub(crate) orders: Vec<Order>,
    /// `(first_send_ns, buyer)`, sorted: the arrival order and the ranks.
    arrivals: Vec<(u64, u32)>,
    lbs: Vec<Lb>,
    checkouts: Vec<Checkout>,
    /// Every checkout replica, checkouts in topology order.
    replicas: Vec<Replica>,
    /// The SQL store's `max_connections`, one gate per store.
    pub(crate) gates: Vec<Gate>,
    /// D10: one per `topo.poolers`.
    pub(crate) poolers: Vec<Pooler>,
    /// D11: per store, its read replicas (`None` without replication).
    pub(crate) read_replicas: Vec<Option<Replicas>>,
    /// D12/D13: per store, the command server of a `cache_kv` (`None` for the others).
    pub(crate) kvs: Vec<Option<Kv>>,
    /// `box/{id}/pay`, one per payment box (Task 8).
    pays: Vec<Xoshiro256PlusPlus>,
    pub(crate) db: Db,
    /// Filled by `sql/`, drained at the end of every `handle`.
    pub(crate) effects: VecDeque<Effect>,
    pub(crate) counts: OutcomeCounts,
    /// The payment counters; the `orders_*` fields are filled by `payment_view`.
    pay: PaymentView,
    /// Event ids and the checks' evidence.
    pub(crate) truth: Truth,
    /// Every client-observed attempt latency; a client timeout records `timeout_ms`.
    latency: Histogram<u64>,
    /// Registered in `init`.
    h: Option<Handles>,
}

impl FlashSale {
    /// Stores the config and reserves the slabs; `init` creates the streams and buyers.
    pub fn new(topo: Topology, p: FlashSaleParams, seed: Seed) -> FlashSale {
        let scenario = p.scenario;
        let count = u64::from(scenario.buyers.count);
        let attempts = reserve(count * (u64::from(scenario.buyers.retry.max_attempts) + 1));
        // a client never waits longer than its timeout, so recording never resizes
        let timeout_ns = u64::from(scenario.buyers.timeout_ms) * MS;
        let latency =
            Histogram::new_with_bounds(1, timeout_ns.max(2), 3).expect("bounds are valid");
        let conns = topo
            .checkouts
            .iter()
            .map(|c| u64::from(c.cfg.replicas) * u64::from(c.cfg.pool_size))
            .sum();
        FlashSale {
            db: Db::new(
                &scenario.skus,
                topo.stores[topo.stock_store].cfg.strategy(),
                reserve(conns),
                reserve(count),
            ),
            buyers: Vec::with_capacity(count as usize),
            attempts: Vec::with_capacity(attempts),
            orders: Vec::with_capacity(attempts),
            arrivals: Vec::with_capacity(count as usize),
            lbs: Vec::with_capacity(topo.lbs.len()),
            checkouts: Vec::with_capacity(topo.checkouts.len()),
            replicas: Vec::new(),
            gates: Vec::with_capacity(topo.stores.len()),
            poolers: Vec::with_capacity(topo.poolers.len()),
            read_replicas: Vec::with_capacity(topo.stores.len()),
            kvs: Vec::with_capacity(topo.stores.len()),
            pays: Vec::with_capacity(topo.payments.len()),
            effects: VecDeque::with_capacity(16),
            counts: OutcomeCounts::default(),
            pay: PaymentView::default(),
            truth: Truth::new(count),
            latency,
            h: None,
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
    fn checkout_queue_gauge(&mut self, ctx: &mut Ctx<Event>, c: usize) {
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

    /// (checkout index, store index) of the replica serving attempt `a`.
    pub(crate) fn locate(&self, a: u32) -> (usize, usize) {
        let c = self.replicas[self.attempts[a as usize].replica as usize].checkout;
        (c, self.topo.checkouts[c].store)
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
            ctx.schedule_in(delay, Event::Send { attempt: dc });
        }
        if let Some(&(t, _)) = self.arrivals.get(cursor as usize + 1) {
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
    fn client_timeout(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let at = &mut self.attempts[a as usize];
        if at.client_done {
            return;
        }
        at.client_done = true;
        let buyer = at.buyer;
        self.counts.client_timeout += 1;
        let timeout_ns = u64::from(self.scenario.buyers.timeout_ms) * MS;
        self.latency.saturating_record(timeout_ns); // censored
        let h = self.hd();
        let (timeout, latency) = (h.buyers[metrics::TIMEOUT], h.buyer_latency);
        ctx.metrics.inc(timeout, 1);
        ctx.metrics.observe_ns(latency, timeout_ns);
        let (now, buyers_box) = (ctx.now().as_ns(), self.topo.buyers as u16);
        let kind = EvKind::Rejected(RejectReason::ClientTimeout);
        self.truth.emit(now, buyers_box, buyer, a, kind);
        self.next_try(ctx, a, true);
    }

    /// D7: after a client-side result of the primary attempt, retry it (`retryable` and tries
    /// left) or end the buyer. A double-click attempt is a one-shot and never gets here.
    fn next_try(&mut self, ctx: &mut Ctx<Event>, a: u32, retryable: bool) {
        let buyer = self.attempts[a as usize].buyer;
        let retry_counter = self.hd().buyer_retries;
        let b = &mut self.buyers[buyer as usize];
        if b.primary != a {
            return;
        }
        if retryable && b.tries < self.scenario.buyers.retry.max_attempts {
            self.counts.buyer_retries += 1;
            ctx.metrics.inc(retry_counter, 1);
            let d = b.retry_backoff_ns[(b.tries - 1) as usize];
            ctx.schedule_in(d, Event::ClientRetry { buyer });
        }
    }

    fn new_attempt(&mut self, buyer: u32) -> u32 {
        let a = self.attempts.len() as u32;
        self.attempts.push(Attempt {
            buyer,
            sent_ns: 0,
            replica: 0,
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
        });
        a
    }

    /// D5 step 1: route through the front, then queue for a checkout thread. The client waits
    /// `timeout_ms` for the answer.
    fn send(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        self.attempts[a as usize].sent_ns = ctx.now().as_ns();
        let timeout = u64::from(self.scenario.buyers.timeout_ms) * MS;
        ctx.schedule_in(timeout, Event::ClientTimeout { attempt: a });
        let g = self.route(ctx, a);
        let granted = self.replicas[g].threads.acquire(a);
        let c = self.replicas[g].checkout;
        self.checkout_queue_gauge(ctx, c);
        if granted {
            self.thread_granted(ctx, a);
        }
    }

    /// Walks the LB chain from the front to a replica, counting in-flight requests on the way.
    fn route(&mut self, ctx: &mut Ctx<Event>, a: u32) -> usize {
        let mut path = [NO_HOP; 4];
        let mut hops = 0;
        let mut target = self.topo.front;
        let g = loop {
            match target {
                Target::Lb(l) => {
                    path[hops] = l as u16; // validation caps chains at 4 LBs
                    hops += 1;
                    self.lbs[l].inflight += 1;
                    ctx.metrics.inc(self.hd().lb_forwarded[l], 1);
                    let j = self.pick(l);
                    target = self.topo.lbs[l].targets[j];
                }
                Target::Replica { checkout, replica } => {
                    let co = &mut self.checkouts[checkout];
                    let replica = if hops == 0 {
                        // a checkout front round-robins its own replicas
                        let r = co.rr;
                        co.rr = (r + 1) % self.topo.checkouts[checkout].cfg.replicas;
                        r
                    } else {
                        replica
                    };
                    break co.first_replica + replica as usize;
                }
            }
        };
        let r = &mut self.replicas[g];
        r.inflight += 1;
        r.requests += 1;
        let at = &mut self.attempts[a as usize];
        at.replica = g as u32;
        at.lb_path = path;
        g
    }

    /// Target index chosen by LB `l`.
    fn pick(&mut self, l: usize) -> usize {
        let lb = &self.topo.lbs[l];
        let n = lb.targets.len();
        match lb.algorithm {
            LbAlgorithm::RoundRobin => {
                let j = self.lbs[l].rr;
                self.lbs[l].rr = (j + 1) % n;
                j
            }
            // min_by_key keeps the first minimum: ties go to the lowest index
            LbAlgorithm::LeastConn => (0..n)
                .min_by_key(|&j| self.inflight(lb.targets[j]))
                .unwrap_or(0),
            LbAlgorithm::P2c if n == 1 => 0,
            LbAlgorithm::P2c => {
                let rng = &mut self.lbs[l].stream;
                let x = (rng.next_u64() % n as u64) as usize;
                let y = (rng.next_u64() % n as u64) as usize;
                let (lo, hi) = (x.min(y), x.max(y));
                if self.inflight(lb.targets[hi]) < self.inflight(lb.targets[lo]) {
                    hi
                } else {
                    lo
                }
            }
        }
    }

    fn inflight(&self, t: Target) -> u32 {
        match t {
            Target::Lb(l) => self.lbs[l].inflight,
            Target::Replica { checkout, replica } => {
                self.replicas[self.checkouts[checkout].first_replica + replica as usize].inflight
            }
        }
    }

    /// D5 step 2, the idempotency hook (D8), keyed on the buyer: a finished key answers at
    /// once, an in-flight one parks the attempt on its thread, a free one is taken.
    fn thread_granted(&mut self, ctx: &mut Ctx<Event>, a: u32) {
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
        if self.topo.checkouts[self.locate(a).0].cfg.stock_check == StockCheck::None {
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

    /// Takes a pool connection, then starts the attempt's current transaction (`phase`). Behind
    /// a pooler (D10) the connection opens through its `max_client_conn` gate.
    fn connect(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let at = &mut self.attempts[a as usize];
        at.r#gen += 1;
        let (g, buyer, r#gen) = (at.replica as usize, at.buyer, at.r#gen);
        let c = self.replicas[g].checkout;
        let s = self.topo.checkouts[c].store;
        let pooler = self.topo.checkouts[c].pooler;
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
                self.effects
                    .push_back(Effect::TooManyClients { attempt: a });
            }
        }
    }

    /// The pool wait ran out: leave the queue and take the error path, unless already granted.
    /// Behind a pooler the wait may be the txn's, for a server connection (D10).
    fn pool_timeout(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let g = self.attempts[a as usize].replica as usize;
        if self.replicas[g].pool.remove(a) {
            self.db_error(ctx, a, AbortReason::Timeout);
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
            // D12: retried exactly like 40001
            AbortReason::Fencing => metrics::FENCING,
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
        let (error, retries) = (h.errors[code], h.retries);
        ctx.metrics.inc(error, 1);
        let retry = &self.topo.checkouts[c].cfg.retry;
        let at = &mut self.attempts[a as usize];
        at.db_tries += 1;
        if at.phase != TxnKind::Purchase || at.db_tries < retry.max_attempts {
            self.counts.checkout_retries += 1;
            ctx.metrics.inc(retries, 1);
            let mut d = backoff_ns(&retry.backoff, at.db_tries, &mut self.checkouts[c].retry);
            if reason == AbortReason::TooManyClients {
                // ponytail: a refused connect costs ≥ 1 ms, so uncapped compensation retries
                // cannot spin at one instant; model the real connect round trip if it matters.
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
    pub(crate) fn retry_backoff_ns(&mut self, c: usize, n: u32) -> u64 {
        let b = &self.topo.checkouts[c].cfg.retry.backoff;
        backoff_ns(b, n, &mut self.checkouts[c].retry)
    }

    fn react(&mut self, ctx: &mut Ctx<Event>, e: Effect) {
        match e {
            Effect::App { attempt } => {
                let (c, _) = self.locate(attempt);
                let d = self.topo.checkouts[c]
                    .cfg
                    .app_time
                    .sample_ns(&mut self.checkouts[c].app)
                    + self.gc_pause_ns(c);
                let r#gen = self.attempts[attempt as usize].r#gen;
                ctx.schedule_in(d, Event::AppDone { attempt, r#gen });
            }
            Effect::Done { attempt, end } => {
                // D5 step 3: the connection goes back to the pool, FIFO.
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
            Effect::TooManyClients { attempt } => {
                self.db_error(ctx, attempt, AbortReason::TooManyClients)
            }
            Effect::Replay { attempt, outcome } => self.respond(ctx, attempt, outcome),
            Effect::KvReply { attempt, reply } => self.kv_reply(ctx, attempt, reply),
        }
    }

    /// A transaction committed. A purchase that left a pending order goes on to payment
    /// (D5 step 6); everything else answers the client.
    fn committed(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
        let at = &self.attempts[a as usize];
        if at.phase == TxnKind::Purchase
            && at.order != NONE
            && self.orders[at.order as usize].needs_payment
        {
            self.start_payment(ctx, a);
        } else {
            self.respond(ctx, a, o);
        }
    }

    /// The payment call: the draws come from the payment box's stream, failure first (D4).
    /// A reply later than the deadline is a timeout, and a successful one still captures.
    fn start_payment(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let c = self.locate(a).0;
        let p = self.topo.checkouts[c]
            .payment
            .expect("pending orders need a payment link");
        let cfg = &self.topo.payments[p].1;
        let rng = &mut self.pays[p];
        let failed = unit_f64(rng) < cfg.fail_prob;
        let latency = cfg.latency.sample_ns(rng);
        let deadline = u64::from(cfg.timeout_ms.min(self.scenario.payment_window_ms)) * MS;
        let at = &mut self.attempts[a as usize];
        at.pay_failed = failed;
        if latency <= deadline {
            ctx.schedule_in(latency, Event::PaymentDone { attempt: a });
        } else {
            ctx.schedule_in(deadline, Event::PaymentDeadline { attempt: a });
            if !failed {
                ctx.schedule_in(latency, Event::LateCapture { order: at.order });
            }
        }
    }

    /// Index (into `topo.payments`) of the payment box of the checkout serving attempt `a`.
    fn pay_ix(&self, a: u32) -> usize {
        let c = self.locate(a).0;
        self.topo.checkouts[c]
            .payment
            .expect("pending orders need a payment link")
    }

    fn pay_box(&self, a: u32) -> u16 {
        self.topo.payments[self.pay_ix(a)].0 as u16
    }

    /// Records a capture on the order (the "capture with no order" evidence when it is late).
    fn capture(&mut self, ctx: &mut Ctx<Event>, a: u32, order: u32) {
        let now = ctx.now().as_ns();
        let buyer = self.attempts[a as usize].buyer;
        let ev = self
            .truth
            .emit(now, self.pay_box(a), buyer, a, EvKind::PaymentCaptured);
        let o = &mut self.orders[order as usize];
        o.capture_ev.get_or_insert(ev); // the first capture is the evidence
        o.captures += 1;
        self.pay.captured += 1;
        let p = self.pay_ix(a);
        ctx.metrics.inc(self.hd().payments[p][metrics::CAPTURED], 1);
    }

    /// Re-acquires a connection for the compensating transaction `phase`.
    fn compensate(&mut self, ctx: &mut Ctx<Event>, a: u32, phase: TxnKind) {
        let at = &mut self.attempts[a as usize];
        at.phase = phase;
        at.db_tries = 0;
        at.opt_tries = 0;
        self.connect(ctx, a);
    }

    fn payment_done(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let now = ctx.now().as_ns();
        let at = &self.attempts[a as usize];
        let (order, buyer) = (at.order, at.buyer);
        if at.pay_failed {
            self.pay.failed += 1;
            let p = self.pay_ix(a);
            ctx.metrics.inc(self.hd().payments[p][metrics::FAILED], 1);
            self.truth
                .emit(now, self.pay_box(a), buyer, a, EvKind::PaymentFailed);
            self.compensate(ctx, a, TxnKind::Restore);
        } else {
            self.capture(ctx, a, order);
            self.compensate(ctx, a, TxnKind::Confirm);
        }
    }

    fn payment_deadline(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let at = &self.attempts[a as usize];
        let (c, buyer) = (self.locate(a).0, at.buyer);
        self.pay.timed_out += 1;
        let p = self.pay_ix(a);
        ctx.metrics
            .inc(self.hd().payments[p][metrics::PAY_TIMEOUT], 1);
        let (now, co) = (ctx.now().as_ns(), self.topo.checkouts[c].box_ix as u16);
        self.truth.emit(
            now,
            co,
            buyer,
            a,
            EvKind::Abort(AbortReason::PaymentTimeout),
        );
        self.compensate(ctx, a, TxnKind::Restore);
    }

    /// The provider captured after the checkout gave up: the order is cancelled or being
    /// cancelled, so this money has no order.
    fn late_capture(&mut self, ctx: &mut Ctx<Event>, order: u32) {
        self.pay.late_captures += 1;
        let a = self.orders[order as usize].created_ev.attempt;
        self.capture(ctx, a, order);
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
            &mut self.checkouts[c].retry,
        );
        ctx.schedule_in(
            d,
            Event::Backoff {
                attempt: a,
                r#gen: at.r#gen,
            },
        );
    }

    /// D5 step 4: release the thread (a waiter starts at step 2) and record the outcome. The
    /// key owner settles its key first (D8), then its waiters get the same answer, FIFO.
    fn respond(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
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
        for l in path.into_iter().take_while(|&l| l != NO_HOP) {
            self.lbs[usize::from(l)].inflight -= 1;
        }
        let next = self.replicas[g].threads.release();
        let c = self.replicas[g].checkout;
        self.checkout_queue_gauge(ctx, c);
        ctx.metrics
            .inc(self.hd().checkouts[c].requests[metrics::outcome_ix(o)], 1);
        if let Some(next) = next {
            self.thread_granted(ctx, next);
        }
        self.client_result(ctx, a, o);
        while waiter != NONE {
            let next = self.attempts[waiter as usize].next_waiter;
            self.respond(ctx, waiter, o); // a waiter owns no key: no deeper recursion
            waiter = next;
        }
    }

    /// The answer reaches the client, unless it already gave up: a late response only
    /// updated server-side state.
    fn client_result(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
        let at = &mut self.attempts[a as usize];
        if at.client_done {
            return;
        }
        at.client_done = true;
        let waited = ctx.now().as_ns() - at.sent_ns;
        self.truth.respond(
            ctx.now().as_ns(),
            self.topo.buyers as u16,
            at.buyer,
            a,
            o.into(),
        );
        self.latency.saturating_record(waited);
        match o {
            Outcome::Ok => self.counts.ok += 1,
            Outcome::SoldOut => self.counts.sold_out += 1,
            Outcome::PaymentFailed => self.counts.payment_failed += 1,
            Outcome::LimitExceeded => self.counts.limit_exceeded += 1,
            Outcome::Error => self.counts.error += 1,
        }
        let h = self.hd();
        let (outcome, latency) = (h.buyers[metrics::outcome_ix(o)], h.buyer_latency);
        ctx.metrics.inc(outcome, 1);
        ctx.metrics.observe_ns(latency, waited);
        self.next_try(ctx, a, o == Outcome::Error);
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
            let waiters = reserve(per_replica.min(u64::from(co.cfg.threads_per_replica)));
            for _ in 0..co.cfg.replicas {
                self.replicas.push(Replica {
                    checkout: c,
                    threads: Servers::new(co.cfg.threads_per_replica, reserve(per_replica)),
                    pool: Pool::new(co.cfg.pool_size, waiters),
                    inflight: 0,
                    requests: 0,
                });
            }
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
            let replicas = match store.cfg.replication() {
                Replication::Async { replicas, .. } => Some(Replicas::new(
                    &self.db.stock,
                    (0..*replicas)
                        .map(|r| ctx.stream(&key(store.box_ix, &format!("replica/{r}"))))
                        .collect(),
                )),
                Replication::None {} => None,
            };
            self.read_replicas.push(replicas);
            let kv = matches!(store.cfg, StoreCfg::CacheKv(_)).then(|| {
                let stock: Vec<i64> = self.scenario.skus.iter().map(|s| s.stock as i64).collect();
                Kv::new(&stock, ctx.stream(&key(store.box_ix, "kv")), per_store)
            });
            self.kvs.push(kv);
        }
        for p in &self.topo.poolers {
            let c = &p.cfg;
            let pin = ctx.stream(&key(p.box_ix, "pin"));
            let pooler = Pooler::new(c.max_client_conn, c.pool_size, c.mode, pin, per_store);
            self.poolers.push(pooler);
        }
        for (ix, _) in &self.topo.payments {
            self.pays.push(ctx.stream(&key(*ix, "pay")));
        }

        // D1 + D2 through PD1: the same buyers in every design (common random numbers).
        let plans = buyer_schedule(&self.scenario, self.seed);
        self.arrivals.resize(plans.len(), (0, 0));
        for p in plans {
            self.arrivals[p.rank as usize] = (p.send_ns, p.buyer);
            self.buyers.push(Buyer {
                rank: p.rank,
                retry_backoff_ns: p.retry_backoff_ns,
                double_click: p.double_click,
                dc_delay_ns: p.double_click_delay_ns,
                tries: 0,
                primary: NONE,
                first_order: NONE,
                idem: Idem::Free,
            });
        }
        let sku_ids: Vec<_> = self.scenario.skus.iter().map(|s| s.id.clone()).collect();
        self.h = Some(Handles::register(&mut ctx.metrics, &self.topo, &sku_ids));
        for sku in 0..sku_ids.len() {
            self.sku_gauges(ctx, sku);
        }
        if let Some(&(t, _)) = self.arrivals.first() {
            ctx.schedule_at(SimTime(t), Event::NextArrival { cursor: 0 });
        }
    }

    fn handle(&mut self, ctx: &mut Ctx<Event>, event: Event) {
        match event {
            Event::NextArrival { cursor } => self.next_arrival(ctx, cursor),
            Event::Send { attempt } => self.send(ctx, attempt),
            Event::AppDone { attempt, r#gen } if r#gen == self.attempts[attempt as usize].r#gen => {
                if self.attempts[attempt as usize].txn == NONE {
                    self.stock_check_read(ctx, attempt) // D11: the pre-check's hold is over
                } else {
                    self.resume(ctx, attempt)
                }
            }
            Event::Backoff { attempt, r#gen } if r#gen == self.attempts[attempt as usize].r#gen => {
                self.connect(ctx, attempt)
            }
            Event::PoolTimeout { attempt, r#gen }
                if r#gen == self.attempts[attempt as usize].r#gen =>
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
            Event::AppDone { .. } | Event::Backoff { .. } | Event::PoolTimeout { .. } => {} // stale
            Event::ClientTimeout { attempt } => self.client_timeout(ctx, attempt),
            Event::ClientRetry { buyer } => self.client_retry(ctx, buyer),
        }
        while let Some(e) = self.effects.pop_front() {
            self.react(ctx, e);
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
            box_ids: &self.topo.box_ids,
            latency: HistSummary {
                count: h.len(),
                p50_ns: h.value_at_quantile(0.50),
                p95_ns: h.value_at_quantile(0.95),
                p99_ns: h.value_at_quantile(0.99),
                max_ns: h.max(),
            },
            truth: &self.truth,
        });
        serde_json::to_value(summary).expect("the summary serializes")
    }

    fn take_tokens(&mut self) -> Vec<u8> {
        self.truth.tokens.take_packed()
    }
}
