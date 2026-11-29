//! The FlashSale model: buyers, load balancers, the checkout request flow (D5) and the event
//! loop. Database semantics live in `postgres.rs`, which reports back through `Effect`s.

use std::collections::VecDeque;

use failcraft_engine_core::rand_core::Rng;
use failcraft_engine_core::{
    Ctx, Model, SampleNs, SimTime, Traceable, Xoshiro256PlusPlus, splitmix64, unit_f64,
};
use failcraft_schema::{
    AbortReason, Arrival, Backoff, FlashSaleParams, LbAlgorithm, Scenario, StockStrategy,
};

use crate::entities::{Attempt, Buyer, Ev, EvKind, Idem, NONE, Order, Outcome};
use crate::postgres::{Db, Effect, End};
use crate::resources::{Gate, Pool, PoolGrant, Servers};
use crate::validate::{Target, Topology};

pub(crate) const MS: u64 = 1_000_000;
/// Unused `Attempt::lb_path` slot.
const NO_HOP: u16 = u16::MAX;

/// The complete event set; Task 6 handles what it needs, Tasks 7–9 the rest.
/// `NextArrival { cursor }` makes buyer `arrivals[cursor]` send its first attempt.
#[derive(Clone, Copy, Debug)]
pub enum Event {
    NextArrival { cursor: u32 },
    Send { attempt: u32 },
    ClientTimeout { attempt: u32 },
    AppDone { attempt: u32, r#gen: u32 },
    StmtDone { txn: u32, seq: u32 },
    WaitTimeout { txn: u32, seq: u32 },
    PoolTimeout { attempt: u32, r#gen: u32 },
    Backoff { attempt: u32, r#gen: u32 },
    ClientRetry { buyer: u32 },
    PaymentDone { attempt: u32 },
    PaymentDeadline { attempt: u32 },
    LateCapture { order: u32 },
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
        };
        splitmix64((kind << 56) ^ (u64::from(id) << 24) ^ u64::from(second))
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
    scenario: Scenario,
    pub(crate) buyers: Vec<Buyer>,
    pub(crate) attempts: Vec<Attempt>,
    pub(crate) orders: Vec<Order>,
    /// `(first_send_ns, buyer)`, sorted: the arrival order and the ranks.
    arrivals: Vec<(u64, u32)>,
    lbs: Vec<Lb>,
    checkouts: Vec<Checkout>,
    /// Every checkout replica, checkouts in topology order.
    replicas: Vec<Replica>,
    /// Postgres `max_connections`, one gate per store.
    gates: Vec<Gate>,
    /// `box/{id}/pay`, one per payment box (Task 8).
    pays: Vec<Xoshiro256PlusPlus>,
    pub(crate) db: Db,
    /// Filled by `postgres.rs`, drained at the end of every `handle`.
    pub(crate) effects: VecDeque<Effect>,
    pub(crate) counts: OutcomeCounts,
    next_ev: u64,
}

impl FlashSale {
    /// Stores the config and reserves the slabs; `init` creates the streams and buyers.
    pub fn new(topo: Topology, p: FlashSaleParams) -> FlashSale {
        let scenario = p.scenario;
        let count = u64::from(scenario.buyers.count);
        let attempts = reserve(count * (u64::from(scenario.buyers.retry.max_attempts) + 1));
        let conns = topo
            .checkouts
            .iter()
            .map(|c| u64::from(c.cfg.replicas) * u64::from(c.cfg.pool_size))
            .sum();
        FlashSale {
            db: Db::new(&scenario.skus, reserve(conns), reserve(count)),
            buyers: Vec::with_capacity(count as usize),
            attempts: Vec::with_capacity(attempts),
            orders: Vec::with_capacity(attempts),
            arrivals: Vec::with_capacity(count as usize),
            lbs: Vec::with_capacity(topo.lbs.len()),
            checkouts: Vec::with_capacity(topo.checkouts.len()),
            replicas: Vec::new(),
            gates: Vec::with_capacity(topo.stores.len()),
            pays: Vec::with_capacity(topo.payments.len()),
            effects: VecDeque::with_capacity(16),
            counts: OutcomeCounts::default(),
            next_ev: 0,
            topo,
            scenario,
        }
    }

    pub fn stock_view(&self, sku: usize) -> StockView {
        self.db.stock_view(sku)
    }

    pub fn outcome_counts(&self) -> OutcomeCounts {
        let unresolved = self.attempts.iter().filter(|a| !a.client_done).count();
        OutcomeCounts {
            unresolved_attempts: unresolved as u64,
            ..self.counts
        }
    }

    pub fn arrival_order(&self) -> &[(u64, u32)] {
        &self.arrivals
    }

    /// Requests forwarded to each replica, indexed by global replica in topology order.
    pub fn replica_requests(&self) -> Vec<u64> {
        self.replicas.iter().map(|r| r.requests).collect()
    }

    /// Gives a domain event the next id. Task 10 moves the counter into `Truth::emit`.
    pub(crate) fn emit(
        &mut self,
        t_ns: u64,
        box_ix: u16,
        buyer: u32,
        attempt: u32,
        kind: EvKind,
    ) -> Ev {
        let id = self.next_ev;
        self.next_ev += 1;
        Ev {
            id,
            t_ns,
            box_ix,
            buyer,
            attempt,
            kind,
        }
    }

    /// (checkout index, store index) of the replica serving attempt `a`.
    pub(crate) fn locate(&self, a: u32) -> (usize, usize) {
        let c = self.replicas[self.attempts[a as usize].replica as usize].checkout;
        (c, self.topo.checkouts[c].store)
    }

    fn next_arrival(&mut self, ctx: &mut Ctx<Event>, cursor: u32) {
        let buyer = self.arrivals[cursor as usize].1;
        let a = self.attempts.len() as u32;
        self.attempts.push(Attempt {
            buyer,
            try_no: 1,
            double_click: false,
            sent_ns: 0,
            replica: 0,
            lb_path: [NO_HOP; 4],
            txn: NONE,
            order: NONE,
            r#gen: 0,
            db_tries: 0,
            opt_tries: 0,
            client_done: false,
            next_waiter: NONE,
        });
        let b = &mut self.buyers[buyer as usize];
        b.tries = 1;
        b.primary = a;
        self.send(ctx, a);
        if let Some(&(t, _)) = self.arrivals.get(cursor as usize + 1) {
            ctx.schedule_at(SimTime(t), Event::NextArrival { cursor: cursor + 1 });
        }
    }

    /// D5 step 1: route through the front, then queue for a checkout thread.
    fn send(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        self.attempts[a as usize].sent_ns = ctx.now().as_ns();
        let g = self.route(a);
        if self.replicas[g].threads.acquire(a) {
            self.thread_granted(ctx, a);
        }
    }

    /// Walks the LB chain from the front to a replica, counting in-flight requests on the way.
    fn route(&mut self, a: u32) -> usize {
        let mut path = [NO_HOP; 4];
        let mut hops = 0;
        let mut target = self.topo.front;
        let g = loop {
            match target {
                Target::Lb(l) => {
                    path[hops] = l as u16; // validation caps chains at 4 LBs
                    hops += 1;
                    self.lbs[l].inflight += 1;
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

    /// D5 step 2.
    fn thread_granted(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        // Task 9: the idempotency hook runs here (pass-through until then).
        self.connect(ctx, a);
    }

    /// Takes a pool connection, then starts the purchase transaction.
    fn connect(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let at = &mut self.attempts[a as usize];
        at.r#gen += 1;
        let (g, buyer, r#gen) = (at.replica as usize, at.buyer, at.r#gen);
        let c = self.replicas[g].checkout;
        let s = self.topo.checkouts[c].store;
        match self.replicas[g].pool.acquire(a, &mut self.gates[s]) {
            PoolGrant::Granted => self.begin_purchase(ctx, a),
            PoolGrant::Queued => {
                // D6: db_timeout_ms bounds the pool wait too
                let timeout = u64::from(self.topo.checkouts[c].cfg.db_timeout_ms) * MS;
                ctx.schedule_in(timeout, Event::PoolTimeout { attempt: a, r#gen });
            }
            PoolGrant::TooManyClients => {
                let (now, pg) = (ctx.now().as_ns(), self.topo.stores[s].0 as u16);
                self.emit(
                    now,
                    pg,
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
    fn pool_timeout(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let g = self.attempts[a as usize].replica as usize;
        if self.replicas[g].pool.remove(a) {
            self.db_error(ctx, a, AbortReason::Timeout);
        }
    }

    /// The purchase error path: count the error, then re-run the purchase with a fresh
    /// connection after the checkout backoff, or answer `Error` once `retry.max_attempts`
    /// tries are spent.
    fn db_error(&mut self, ctx: &mut Ctx<Event>, a: u32, reason: AbortReason) {
        match reason {
            AbortReason::SerializationFailure => self.counts.serialization_failures += 1,
            AbortReason::Timeout => self.counts.db_timeouts += 1,
            AbortReason::TooManyClients => self.counts.too_many_clients += 1,
            _ => {} // the other reasons have their own paths and never come here
        }
        let c = self.locate(a).0;
        let retry = &self.topo.checkouts[c].cfg.retry;
        let at = &mut self.attempts[a as usize];
        at.db_tries += 1;
        if at.db_tries < retry.max_attempts {
            self.counts.checkout_retries += 1;
            let d = backoff_ns(&retry.backoff, at.db_tries, &mut self.checkouts[c].retry);
            let r#gen = at.r#gen;
            ctx.schedule_in(d, Event::Backoff { attempt: a, r#gen });
        } else {
            self.respond(ctx, a, Outcome::Error);
        }
    }

    fn react(&mut self, ctx: &mut Ctx<Event>, e: Effect) {
        match e {
            Effect::App { attempt } => {
                let (c, _) = self.locate(attempt);
                let d = self.topo.checkouts[c]
                    .cfg
                    .app_time
                    .sample_ns(&mut self.checkouts[c].app);
                let r#gen = self.attempts[attempt as usize].r#gen;
                ctx.schedule_in(d, Event::AppDone { attempt, r#gen });
            }
            Effect::Done { attempt, end } => {
                // D5 step 3: the connection goes back to the pool, FIFO.
                let g = self.attempts[attempt as usize].replica as usize;
                if let Some(next) = self.replicas[g].pool.release() {
                    self.begin_purchase(ctx, next);
                }
                match end {
                    End::Committed(o) => self.respond(ctx, attempt, o), // Task 8: pay pending orders first
                    End::Aborted(AbortReason::OptimisticConflict) => {
                        self.optimistic_rerun(ctx, attempt)
                    }
                    End::Aborted(reason) => self.db_error(ctx, attempt, reason),
                }
            }
            Effect::TooManyClients { attempt } => {
                self.db_error(ctx, attempt, AbortReason::TooManyClients)
            }
        }
    }

    /// 0 rows from `UPDATE … WHERE version = v`: re-run the purchase after the checkout backoff,
    /// at most `max_retries` times.
    fn optimistic_rerun(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        self.counts.optimistic_conflicts += 1;
        let (c, s) = self.locate(a);
        let max_retries = match self.topo.stores[s].1.strategy {
            StockStrategy::Optimistic { max_retries } => max_retries,
            _ => 0,
        };
        let at = &mut self.attempts[a as usize];
        if at.opt_tries >= max_retries {
            self.respond(ctx, a, Outcome::Error);
            return;
        }
        at.opt_tries += 1;
        self.counts.checkout_retries += 1;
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

    /// D5 step 4: release the thread (a waiter starts at step 2) and record the outcome.
    fn respond(&mut self, ctx: &mut Ctx<Event>, a: u32, o: Outcome) {
        let at = &self.attempts[a as usize];
        let (g, path) = (at.replica as usize, at.lb_path);
        self.replicas[g].inflight -= 1;
        for l in path.into_iter().take_while(|&l| l != NO_HOP) {
            self.lbs[usize::from(l)].inflight -= 1;
        }
        if let Some(next) = self.replicas[g].threads.release() {
            self.thread_granted(ctx, next);
        }
        let at = &mut self.attempts[a as usize];
        if at.client_done {
            return;
        }
        at.client_done = true;
        match o {
            Outcome::Ok => self.counts.ok += 1,
            Outcome::SoldOut => self.counts.sold_out += 1,
            Outcome::PaymentFailed => self.counts.payment_failed += 1,
            Outcome::LimitExceeded => self.counts.limit_exceeded += 1,
            Outcome::Error => self.counts.error += 1,
        }
        // Task 9: buyer retries and `done`.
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
        for (ix, cfg) in &self.topo.stores {
            let stream = ctx.stream(&key(*ix, "db"));
            self.db.open_store(cfg.cpu_cores, stream, per_store);
            self.gates.push(Gate::new(cfg.max_connections));
        }
        for (ix, _) in &self.topo.payments {
            self.pays.push(ctx.stream(&key(*ix, "pay")));
        }

        // D1 + D2: draws depend only on seed and scenario (common random numbers).
        let b = &self.scenario.buyers;
        let mut arrivals = ctx.stream("arrivals");
        for i in 0..b.count {
            let arrive = arrival_ns(&b.arrival, i, unit_f64(&mut arrivals));
            let mut stream = ctx.stream(&format!("buyer/{i}"));
            let think = b.think_time.sample_ns(&mut stream);
            let double_click = unit_f64(&mut stream) < b.double_click_prob;
            let dc_delay_ns = b.double_click_delay.sample_ns(&mut stream);
            self.arrivals.push((arrive.saturating_add(think), i));
            self.buyers.push(Buyer {
                rank: 0,
                stream,
                double_click,
                dc_delay_ns,
                tries: 0,
                primary: NONE,
                done: false,
                first_order: NONE,
                idem: Idem::Free,
            });
        }
        self.arrivals.sort_unstable();
        for (rank, &(_, i)) in self.arrivals.iter().enumerate() {
            self.buyers[i as usize].rank = rank as u32;
        }
        // Task 11: register the metric handles here.
        if let Some(&(t, _)) = self.arrivals.first() {
            ctx.schedule_at(SimTime(t), Event::NextArrival { cursor: 0 });
        }
    }

    fn handle(&mut self, ctx: &mut Ctx<Event>, event: Event) {
        match event {
            Event::NextArrival { cursor } => self.next_arrival(ctx, cursor),
            Event::Send { attempt } => self.send(ctx, attempt),
            Event::AppDone { attempt, r#gen } if r#gen == self.attempts[attempt as usize].r#gen => {
                self.resume(ctx, attempt)
            }
            Event::Backoff { attempt, r#gen } if r#gen == self.attempts[attempt as usize].r#gen => {
                self.connect(ctx, attempt)
            }
            Event::PoolTimeout { attempt, r#gen }
                if r#gen == self.attempts[attempt as usize].r#gen =>
            {
                self.pool_timeout(ctx, attempt)
            }
            Event::StmtDone { txn, seq } => self.stmt_done(ctx, txn, seq),
            Event::WaitTimeout { txn, seq } => self.wait_timeout(ctx, txn, seq),
            Event::AppDone { .. } | Event::Backoff { .. } | Event::PoolTimeout { .. } => {} // stale
            Event::ClientTimeout { .. }
            | Event::ClientRetry { .. }
            | Event::PaymentDone { .. }
            | Event::PaymentDeadline { .. }
            | Event::LateCapture { .. } => {} // Tasks 8–9
        }
        while let Some(e) = self.effects.pop_front() {
            self.react(ctx, e);
        }
    }

    fn sim_summary(&self) -> serde_json::Value {
        serde_json::Value::Null // Task 10
    }
}
