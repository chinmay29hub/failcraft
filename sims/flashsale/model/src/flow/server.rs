//! The server side as flows (F6, F7): load-balancer shares, one replica's thread station, pool
//! station and gate per checkout, and the stock store's CPU and row-lock stations. Stations run
//! in topological order inside a tick; the path times they feed back (`h̄`, the CPU and lock
//! waits, the success share) lag one tick. A request's client outcome is recorded when a thread
//! starts it (F5), from this tick's fates; the stock decisions happen at lock outflow. An order
//! with a payment link calls the provider (F9) and then runs its confirm or restore through the
//! pool (and, for a restore, the row lock) like any other transaction.

use failcraft_engine_core::{CounterId, HistId, Metrics};
use failcraft_engine_flow::dist::{PROBES, mean_s, norm_cdf, probe_u, quantile_s, scv};
use failcraft_engine_flow::series::{Carry, Chunk, DelayLine, Fifo, split_count};
use failcraft_engine_flow::station::{Service, Station, Wait};
use std::collections::{BTreeMap, VecDeque};

use failcraft_schema::{
    Backoff, ChaosFault, ChaosTarget, Dist, GcPause, K8sSummary, LbAlgorithm, OnEmpty,
    PerUserLimitCheck, Replication, Scenario, StockCheck, StockStrategy,
};

use super::async_sql::{self, Status, Timing, Transaction};
use super::client::{self, AttemptClock, BotVisit, Client, DrawVisit, MAX_TRIES, Sends};
use super::edge::RoomTickets;
use super::faults::{Effect, Timeline};
use super::k8s::K8sFlow;
use super::kv::{KV_CLASSES, KvLock, KvStock};
use super::payment::{self, PaymentStage};
use super::queue::{
    AsyncTickDelta, QueueWorkerFlow, ReconciledPayment, ReconcilerFlow, RelayFlow,
    normalize_order_mass,
};
use super::race::{self, Race};

/// Steps a tick's decisions on bucketed stock are walked in.
const BUCKET_STEPS: usize = 200;
use super::sql;
use crate::entities::{Outcome, TxnKind};
use crate::metrics::{
    CAPTURED, CAS_TIMEOUT, CheckoutHandles, DB_TIMEOUT, DEADLOCK, ERROR_CODE_COUNT, FAILED,
    FENCING, Handles, OVERFLOW, PAY_ERROR, PAY_TIMEOUT, PENDING, RATE_LIMITED, RECON_CANCEL,
    RECON_REFUND, RECON_STOCK, REFUNDED, REPLAY, SERIALIZATION, THROTTLED, TOO_MANY_CLIENTS,
    UNAVAILABLE, UNIQUE_VIOLATION, UNKNOWN, checkout_outcome_ix, outcome_ix,
};
use crate::sql::programs::{Step, order_only, program_of, program_of_direct};
use crate::sql::{
    deadlock_check_ns, hot_row_gate, item_wcu, lock_wait_timeout_ms, lwt, nodes, rules, times,
    tso_time,
};
use crate::validate::{StoreCfg, Target, Topology};

/// Probe stages (F3) of the hold: the client uses 0–2.
const POOL: usize = 3;
const APP: usize = 4;
const LOCK: usize = 5;

/// Thread-queue classes: full try `a` (`0..MAX_TRIES`), double clicks, bots, and orphans (mass whose
/// client already timed out; the server still works on it, P2a D3). Each class has a late and
/// an early component, so a chunk's components partition its mass.
const DC: usize = MAX_TRIES;
const BOT: usize = MAX_TRIES + 1;
const ORPHAN: usize = MAX_TRIES + 2;
const BOT_ORPHAN: usize = MAX_TRIES + 3;
const CLASSES: usize = MAX_TRIES + 4;
pub(super) const N: usize = 2 * CLASSES;

const OUTCOMES: [Outcome; 6] = [
    Outcome::Ok,
    Outcome::SoldOut,
    Outcome::PaymentFailed,
    Outcome::LimitExceeded,
    Outcome::Error,
    Outcome::Pending,
];

/// One path's client answers per probe: `(outcome, weight, latency s)`; a probe's weights sum
/// to 1. Fixed capacity, so a tick allocates nothing.
#[derive(Clone, Copy)]
struct Answers {
    n: usize,
    e: [(Outcome, f64, f64); 5 * PROBES],
}

impl Answers {
    fn new() -> Answers {
        Answers {
            n: 0,
            e: [(Outcome::Ok, 0.0, 0.0); 5 * PROBES],
        }
    }

    /// One answer `o` per probe latency.
    fn of(o: Outcome, lat: &[f64; PROBES]) -> Answers {
        let mut a = Answers::new();
        for &l in lat {
            a.push(o, 1.0, l);
        }
        a
    }

    fn push(&mut self, o: Outcome, w: f64, l: f64) {
        self.e[self.n] = (o, w, l);
        self.n += 1;
    }

    fn all(&self) -> &[(Outcome, f64, f64)] {
        &self.e[..self.n]
    }

    /// The share of the mass answered after `t_s`.
    fn late(&self, t_s: f64) -> f64 {
        self.all()
            .iter()
            .filter(|e| e.2 > t_s)
            .map(|e| e.1)
            .sum::<f64>()
            / PROBES as f64
    }

    /// The share of the mass answered `o`.
    fn share(&self, o: Outcome) -> f64 {
        self.all()
            .iter()
            .filter(|e| e.0 == o)
            .map(|e| e.1)
            .sum::<f64>()
            / PROBES as f64
    }
}

/// The settled flow state the estimated checks read (F11). SKU 0 only (one stock row, P2a).
#[derive(Clone, Debug, Default)]
pub struct FlowFacts {
    pub initial: u64,
    pub per_user_limit: Option<u32>,
    pub created: f64,
    pub confirmed: f64,
    pub restored: f64,
    pub row: f64,
    pub truth: f64,
    pub false_sold_out: f64,
    pub duplicates: f64,
    pub over_limit: f64,
    pub late_captures: f64,
    pub cache_value: Option<f64>,
    /// Writes an Aerospike AP partition lost when it healed (the exact `lost_updates`).
    pub lost_updates: f64,
}

/// What a statement, a commit and the app step cost, plus the CPU run-queue wait each statement
/// and commit pays first.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PgCost {
    pub stmt: Service,
    pub commit: Service,
    pub raft: Option<Service>,
    pub app: Service,
    pub cpu_wait_s: f64,
    pub shared_plain_reads: bool,
    pub tso_s: f64,
    pub probes: u32,
    pub kv_cmd_s: f64,
    pub kv_script_s: f64,
}

fn scv_of(mean: f64, m2: f64) -> f64 {
    let d = mean * mean;
    if d > 0.0 && m2.is_finite() {
        (m2 / d - 1.0).max(0.0)
    } else {
        0.0
    }
}

pub(super) fn var(s: Service) -> f64 {
    s.scv * s.mean_s * s.mean_s
}

pub(super) fn service(d: &Dist) -> Service {
    Service {
        mean_s: mean_s(d),
        scv: scv(d),
    }
}

/// One walk of a transaction program.
#[derive(Clone, Copy, Debug, Default)]
struct Path {
    /// Time on the connection, lock wait excluded: statements and commit (each with the CPU
    /// wait) and the app step.
    mean: f64,
    /// App steps (0 or 1); the app stage gets its own probes.
    apps: f64,
    /// Row-lock hold: mean and variance.
    hold: f64,
    hold_var: f64,
    /// The walk waits for the row lock.
    locks: bool,
    /// CPU work: statements and commits.
    stmts: f64,
    commits: f64,
    /// From the first statement's snapshot (its submit) to the locking statement's submit: the
    /// pre-lock part of a REPEATABLE READ race window (F8).
    snap_to_lock: f64,
    /// From the start of the walk to the locking statement's submit: what a transaction the
    /// store refuses at the lock (Vitess hot-row protection) spends on its connection.
    to_lock: f64,
}

impl Path {
    fn add(&mut self, mean: f64, var: f64, held: bool) {
        self.mean += mean;
        if held {
            self.hold += mean;
            self.hold_var += var;
        }
    }

    fn stmt(&mut self, c: &PgCost, held: bool) {
        self.stmts += 1.0;
        self.add(c.stmt.mean_s + c.cpu_wait_s, var(c.stmt), held);
    }

    fn commit(&mut self, c: &PgCost, held: bool) {
        self.commits += 1.0;
        self.add(c.commit.mean_s + c.cpu_wait_s, var(c.commit), held);
        if let Some(raft) = c.raft {
            self.add(raft.mean_s, var(raft), held);
        }
    }
}

/// One batch uses one statement and one commit, including any Raft wait.
fn writer_path(c: &PgCost) -> Path {
    let mut p = Path::default();
    p.stmt(c, true);
    p.commit(c, true);
    p
}

/// Walks `program` as the exact engine runs it; `CountUserOrders` runs only with
/// `count_orders`. `sold_out`: the decrement finds no stock. A literal or versioned update is
/// then never issued and the txn goes to `Commit`, holding the lock only if a locking read took
/// it; a conditional update takes the lock for its own statement and releases it at once
/// (0 rows), before `Commit`.
fn walk(program: &[Step], c: &PgCost, count_orders: bool, sold_out: bool) -> Path {
    let mut p = Path::default();
    let mut locked = false;
    let mut snapshot = None;
    for &s in program {
        let runs = s != Step::App && (s != Step::CountUserOrders || count_orders);
        // shortcut: the snapshot is taken at the first statement's submit, not when it runs,
        // so the RR window is about one W_cpu too long; a Task 9 window term if it matters
        if runs && snapshot.is_none() {
            p.mean += c.tso_s;
            snapshot = Some(p.mean);
        }
        let takes_lock =
            s.locks_row() || s == Step::AdvisoryLock || (c.shared_plain_reads && s == Step::Read);
        if takes_lock && !p.locks {
            p.snap_to_lock = p.mean - snapshot.unwrap_or(p.mean);
            p.to_lock = p.mean;
        }
        match s {
            Step::CountUserOrders if !count_orders => {}
            Step::UpdateLiteral(d) | Step::UpdateIfVersion(d) if sold_out && d < 0 => {
                p.commit(c, locked);
                break;
            }
            Step::PutLiteral(d) | Step::PutIfVersion(d) if sold_out && d < 0 => {
                break;
            }
            Step::UpdateDecrementIf if sold_out => {
                p.locks = true;
                p.stmt(c, true);
                p.commit(c, false);
                break;
            }
            Step::PutDecrementIf if sold_out => {
                p.stmt(c, false);
                break;
            }
            Step::ClaimSkipLocked if sold_out => {
                p.stmt(c, false);
                p.commit(c, false);
                break;
            }
            Step::ProbeDecrement if sold_out => {
                for _ in 0..c.probes.max(1) {
                    p.stmt(c, false);
                }
                p.commit(c, false);
                break;
            }
            Step::PutProbe if sold_out => {
                for _ in 0..c.probes.max(1) {
                    p.stmt(c, false);
                }
                break;
            }
            Step::GroupDecrement => {
                p.locks = true;
                p.mean += writer_path(c).mean;
            }
            Step::App => {
                p.apps += 1.0;
                p.add(c.app.mean_s, var(c.app), locked);
            }
            Step::Commit => p.commit(c, locked),
            Step::AdvisoryUnlock => {
                p.stmt(c, locked);
                locked = false;
            }
            Step::AcquireKvLock => {
                p.locks = true;
                p.mean += c.kv_cmd_s;
            }
            Step::ReleaseKvLock => {
                p.mean += c.kv_script_s;
            }
            Step::CountUserOrders
            | Step::Read
            | Step::ReadForUpdate
            | Step::UpdateLiteral(_)
            | Step::UpdateIfVersion(_)
            | Step::UpdateDecrementIf
            | Step::UpdateIncrement
            | Step::InsertOrder
            | Step::InsertOrderIdempotent
            | Step::InsertOutbox
            | Step::SetOrder
            | Step::SetOrderGuarded
            | Step::SelectExpired
            | Step::CancelAndRestore
            | Step::ClaimSkipLocked
            | Step::MarkReserved
            | Step::MarkFree
            | Step::ProbeDecrement
            | Step::PutLiteral(_)
            | Step::PutIfVersion(_)
            | Step::PutDecrementIf
            | Step::PutProbe
            | Step::PutIncrement
            | Step::PutOrder
            | Step::AdvisoryLock => {
                if takes_lock {
                    locked = true;
                    p.locks = true;
                }
                p.stmt(c, locked);
            }
        }
    }
    p
}

/// One checkout's row-lock hold moments `(mean, E[H²])` (F7, F8): fresh decisions walk the ok
/// or the sold-out path by `p`; the stale share `qs` holds `stale` (mean, variance).
fn hold_moments(p: f64, qs: f64, ok: &Path, so: &Path, stale: (f64, f64)) -> (f64, f64) {
    let mut out = (0.0, 0.0);
    for (w, h, v) in [
        ((1.0 - qs) * p, ok.hold, ok.hold_var),
        ((1.0 - qs) * (1.0 - p), so.hold, so.hold_var),
        (qs, stale.0, stale.1),
    ] {
        out.0 += w * h;
        out.1 += w * (v + h * h);
    }
    out
}

/// The row-lock hold `(mean s, variance)` of a stale txn (F8).
fn stale_hold(race: Race, c: &PgCost) -> (f64, f64) {
    match race {
        // 40001 at the grant: the lock goes at once (sql/mod.rs `holds_lock = false`)
        Race::Abort => (0.0, 0.0),
        // the versioned UPDATE holds for its own statement, then the txn aborts
        Race::Rerun => (c.stmt.mean_s + c.cpu_wait_s, var(c.stmt)),
        // no stale share
        Race::None | Race::LostUpdate => (0.0, 0.0),
    }
}

/// CPU work `(statements, commits)` of one txn through the lock (F7, F8) at success share `p`
/// and stale share `q`: a decided txn walks the ok or the sold-out path, a stale one never
/// commits. A stale txn runs the sold-out walk's pre-lock statements, plus its versioned
/// UPDATE under `Race::Rerun` (a 40001 aborts at the grant, before the statement runs).
fn cpu_work(race: Race, p: f64, q: f64, ok: &Path, so: &Path) -> (f64, f64) {
    let stale_stmts = match race {
        Race::Rerun => so.stmts + 1.0,
        Race::Abort | Race::None | Race::LostUpdate => so.stmts,
    };
    (
        (1.0 - q) * (p * ok.stmts + (1.0 - p) * so.stmts) + q * stale_stmts,
        (1.0 - q) * (p * ok.commits + (1.0 - p) * so.commits),
    )
}

/// Threads behind a target, for the `least_conn` / `p2c` shares.
fn threads_behind(topo: &Topology, t: Target) -> f64 {
    match t {
        Target::Replica { checkout, .. } | Target::Pods { checkout, .. } => {
            f64::from(topo.checkouts[checkout].cfg.threads_per_replica)
        }
        Target::Lb(l) => topo.lbs[l]
            .targets
            .iter()
            .map(|&t| threads_behind(topo, t))
            .sum(),
        Target::Gateway(g) => topo.k8s.gateways[g]
            .targets
            .iter()
            .map(|&t| threads_behind(topo, t))
            .sum(),
    }
}

/// Adds share `w` of the sends to every box from `t` down (F6). A checkout front spreads over
/// all its replicas; an LB's replica target is one replica.
fn route(topo: &Topology, t: Target, w: f64, checkouts: &mut [f64], lbs: &mut [f64]) {
    match t {
        Target::Replica { checkout, .. } | Target::Pods { checkout, .. } => {
            checkouts[checkout] += w;
        }
        Target::Lb(l) => {
            lbs[l] += w;
            let lb = &topo.lbs[l];
            // shortcut: algorithm differences under load are not modelled
            let weight = |t: Target| match lb.algorithm {
                // ring_hash spreads buyers evenly; the latency-aware ones follow capacity
                LbAlgorithm::RoundRobin | LbAlgorithm::RingHash => 1.0,
                LbAlgorithm::LeastConn
                | LbAlgorithm::P2c
                | LbAlgorithm::Ewma
                | LbAlgorithm::PeakEwma => threads_behind(topo, t),
            };
            let total: f64 = lb.targets.iter().map(|&t| weight(t)).sum();
            if total > 0.0 {
                for &t in &lb.targets {
                    route(topo, t, w * weight(t) / total, checkouts, lbs);
                }
            }
        }
        Target::Gateway(g) => {
            let targets = &topo.k8s.gateways[g].targets;
            if !targets.is_empty() {
                let share = w / targets.len() as f64;
                for &child in targets {
                    route(topo, child, share, checkouts, lbs);
                }
            }
        }
    }
}

/// Mean of the checkout backoff before DB retry `r` (full jitter: half the bound).
pub(super) fn backoff_mean_s(b: &Backoff, r: usize) -> f64 {
    let bound = client::backoff_bound_s(b, r);
    match b {
        Backoff::FullJitter { .. } => bound / 2.0,
        Backoff::DecorrelatedJitter { .. } => {
            client::backoff_s(b, r).iter().sum::<f64>() / PROBES as f64
        }
        Backoff::None {} | Backoff::Fixed { .. } | Backoff::Exponential { .. } => bound,
    }
}

/// The share of a station's arrivals that fails: the failure rate over the arrival rate. A
/// request waits many ticks, so the failed share of one tick's backlog would undercount it.
fn fate(failed: f64, arrivals: f64) -> f64 {
    if arrivals > 0.0 {
        (failed / arrivals).min(1.0)
    } else {
        0.0
    }
}

/// `x^n` by multiplication (IEEE-exact ops only).
fn pow(x: f64, n: usize) -> f64 {
    (0..n).fold(1.0, |acc, _| acc * x)
}

fn bot_checkout_feedback(
    client: &mut Client,
    k: usize,
    visit: BotVisit,
    latency: f64,
    budget: f64,
    mix: [f64; 7],
) {
    if latency > budget {
        client.bot_checkout_response(k, budget, visit, None);
        return;
    }
    let mut start = 0.0;
    for outcome in OUTCOMES {
        let share = mix[outcome_ix(outcome)];
        if let Some(part) = visit.slice(start, share) {
            client.bot_checkout_response(k, latency, part, Some(outcome));
        }
        start += share;
    }
}

fn ns(s: f64) -> u64 {
    (s * 1e9).round().max(0.0) as u64
}

/// Records `mass` in histogram `id` spread over the probes of `wait`, through `carry`.
fn observe_wait(
    m: &mut Metrics,
    id: HistId,
    carry: &mut Carry,
    mass: f64,
    wait: &Wait,
    stage: usize,
) {
    let n = carry.add(mass);
    if n == 0 {
        return;
    }
    for j in 0..PROBES {
        m.observe_ns_n(
            id,
            ns(wait.quantile_s(probe_u(stage, j))),
            split_count(n, j),
        );
    }
}

pub(super) fn add_counter(m: &mut Metrics, id: CounterId, carry: &mut Carry, mass: f64) {
    // float dust (4 − 4e-16 confirmed) must not floor a whole count away
    let total = carry.total() + mass;
    let whole = total.round();
    let mass = if (total - whole).abs() <= 1e-9 {
        whole - carry.total()
    } else {
        mass
    };
    let n = carry.add(mass);
    if n > 0 {
        m.inc(id, n);
    }
}

/// Splits `mass` over the runs (or tries) `i` in proportion to `inflow[i] / total` and adds
/// each share to delay line `i` after its delays, dropping mass due at or after `horizon`.
/// Returns the mass scheduled; the share of indices past `inflow` is not re-run.
fn schedule(
    mass: f64,
    inflow: &[f64],
    total: f64,
    delays: &[Vec<(usize, f64)>],
    lines: &mut [DelayLine<1>],
    k: usize,
    horizon: usize,
) -> f64 {
    if mass <= 0.0 {
        return 0.0;
    }
    let mut scheduled = 0.0;
    for (i, &x) in inflow.iter().enumerate() {
        let share = if total > 0.0 {
            mass * x / total
        } else if i == 0 {
            mass
        } else {
            0.0
        };
        if share <= 0.0 {
            continue;
        }
        scheduled += share;
        for &(t, w) in &delays[i] {
            let at = k.saturating_add(t);
            if at < horizon {
                lines[i].add(k, at, [share * w]);
            }
        }
    }
    scheduled
}

/// An `order_saga`'s activity slots: Pay attempts beyond them wait in the task queue, and that
/// wait is added to the checkout's hold (schedule-to-start latency).
// shortcut: only first attempts wait for a slot; retries and replays run unqueued. Upgrade if
// a saga's retry storm must saturate its slots.
struct SagaSlots {
    station: Station,
    wait_s: f64,
    /// Orders waiting for a slot, oldest first: `(checkout group, mass, early share)`.
    queue: VecDeque<(usize, f64, f64)>,
}

/// One checkout: its stations model one replica fed `share / replicas` (F6).
struct Group {
    checkout_ix: usize,
    base_pool_size: f64,
    base_threads: f64,
    /// `max_conn_per_backend` of the LB in front: `(lb, cap)`, in flight per replica.
    lb_cap: Option<(usize, f64)>,
    reject_before_start: bool,
    unconnected_frac: f64,
    sidecar_extra_s: f64,
    checkout_chaos_delay_s: f64,
    checkout_chaos_fail: f64,
    amp: f64,
    replicas: f64,
    /// Share of all sends that reach this checkout.
    share: f64,
    /// `share` before an LB with `max_conn_per_backend` steered load away from full backends.
    nominal_share: f64,
    threads: Station,
    queue: Fifo<N>,
    /// Retry patience keeps the age of each arrival tick until its thread wait expires.
    clocks: Option<ThreadClocks>,
    buyer_visits: Option<Box<BuyerQueue>>,
    bot_admissions: Option<Box<BotAdmissionQueue>>,
    verify_room: bool,
    lottery: bool,
    /// Buyers and bots. A zero deadline rejects a route that bypasses the draw.
    draw_token_until_ns: [Option<u64>; 2],
    pool: Station,
    /// Threads never outnumber connections: no pool wait, no gate refusal.
    pool_bypass: bool,
    /// `Σ replicas·pool_size > max_connections`: would-wait requests are refused.
    gated: bool,
    db_timeout_s: f64,
    store_link_timeout: bool,
    store_down: bool,
    store_aborts: StoreAborts,
    split_order_attempts: Option<Box<SplitOrderAttempts>>,
    /// DB tries per purchase (capped at `MAX_TRIES`).
    tries: usize,
    settlement_backoff_ticks: usize,
    settlement_retries: BTreeMap<usize, [f64; 2]>,
    exponential_settlements: Option<Box<ExponentialSettlements>>,
    idempotency: bool,
    count_orders: bool,
    check: PerUserLimitCheck,
    payment: Option<usize>,
    saga: Option<usize>,
    pay: Option<PaymentStage>,
    pooler: Option<usize>,
    /// Work waiting for a pooler server connection, by transaction phase, across replicas.
    pooler_waiting: [f64; 3],
    stock_check: StockCheck,
    /// Pre-check sold-out mass diverted before taking a pool connection, by thread class.
    pre_sold_out: [f64; N],
    /// KV stock wins diverted directly to async queue (direct publish), by thread class.
    direct_pub_ok: [f64; N],
    pub_queue: Option<usize>,
    /// NoSQL item errors per replica this tick: DynamoDB throttled and Cassandra cas_timeout.
    nosql_throttled: f64,
    nosql_cas_timeout: f64,
    kv_busy_err: f64,
    fencing_err: f64,
    gc_pause: GcPause,
    base_app_mean: f64,
    app_cpu_scale: f64,
    purchase: &'static [Step],
    /// Confirm and restore walks (F9).
    cf: Path,
    rs: Path,
    /// This tick's compensations reaching the pool, per replica: confirm, restore.
    comp_in: [f64; 2],
    /// Compensations that failed a DB try, re-run next tick without a cap, per replica.
    comp_retry: [f64; 2],
    /// Pool backlog by class, per replica: purchase, confirm, restore.
    pool_q: [f64; 3],
    /// Per-replica purchases, confirms and restores held during a store pause.
    paused_in_service: [f64; 3],
    paused_waiting: Fifo<3>,
    paused_waiting_mass: f64,
    paused_chunks: Vec<Chunk<3>>,
    /// Through the pool this tick, per replica: confirms and restores.
    conf_thr: f64,
    rest_thr: f64,
    /// This tick's compensation DB errors (total mass): timeouts, refusals, 40001s and
    /// optimistic re-runs.
    comp_timeout: f64,
    comp_deadlock: f64,
    comp_refused: f64,
    comp_unavailable: f64,
    comp_abort: f64,
    comp_rerun: f64,
    /// Restores at the row lock (total mass): backlog and this tick's outflow.
    rest_backlog: f64,
    rest_served: f64,
    /// Early share of the requests the threads started this tick.
    early: f64,
    /// Lagged: the share of purchase successes a per-user check refuses (F10).
    limited: f64,
    /// Mass that joined and that started the thread queue so far (per replica): FIFO
    /// positions.
    arrived: f64,
    begun: f64,
    /// Double clicks replaying their original (idempotency on), waiting for a thread:
    /// `(queue position, mass, early mass, send tick)`.
    dc_wait: VecDeque<CheckoutReplay>,
    bot_replay_mix: [f64; 7],
    app: Service,
    app_q: [f64; PROBES],
    /// Index `d − 1`: purchase mass re-running as DB try `d`, and the delays before it.
    retry: Vec<DelayLine<1>>,
    retry_delays: Vec<Vec<(usize, f64)>>,
    /// Index `d − 1`: mean backoff before DB retry `d`.
    backoff_mean: Vec<f64>,
    /// Lagged path times: thread hold `h̄`, a purchase's connection hold, and the pool's
    /// service mean over purchases, confirms and restores.
    hbar: f64,
    t_conn: f64,
    /// Mean connection time of a try refused at the row lock: `t_conn` where the refusal comes
    /// after a wait (deadlock detection), the pre-lock time where it is at once (hot-row gate).
    t_refused: f64,
    t_pool: f64,
    // this tick
    ok: Path,
    so: Path,
    started: [f64; N],
    wait_s: f64,
    thread_wait: f64,
    comp: [f64; MAX_TRIES],
    through: f64,
    pool_timeout: f64,
    stmt_timeout: f64,
    unavailable: f64,
    refused: f64,
    pool_frac: f64,
    w_pool: Wait,
    lock_backlog: f64,
    lock_served: f64,
    lock_reneged: f64,
    lock_deadlock: f64,
    /// Lock outflow with a stale read (F8), total mass: 40001 aborts or optimistic re-runs.
    stale: f64,
    race: Race,
    /// Index `i − 1`: optimistic re-run `i` (READ COMMITTED), and the backoff delays before it.
    rerun: Vec<DelayLine<1>>,
    rerun_delays: Vec<Vec<(usize, f64)>>,
    /// Index `i − 1`: mean backoff before re-run `i`.
    rerun_backoff: Vec<f64>,
    /// This tick's pool inflow by run: index 0 first runs (DB retries included), `i` re-run `i`.
    runs: [f64; MAX_TRIES + 1],
    // metrics
    requests: [Carry; 7],
    errors: [Carry; ERROR_CODE_COUNT],
    overflow_errs: Carry,
    endpoint_resets: Carry,
    bad_release_errs: Carry,
    deadlocks: Carry,
    retries: Carry,
    pool_wait: Carry,
    /// Chunks the thread station started this tick.
    scratch: Vec<Chunk<N>>,
}

#[derive(Default)]
struct ThreadClocks {
    arrivals: BTreeMap<u32, [AttemptClock; CLASSES]>,
    started: [AttemptClock; CLASSES],
    deadlines: Option<BTreeMap<usize, Vec<(u32, usize)>>>,
}

/// The same ingress-tick FIFO as the thread station, with the identities of live attempts.
#[derive(Default)]
struct BuyerQueue {
    waiting: BTreeMap<u32, [Vec<DrawVisit>; CLASSES]>,
    started: [Vec<DrawVisit>; CLASSES],
    refresh_due: BTreeMap<usize, Vec<(u32, usize)>>,
    /// A timed-out buyer can replay an outcome that reached checkout but never reached the client.
    replay_mix: Option<[f64; 7]>,
}

impl BuyerQueue {
    fn schedule_refreshes(
        &mut self,
        k: usize,
        try_ix: usize,
        clock: AttemptClock,
        client: &Client,
    ) {
        for due in client.queued_refresh_ticks(k, clock) {
            self.refresh_due
                .entry(due)
                .or_default()
                .push((k as u32, try_ix));
        }
    }

    fn waiting(&mut self, tick: u32, try_ix: usize) -> Vec<DrawVisit> {
        self.waiting
            .get_mut(&tick)
            .and_then(|cohort| cohort.get_mut(try_ix))
            .map(std::mem::take)
            .unwrap_or_default()
    }

    fn orphan(&mut self, tick: u32, visits: Vec<DrawVisit>, keep: f64) {
        let orphaned = &mut self.waiting.entry(tick).or_default()[ORPHAN];
        for mut visit in visits {
            visit.timed_out = true;
            orphaned.extend(visit.slice(0.0, keep));
            if let Some(ended) = visit.slice(keep, 1.0 - keep) {
                orphaned.push(DrawVisit {
                    room_until_s: 0.0,
                    ..ended
                });
            }
        }
    }

    fn start(&mut self, chunk: &Chunk<N>, remaining: Option<&Chunk<N>>) -> [usize; CLASSES] {
        let offsets = self.started.each_ref().map(Vec::len);
        let Some(cohort) = self.waiting.get_mut(&chunk.tick) else {
            return offsets;
        };
        for (try_ix, visits) in cohort.iter_mut().enumerate() {
            let served = chunk.mass[2 * try_ix] + chunk.mass[2 * try_ix + 1];
            if served <= 0.0 {
                continue;
            }
            let waiting = remaining.map_or(0.0, |c| c.mass[2 * try_ix] + c.mass[2 * try_ix + 1]);
            let share = served / (served + waiting);
            DrawVisit::take_share(visits, share, &mut self.started[try_ix]);
        }
        if remaining.is_none() {
            self.waiting.remove(&chunk.tick);
        }
        offsets
    }
}

#[derive(Default)]
struct BotAdmissionQueue {
    /// Live and timed-out requests share the checkout thread FIFO.
    waiting: BTreeMap<u32, [Vec<BotVisit>; 2]>,
    started: Vec<(BotVisit, f64)>,
}

impl BotAdmissionQueue {
    fn enqueue(&mut self, tick: u32, sends: &Sends, idempotent: bool) {
        let mut live = sends.bot_checkout_visits[0].clone();
        if !idempotent {
            live.extend_from_slice(&sends.bot_checkout_visits[1]);
        }
        let orphan_share = if idempotent && sends.orphan_bots > 0.0 {
            (1.0 - sends.prior_bot_checkout[1] / sends.orphan_bots).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let orphans: Vec<_> = sends
            .bot_visits
            .iter()
            .filter(|visit| visit.timed_out)
            .filter_map(|visit| visit.slice(0.0, orphan_share))
            .collect();
        if !live.is_empty() || !orphans.is_empty() {
            self.waiting.insert(tick, [live, orphans]);
        }
    }

    fn timeout(&mut self, k: usize, tick: u32, client: &mut Client) {
        if let Some([live, orphans]) = self.waiting.get_mut(&tick) {
            for mut visit in live.drain(..) {
                client.bot_edge_response(k, None, [visit]);
                visit.timed_out = true;
                orphans.push(visit);
            }
        }
    }

    fn start(&mut self, chunk: &Chunk<N>, remaining: Option<&Chunk<N>>) -> [Vec<BotVisit>; 2] {
        let mut started: [Vec<_>; 2] = Default::default();
        if let Some(waiting) = self.waiting.get_mut(&chunk.tick) {
            for (ix, class) in [BOT, BOT_ORPHAN].into_iter().enumerate() {
                let served = chunk.mass[2 * class];
                if served <= 0.0 {
                    continue;
                }
                let queued = remaining.map_or(0.0, |c| c.mass[2 * class]);
                let share = served / (served + queued);
                if queued <= 0.0 {
                    started[ix].append(&mut waiting[ix]);
                } else {
                    started[ix].extend(waiting[ix].iter().filter_map(|v| v.slice(0.0, share)));
                    waiting[ix].retain_mut(|visit| {
                        if let Some(rest) = visit.slice(share, 1.0 - share) {
                            *visit = rest;
                            true
                        } else {
                            false
                        }
                    });
                }
            }
        }
        if remaining.is_none() {
            self.waiting.remove(&chunk.tick);
        }
        started
    }
}

/// A batch can contain sessions issued on different ticks, even when its packets
/// enter checkout together. Verify each tracked range at the thread start time.
struct RoomStarts {
    live: Vec<DrawVisit>,
    blocked: Vec<DrawVisit>,
    kept: f64,
    live_early: f64,
    blocked_early: f64,
    live_until_s: f64,
}

impl RoomStarts {
    fn verify(visits: &[DrawVisit], now_s: f64, expired_draw: bool) -> Option<Self> {
        if visits.is_empty() {
            return None;
        }
        let mut live = Vec::new();
        let mut blocked = Vec::new();
        let mut live_mass = 0.0;
        let mut blocked_mass = 0.0;
        let mut live_early = 0.0;
        let mut blocked_early = 0.0;
        let mut live_until_s = 0.0;
        let now_ns = ns(now_s);
        for &visit in visits {
            let mass = visit.mass();
            if !expired_draw && now_ns < ns(visit.room_until_s) {
                live.push(visit);
                live_mass += mass;
                live_early += mass * visit.early;
                live_until_s += mass * visit.room_until_s;
            } else {
                blocked.push(visit);
                blocked_mass += mass;
                blocked_early += mass * visit.early;
            }
        }
        Some(Self {
            live,
            blocked,
            kept: live_mass / (live_mass + blocked_mass),
            live_early: if live_mass > 0.0 {
                live_early / live_mass
            } else {
                0.0
            },
            blocked_early: if blocked_mass > 0.0 {
                blocked_early / blocked_mass
            } else {
                0.0
            },
            live_until_s: if live_mass > 0.0 {
                live_until_s / live_mass
            } else {
                0.0
            },
        })
    }
}

fn routed_visits(
    sends: &Sends,
    try_ix: usize,
    replay: Option<bool>,
    start: f64,
    share: f64,
) -> Vec<DrawVisit> {
    sends
        .draw_visits
        .iter()
        .filter(|visit| {
            visit.live_try(try_ix) && replay.is_none_or(|replay| visit.replay == replay)
        })
        .filter_map(|visit| visit.slice(start, share))
        .collect()
}

/// Reply probes partition the started mass in order, including probes censored by timeout.
struct BuyerReplies<'a> {
    visits: &'a [DrawVisit],
    total: f64,
    answered: f64,
}

impl BuyerReplies<'_> {
    fn take(&mut self, mass: f64) -> Vec<DrawVisit> {
        if self.visits.is_empty() || mass <= 0.0 {
            return Vec::new();
        }
        let start = (self.answered / self.total).min(1.0);
        self.answered += mass;
        let share = (mass / self.total).min(1.0 - start);
        self.visits
            .iter()
            .filter_map(|v| v.slice(start, share))
            .collect()
    }
}

struct CheckoutReplay {
    position: f64,
    mass: f64,
    early: f64,
    sent_tick: usize,
    try_ix: usize,
    clock: AttemptClock,
    owner_age_s: f64,
    visits: Vec<DrawVisit>,
    bot_visits: Vec<BotVisit>,
}

#[derive(Default)]
struct StoreAborts {
    purchases: [f64; MAX_TRIES],
    settlements: [f64; 2],
    forecast: f64,
    wait_s: f64,
}

struct SplitOrderSql {
    timing: Timing,
    active: Vec<(Transaction, usize, SplitOrderWrite)>,
}

enum SplitOrderWrite {
    Purchase {
        attempts: [f64; MAX_TRIES],
        early: f64,
    },
    Settlement {
        orders: [f64; 2],
        attempts: Option<Box<SettlementMass>>,
    },
}

impl SplitOrderWrite {
    fn mass(&self) -> f64 {
        match self {
            Self::Purchase { attempts, .. } => attempts.iter().sum(),
            Self::Settlement { orders, .. } => orders.iter().sum(),
        }
    }
}

/// Reservations in the SQL pool and pause queues, split by checkout DB attempt.
struct SplitOrderAttempts<const N: usize = MAX_TRIES> {
    pool: [f64; N],
    ready: [f64; N],
    failed: [f64; N],
    paused_in_service: [f64; N],
    paused_waiting: Fifo<N>,
}

impl<const N: usize> Default for SplitOrderAttempts<N> {
    fn default() -> Self {
        Self {
            pool: [0.0; N],
            ready: [0.0; N],
            failed: [0.0; N],
            paused_in_service: [0.0; N],
            paused_waiting: Fifo::default(),
        }
    }
}

impl<const N: usize> SplitOrderAttempts<N> {
    fn admit_pool(&mut self, inflow: [f64; N], served: f64, failed: f64) {
        for (attempt, incoming) in inflow.into_iter().enumerate() {
            let total = self.pool[attempt] + incoming;
            let started = total * served;
            let dropped = total * failed;
            self.pool[attempt] = (total - started - dropped).max(0.0);
            self.ready[attempt] = started;
            self.failed[attempt] += dropped;
        }
    }

    fn fail_ready(&mut self, fraction: f64) {
        for (ready, failed) in self.ready.iter_mut().zip(&mut self.failed) {
            let dropped = *ready * fraction;
            *ready -= dropped;
            *failed += dropped;
        }
    }

    fn pause(&mut self, k: usize, start: f64) {
        let arrivals = std::mem::replace(&mut self.ready, [0.0; N]);
        for (held, arrived) in self.paused_in_service.iter_mut().zip(arrivals) {
            *held += start * arrived;
        }
        if start < 1.0 {
            self.paused_waiting
                .push(k as u32, arrivals.map(|mass| mass * (1.0 - start)));
        }
    }

    fn resume(&mut self) {
        let queued = self.paused_waiting.discard_through(u32::MAX);
        let held = std::mem::replace(&mut self.paused_in_service, [0.0; N]);
        for ((ready, held), waiting) in self.ready.iter_mut().zip(held).zip(queued) {
            *ready += held + waiting;
        }
    }

    fn fail_pool(&mut self) {
        self.fail_ready(1.0);
        for (failed, queued) in self
            .failed
            .iter_mut()
            .zip(std::mem::replace(&mut self.pool, [0.0; N]))
        {
            *failed += queued;
        }
    }

    fn expire_paused(&mut self, cutoff: u32) {
        for (failed, expired) in self
            .failed
            .iter_mut()
            .zip(self.paused_waiting.discard_through(cutoff))
        {
            *failed += expired;
        }
    }
}

// Every distinct delay through the u32 millisecond cap, counting the first try.
const SETTLEMENT_ATTEMPTS: usize = u32::BITS as usize + 1;
type SettlementMass = [[f64; SETTLEMENT_ATTEMPTS]; 2];
const NO_SETTLEMENTS: SettlementMass = [[0.0; SETTLEMENT_ATTEMPTS]; 2];

struct ExponentialSettlements {
    delay_ticks: Vec<usize>,
    tick_ns: u64,
    inflow: SettlementMass,
    scheduled: BTreeMap<usize, SettlementMass>,
    attempts: [SplitOrderAttempts<SETTLEMENT_ATTEMPTS>; 2],
}

impl ExponentialSettlements {
    fn new(base_ms: u32, cap_ms: u32, tick_ns: u64) -> Self {
        let mut delay_ticks = Vec::new();
        for retry in 0..SETTLEMENT_ATTEMPTS {
            let delay = (u64::from(base_ms) << retry).min(u64::from(cap_ms));
            delay_ticks.push((delay * 1_000_000).div_ceil(tick_ns).max(1) as usize);
            if delay == u64::from(cap_ms) || delay == 0 {
                break;
            }
        }
        Self {
            delay_ticks,
            tick_ns,
            inflow: NO_SETTLEMENTS,
            scheduled: BTreeMap::new(),
            attempts: Default::default(),
        }
    }

    fn cadence_ns(&self, attempt: usize) -> (u64, bool) {
        let capped = attempt >= self.delay_ticks.len() - 1;
        let delay = self.delay_ticks[attempt.min(self.delay_ticks.len() - 1)];
        (delay as u64 * self.tick_ns, capped)
    }

    fn begin_tick(&mut self, k: usize) -> [f64; 2] {
        self.inflow = self.scheduled.remove(&k).unwrap_or(NO_SETTLEMENTS);
        self.inflow.map(|orders| orders.iter().sum())
    }

    fn start(&mut self, orders: [f64; 2]) {
        for (inflow, mass) in self.inflow.iter_mut().zip(orders) {
            inflow[0] += mass;
        }
    }

    fn fail(&mut self, cohorts: &SettlementMass) {
        for (tries, orders) in self.attempts.iter_mut().zip(cohorts) {
            for (failed, mass) in tries.failed.iter_mut().zip(orders) {
                *failed += mass;
            }
        }
    }

    fn admit_pool(&mut self, served: f64, failed: f64) {
        for (tries, inflow) in self.attempts.iter_mut().zip(self.inflow) {
            tries.admit_pool(inflow, served, failed);
        }
    }

    fn take_ready(&mut self) -> SettlementMass {
        self.attempts
            .each_mut()
            .map(|tries| std::mem::replace(&mut tries.ready, [0.0; SETTLEMENT_ATTEMPTS]))
    }

    fn schedule_failures(&mut self, k: usize) {
        let capped = self.delay_ticks.len() - 1;
        for (kind, tries) in self.attempts.iter_mut().enumerate() {
            let failed = std::mem::replace(&mut tries.failed, [0.0; SETTLEMENT_ATTEMPTS]);
            for (attempt, (mass, delay)) in failed.into_iter().zip(&self.delay_ticks).enumerate() {
                if mass > 0.0 {
                    let due = k.saturating_add(*delay);
                    let pending = self.scheduled.entry(due).or_insert(NO_SETTLEMENTS);
                    pending[kind][(attempt + 1).min(capped)] += mass;
                }
            }
        }
    }
}

pub(crate) struct Server {
    dt_s: f64,
    horizon_ticks: usize,
    timeout_s: f64,
    timeout_ticks: usize,
    /// Send-tick quantum of the thread FIFO: 1% of the client timeout.
    quantum: usize,
    groups: Vec<Group>,
    lb_share: Vec<f64>,
    lb_forwarded: Vec<Carry>,
    store: usize,
    kv_stock: Option<KvStock>,
    split_order_sql: Option<SplitOrderSql>,
    kv_lock: Option<KvLock>,
    kv_incr_due: f64,
    kv_wait: Wait,
    kv_svc_s: f64,
    kv_busy_frac: f64,
    confirm: &'static [Step],
    restore: &'static [Step],
    /// Double-click delay probes: the resend delay of F10's overlap; and their mean.
    dc_delays: [f64; PROBES],
    dc_mean_s: f64,
    group_commit: Option<sql::GroupCommit>,
    batches: Carry,
    row_per_unit: Option<OnEmpty>,
    bucketed: Option<sql::Bucketed>,
    tso: Option<sql::Tso>,
    nosql: Option<sql::NoSql>,
    replica: Option<sql::Replica>,
    replica_stock: f64,
    poolers: Vec<sql::Pooler>,
    lock_busy: f64,
    deadlock_check_s: Option<f64>,
    /// Vitess: refuse the lock queue's share above the hot-row limit.
    hot_row_gate: bool,
    lock_wait_timeout_s: f64,
    race: Race,
    /// Aurora DSQL: optimistic, no row lock (the race window runs to the commit).
    occ: bool,
    /// This tick's stale fraction (F8).
    q: f64,
    store_chaos_delay_s: f64,
    sale_tick: usize,
    payment_boxes: Vec<usize>,
    store_box: usize,
    store_disruption: usize,
    store_services: [Service; 2],
    cost: PgCost,
    cpu: Station,
    global_pool: Station,
    k8s: Option<K8sFlow>,
    lock: Station,
    max_connections: f64,
    db_connections: f64,
    /// Lagged: the success share at lock outflow; this tick: the lock wait.
    p_ok: f64,
    w_lock: Wait,
    lock_frac: f64,
    facts: FlowFacts,
    /// Lost-update events so far: the variance of `truth − row` (Poisson), for the undersell
    /// estimate (F7).
    lost_var: f64,
    /// Aerospike AP partition faults of the stock store.
    splits: Vec<sql::Split>,
    /// Early share of the captures (F9), for the fairness estimate.
    early_captured: f64,
    confirmed: Carry,
    bot_confirmed: Carry,
    commits: Carry,
    aborts: Carry,
    lock_waits: Carry,
    lock_wait: Carry,
    /// Per payment box: `[CAPTURED, FAILED, PAY_TIMEOUT, PAY_ERROR, RATE_LIMITED, UNKNOWN, PENDING, REFUNDED, REPLAY]`.
    pay_counts: Vec<[Carry; 9]>,
    webhook_counts: Vec<Carry>,
    /// Per `order_saga` box: payment retries (replays plus outage retries) and compensations.
    saga_counts: Vec<[Carry; 2]>,
    /// Per `order_saga`: its activity slots, when limited.
    saga_slots: Vec<Option<SagaSlots>>,
    expiry_carry: Carry,
    expiry_commits: f64,
    relays: Vec<RelayFlow>,
    queues: Vec<QueueWorkerFlow>,
    reconcilers: Vec<ReconcilerFlow>,
    has_outbox_source: bool,
    has_relay_worker_pays: bool,
    direct_q_pub: Vec<f64>,
    outbox_orders_tick: f64,
    extra_db_stmts: f64,
    extra_db_commits: f64,
    recon_cancel_pending: f64,
}

impl Server {
    /// `horizon_ticks` is the run's tick count: retry mass due at or after it is dropped.
    pub(crate) fn new(
        topo: &Topology,
        s: &Scenario,
        dt_s: f64,
        horizon_ticks: usize,
        timed_edge: bool,
        track_checkout_visits: bool,
    ) -> Server {
        let kv_stock = KvStock::new(topo, s.skus[0].stock, dt_s, topo.checkouts.len());
        let store = if kv_stock.is_some() {
            topo.order_store
        } else {
            topo.stock_store
        };
        let cfg = &topo.stores[store].cfg;
        let (stmt, commit) = times(cfg);
        let (_, cores) = nodes(cfg);
        let mut co_share = vec![0.0; topo.checkouts.len()];
        let mut lb_share = vec![0.0; topo.lbs.len()];
        route(topo, topo.front, 1.0, &mut co_share, &mut lb_share);
        let total_pool: f64 = topo
            .checkouts
            .iter()
            .map(|c| f64::from(c.cfg.replicas) * f64::from(c.cfg.pool_size))
            .sum();
        let max_connections = cfg.max_connections().map_or(f64::INFINITY, f64::from);
        let gated = total_pool > max_connections;
        let strategy = cfg.strategy();
        let kv_lock = match strategy {
            StockStrategy::RedisLock { ttl_ms, fencing } if kv_stock.is_none() => topo
                .checkouts
                .first()
                .and_then(|c| c.lock_backend)
                .and_then(|kv| KvLock::new(topo, kv, *ttl_ms, *fencing)),
            _ => None,
        };
        let purchase = if kv_stock.is_some() {
            order_only(TxnKind::Purchase, false)
        } else {
            program_of(cfg, TxnKind::Purchase)
        };
        let split_order_sql =
            (kv_stock.is_some() && async_sql::has_fault(topo, store)).then(|| SplitOrderSql {
                timing: Timing::for_program(topo, store, dt_s, purchase),
                active: Vec::new(),
            });
        let confirm = if kv_stock.is_some() {
            order_only(TxnKind::Confirm, false)
        } else {
            program_of(cfg, TxnKind::Confirm)
        };
        let restore = if kv_stock.is_some() {
            order_only(TxnKind::Restore, false)
        } else {
            program_of(cfg, TxnKind::Restore)
        };
        let race = if kv_stock.is_some() || kv_lock.as_ref().is_some_and(|l| l.fencing) {
            Race::None
        } else {
            sql::race_for(cfg)
        };
        let bucketed = match strategy {
            StockStrategy::Bucketed { buckets, probes } => Some(sql::Bucketed {
                buckets: *buckets,
                probes: *probes,
            }),
            _ => None,
        };
        let row_per_unit = match strategy {
            StockStrategy::RowPerUnit { on_empty } => Some(*on_empty),
            _ => None,
        };
        let tso = tso_time(cfg).map(|d| sql::Tso::new(service(d)));
        let nosql = item_wcu(cfg)
            .map(|wcu| sql::NoSql::Dynamodb {
                item_wcu: f64::from(wcu),
            })
            .or_else(|| {
                lwt(cfg).map(|(rounds, rtt, cas_timeout_ms)| sql::NoSql::CassandraLwt {
                    rounds: f64::from(rounds),
                    rtt: service(rtt),
                    cas_timeout_s: f64::from(cas_timeout_ms) / 1e3,
                })
            });
        let replica = match cfg.replication() {
            Replication::Async { lag, .. } => {
                // only Postgres promotes a replica with lost writes (Aurora shares its storage)
                let failovers = topo
                    .faults
                    .iter()
                    .filter(|f| {
                        f.fault.kind == failcraft_schema::FaultKind::Failover {}
                            && f.stores.contains(&store)
                    })
                    .map(|f| (f.at_ns as f64 / 1e9 / dt_s).floor() as usize)
                    .collect();
                Some(sql::Replica::new(
                    lag,
                    s.skus[0].stock,
                    dt_s,
                    horizon_ticks,
                    failovers,
                ))
            }
            // sync: replica reads are never stale (the ack wait is not modelled in the flow)
            Replication::None {} | Replication::Sync { .. } => None,
        };
        let pooler_clients: Vec<f64> = topo
            .poolers
            .iter()
            .enumerate()
            .map(|(p, _)| {
                topo.checkouts
                    .iter()
                    .filter(|c| c.pooler == Some(p))
                    .map(|c| f64::from(c.cfg.replicas) * f64::from(c.cfg.pool_size))
                    .sum()
            })
            .collect();
        let poolers = topo
            .poolers
            .iter()
            .zip(&pooler_clients)
            .map(|(pl, &clients)| sql::Pooler::new(pl, max_connections, clients))
            .collect();
        // Overlapping faults add their delays to the same payment.
        let max_pay_chaos_s: f64 = topo
            .k8s
            .chaos
            .iter()
            .filter(|(_, c)| c.target == ChaosTarget::PaymentProvider)
            .filter_map(|(_, c)| match &c.fault {
                ChaosFault::Latency { add, .. } => Some(mean_s(add)),
                _ => None,
            })
            .sum();
        let max_pay_fault_s: f64 = topo
            .faults
            .iter()
            .filter(|f| f.fault.target == failcraft_schema::Role::PaymentProvider)
            .map(|f| match f.kind {
                failcraft_schema::FaultKind::Latency {
                    latency_ms,
                    jitter_ms,
                    ..
                } => f64::from(latency_ms) + f64::from(jitter_ms.unwrap_or(0)),
                failcraft_schema::FaultKind::Pause { duration_ms } => f64::from(duration_ms),
                _ => 0.0,
            })
            .sum::<f64>()
            / 1e3;
        let mut cost = PgCost {
            stmt: service(stmt),
            commit: service(commit),
            raft: match cfg {
                StoreCfg::DistributedSql(c) => {
                    let raft = service(&c.raft_rtt);
                    Some(match crate::sql::commit_wait(cfg).map(service) {
                        // Spanner: the commit wait adds to the round trip (means and variances sum)
                        Some(w) => {
                            let mean_s = raft.mean_s + w.mean_s;
                            Service {
                                mean_s,
                                scv: (var(raft) + var(w)) / (mean_s * mean_s),
                            }
                        }
                        None => raft,
                    })
                }
                _ => None,
            },
            app: Service {
                mean_s: 0.0,
                scv: 0.0,
            },
            cpu_wait_s: 0.0,
            shared_plain_reads: rules(cfg).shared_plain_reads,
            tso_s: tso.as_ref().map_or(0.0, |t| t.total_s()),
            probes: bucketed.map_or(1, |b| b.probes),
            kv_cmd_s: kv_lock.as_ref().map_or(0.0, |l| l.cmd.mean_s),
            kv_script_s: kv_lock.as_ref().map_or(0.0, |l| l.script.mean_s),
        };
        let p_ok = if s.skus[0].stock > 0 { 1.0 } else { 0.0 };
        let timeout_s = f64::from(s.buyers.timeout_ms) / 1e3;
        let verify_room = timed_edge && topo.edges.iter().any(|edge| {
            matches!(&edge.cfg, crate::validate::EdgeCfg::WaitingRoom(cfg) if cfg.verify_at_checkout)
        });
        let draw_positions = super::draw_positions(topo);
        let lottery = draw_positions[0].is_some();
        let token_until_ns = topo
            .edges
            .iter()
            .find_map(|edge| match &edge.cfg {
                crate::validate::EdgeCfg::Lottery(cfg) if cfg.verify_at_checkout => Some(cfg),
                _ => None,
            })
            .map(|cfg| {
                (u64::from(cfg.entry_window_ms) + u64::from(cfg.token_ttl_ms)) * crate::model::MS
            });
        let draw_token_until_ns = draw_positions
            .map(|draw| token_until_ns.map(|until| if draw.is_some() { until } else { 0 }));
        let timeout_ticks = ((timeout_s / dt_s).ceil() as usize).max(1);
        let k8s = K8sFlow::new(topo, dt_s);
        let groups = topo
            .checkouts
            .iter()
            .enumerate()
            .zip(&co_share)
            .map(|((checkout_ix, c), &share)| {
                let cfg = &c.cfg;
                let cur_reps = k8s
                    .as_ref()
                    .and_then(|kf| {
                        kf.checkout_capacity(checkout_ix, 0)
                            .map(|(replicas, _)| replicas)
                    })
                    .unwrap_or_else(|| f64::from(cfg.replicas));
                let cur_total_pool = cur_reps * f64::from(cfg.pool_size);
                let g_gated_dyn = c.pooler.is_none() && cur_total_pool > max_connections;
                let (pool_servers, g_gated) = match c.pooler {
                    Some(p) => {
                        let max_c = f64::from(topo.poolers[p].cfg.max_client_conn);
                        let tot = pooler_clients[p];
                        let cg = tot > max_c;
                        let ps = if cg {
                            max_c * f64::from(cfg.pool_size) / tot
                        } else {
                            f64::from(cfg.pool_size)
                        };
                        (ps, cg)
                    }
                    None => {
                        let ps = if gated {
                            max_connections * f64::from(cfg.pool_size) / total_pool
                        } else {
                            f64::from(cfg.pool_size)
                        };
                        (ps, gated)
                    }
                };
                // shortcut: DB tries cap at MAX_TRIES; the mass left after 10 failures is
                // e^10 of the attempts.
                let tries = (cfg.retry.max_attempts as usize).clamp(1, MAX_TRIES);
                // shortcut: optimistic re-runs cap at MAX_TRIES too
                let reruns = match (race, strategy) {
                    (Race::Rerun, StockStrategy::Optimistic { max_retries }) => {
                        (*max_retries as usize).min(MAX_TRIES)
                    }
                    _ => 0,
                };
                let base_app_mean = mean_s(&cfg.app_time);
                let (app, _) = KvLock::app_moments(&cfg.app_time, &cfg.gc_pause);
                let app_q = std::array::from_fn(|j| {
                    let u = probe_u(APP, j);
                    let base = quantile_s(&cfg.app_time, u);
                    match &cfg.gc_pause {
                        GcPause::Pauses { prob, duration } if *prob > 0.0 && u >= 1.0 - *prob => {
                            let du = ((u - (1.0 - *prob)) / *prob).clamp(0.0, 1.0);
                            base + quantile_s(duration, du)
                        }
                        _ => base,
                    }
                });
                let g_purchase = if kv_stock.is_some() {
                    order_only(TxnKind::Purchase, cfg.idempotency)
                } else if c.queue.is_some() {
                    program_of_direct(&topo.stores[store].cfg)
                } else {
                    purchase
                };
                // the LB with `max_conn_per_backend` that fronts this checkout's replicas
                let lb_cap = topo.lbs.iter().enumerate().find_map(|(l, lb)| {
                    let fronts = lb.targets.iter().any(
                        |t| matches!(t, Target::Replica { checkout, .. } if *checkout == checkout_ix),
                    );
                    lb.max_conn.filter(|_| fronts).map(|cap| (l, f64::from(cap)))
                });
                let mut g = Group {
                    checkout_ix,
                    base_pool_size: f64::from(cfg.pool_size),
                    base_threads: f64::from(cfg.threads_per_replica),
                    lb_cap,
                    reject_before_start: cfg.reject_before_start,
                    unconnected_frac: 0.0,
                    sidecar_extra_s: 0.0,
                    checkout_chaos_delay_s: 0.0,
                    checkout_chaos_fail: 0.0,
                    amp: 1.0,
                    replicas: cur_reps,
                    share,
                    nominal_share: share,
                    // a cap below the threads idles the rest: the LB holds the excess
                    threads: Station::new(
                        lb_cap.map_or(f64::INFINITY, |(_, cap)| cap)
                            .min(f64::from(cfg.threads_per_replica)),
                    ),
                    queue: Fifo::default(),
                    clocks: (timed_edge
                        || s.buyers.refresh.is_some()
                        || (lottery
                            && topo.chains[0].hops.len() == 1
                            && s.buyers.double_click_prob > 0.0)
                        || (s.buyers.patience_ms.is_some() && s.buyers.retry.max_attempts > 1))
                        .then(|| ThreadClocks {
                            deadlines: timed_edge.then(BTreeMap::new),
                            ..ThreadClocks::default()
                        }),
                    buyer_visits: track_checkout_visits.then(Box::default),
                    bot_admissions: ((verify_room || draw_token_until_ns[1] == Some(0))
                        && s.bots.is_some())
                    .then(Box::default),
                    verify_room,
                    lottery,
                    draw_token_until_ns,
                    pool: Station::new(pool_servers),
                    pool_bypass: !g_gated
                        && !g_gated_dyn
                        && f64::from(cfg.threads_per_replica) <= pool_servers,
                    gated: g_gated || g_gated_dyn,
                    db_timeout_s: f64::from(cfg.db_timeout_ms) / 1e3,
                    store_link_timeout: false,
                    store_down: false,
                    store_aborts: StoreAborts::default(),
                    split_order_attempts: (split_order_sql.is_some() && tries > 1)
                        .then(Box::default),
                    tries,
                    settlement_backoff_ticks: match cfg.retry.backoff {
                        Backoff::Fixed { ms } => {
                            (u64::from(ms) * 1_000_000).div_ceil(ns(dt_s)).max(1) as usize
                        }
                        _ => 1,
                    },
                    settlement_retries: BTreeMap::new(),
                    exponential_settlements: match cfg.retry.backoff {
                        Backoff::Exponential { base_ms, cap_ms }
                            if split_order_sql.is_some() && c.payment.is_some() =>
                        {
                            Some(Box::new(ExponentialSettlements::new(
                                base_ms,
                                cap_ms,
                                ns(dt_s),
                            )))
                        }
                        _ => None,
                    },
                    idempotency: cfg.idempotency,
                    count_orders: cfg.per_user_limit_check == PerUserLimitCheck::Naive,
                    check: cfg.per_user_limit_check,
                    payment: c.payment,
                    saga: c.saga,
                    pay: c.payment.map(|p| {
                        PaymentStage::new(
                            &topo.payments[p].1,
                            s.payment_window_ms,
                            &c.payment_retry,
                            topo.expiry.as_ref().map(|e| &e.cfg),
                            dt_s,
                            horizon_ticks,
                        )
                        .with_expiry_sql(topo)
                        .with_max_chaos(max_pay_chaos_s + max_pay_fault_s)
                    }),
                    pooler: c.pooler,
                    pooler_waiting: [0.0; 3],
                    stock_check: cfg.stock_check,
                    pre_sold_out: [0.0; N],
                    direct_pub_ok: [0.0; N],
                    pub_queue: c.queue,
                    nosql_throttled: 0.0,
                    nosql_cas_timeout: 0.0,
                    kv_busy_err: 0.0,
                    fencing_err: 0.0,
                    gc_pause: cfg.gc_pause.clone(),
                    base_app_mean,
                    app_cpu_scale: 1.0,
                    purchase: g_purchase,
                    cf: Path::default(),
                    rs: Path::default(),
                    comp_in: [0.0; 2],
                    comp_retry: [0.0; 2],
                    pool_q: [0.0; 3],
                    paused_in_service: [0.0; 3],
                    paused_waiting: Fifo::default(),
                    paused_waiting_mass: 0.0,
                    paused_chunks: Vec::new(),
                    conf_thr: 0.0,
                    rest_thr: 0.0,
                    comp_timeout: 0.0,
                    comp_deadlock: 0.0,
                    comp_refused: 0.0,
                    comp_unavailable: 0.0,
                    comp_abort: 0.0,
                    comp_rerun: 0.0,
                    rest_backlog: 0.0,
                    rest_served: 0.0,
                    early: 0.0,
                    limited: 0.0,
                    arrived: 0.0,
                    begun: 0.0,
                    dc_wait: VecDeque::with_capacity(timeout_ticks.min(horizon_ticks)),
                    bot_replay_mix: if draw_positions[1].is_some() {
                        [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0]
                    } else {
                        [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]
                    },
                    app,
                    app_q,
                    retry: Vec::new(),
                    retry_delays: Vec::new(),
                    backoff_mean: (1..tries)
                        .map(|r| backoff_mean_s(&cfg.retry.backoff, r))
                        .collect(),
                    hbar: 0.0,
                    t_conn: 0.0,
                    t_refused: 0.0,
                    t_pool: 0.0,
                    ok: Path::default(),
                    so: Path::default(),
                    started: [0.0; N],
                    wait_s: 0.0,
                    thread_wait: 0.0,
                    comp: [0.0; MAX_TRIES],
                    through: 0.0,
                    pool_timeout: 0.0,
                    stmt_timeout: 0.0,
                    unavailable: 0.0,
                    refused: 0.0,
                    pool_frac: 0.0,
                    w_pool: Wait::default(),
                    lock_backlog: 0.0,
                    lock_served: 0.0,
                    lock_reneged: 0.0,
                    lock_deadlock: 0.0,
                    stale: 0.0,
                    race,
                    rerun: Vec::new(),
                    rerun_delays: Vec::new(),
                    rerun_backoff: (1..=reruns)
                        .map(|r| backoff_mean_s(&cfg.retry.backoff, r))
                        .collect(),
                    runs: [0.0; MAX_TRIES + 1],
                    requests: Default::default(),
                    errors: Default::default(),
                    overflow_errs: Carry::default(),
                    endpoint_resets: Carry::default(),
                    bad_release_errs: Carry::default(),
                    deadlocks: Carry::default(),
                    retries: Carry::default(),
                    pool_wait: Carry::default(),
                    scratch: Vec::new(),
                };
                for r in 1..tries {
                    let delays = client::delays(client::backoff_s(&cfg.retry.backoff, r), dt_s);
                    let reach = delays.last().map_or(1, |d| d.0);
                    g.retry.push(DelayLine::new(reach.min(horizon_ticks)));
                    g.retry_delays.push(delays);
                }
                for r in 1..=reruns {
                    let delays = client::delays(client::backoff_s(&cfg.retry.backoff, r), dt_s);
                    let reach = delays.last().map_or(1, |d| d.0);
                    g.rerun.push(DelayLine::new(reach.min(horizon_ticks)));
                    g.rerun_delays.push(delays);
                }
                cost.app = g.app;
                g.ok = walk(g.purchase, &cost, g.count_orders, false);
                g.so = walk(g.purchase, &cost, g.count_orders, true);
                g.cf = walk(confirm, &cost, false, false);
                g.rs = walk(restore, &cost, false, false);
                g.t_conn = p_ok * g.ok.mean + (1.0 - p_ok) * g.so.mean;
                g.t_pool = g.t_conn;
                g.hbar = g.t_conn;
                g
            })
            .collect();
        let cache_value = kv_stock.as_ref().map(|k| k.stock);
        let kv_svc_s = kv_stock.as_ref().map_or(0.0, |k| {
            if k.decr {
                k.cmd.mean_s
            } else {
                k.script.mean_s
            }
        });
        let exp_cfg = topo.expiry.as_ref().map(|e| &e.cfg);
        let relays: Vec<RelayFlow> = (0..topo.relays.len())
            .map(|r| RelayFlow::new(r, topo, dt_s, horizon_ticks))
            .collect();
        let queues: Vec<QueueWorkerFlow> = (0..topo.queues.len())
            .map(|q| {
                QueueWorkerFlow::new(
                    q,
                    topo,
                    s,
                    exp_cfg,
                    dt_s,
                    horizon_ticks,
                    max_pay_chaos_s + max_pay_fault_s,
                )
            })
            .collect();
        let reconcilers: Vec<ReconcilerFlow> = (0..topo.reconcilers.len())
            .map(|r| ReconcilerFlow::new(r, topo, dt_s))
            .collect();
        let has_outbox_source = topo.relays.iter().any(|r| r.source == store);
        let has_relay_worker_pays = topo.relays.iter().any(|r| {
            r.source == store
                && topo
                    .workers
                    .iter()
                    .any(|w| w.queue == r.queue && w.payment.is_some())
        });
        let direct_q_pub = vec![0.0; topo.queues.len()];
        Server {
            dt_s,
            horizon_ticks,
            timeout_s,
            timeout_ticks,
            quantum: (timeout_ticks / 100).max(1),
            groups,
            lb_forwarded: lb_share.iter().map(|_| Carry::default()).collect(),
            lb_share,
            store,
            kv_stock,
            split_order_sql,
            kv_lock,
            kv_incr_due: 0.0,
            kv_wait: Wait::default(),
            kv_svc_s,
            kv_busy_frac: 0.0,
            confirm,
            restore,
            dc_delays: client::double_click_s(s),
            dc_mean_s: mean_s(&s.buyers.double_click_delay),
            group_commit: match strategy {
                StockStrategy::GroupCommit {
                    max_batch,
                    max_wait_us,
                } => Some(sql::GroupCommit {
                    max_batch: f64::from(*max_batch),
                    max_wait_s: f64::from(*max_wait_us) / 1e6,
                }),
                _ => None,
            },
            batches: Carry::default(),
            row_per_unit,
            bucketed,
            tso,
            nosql,
            replica_stock: replica.as_ref().map_or(s.skus[0].stock as f64, |r| r.stock),
            replica,
            poolers,
            lock_busy: 0.0,
            deadlock_check_s: deadlock_check_ns(cfg).map(|ns| f64::from(ns) / 1e9),
            hot_row_gate: hot_row_gate(cfg),
            lock_wait_timeout_s: lock_wait_timeout_ms(cfg)
                .map_or(f64::INFINITY, |ms| f64::from(ms) / 1e3),
            race,
            q: 0.0,
            store_chaos_delay_s: 0.0,
            sale_tick: s.sale.as_ref().map_or(0, |sale| {
                (u64::from(sale.start_ms) * crate::model::MS).div_ceil(ns(dt_s)) as usize
            }),
            payment_boxes: topo.payments.iter().map(|(box_ix, _)| *box_ix).collect(),
            store_box: topo.stores[store].box_ix,
            store_disruption: 0,
            store_services: [cost.stmt, cost.commit],
            cost,
            cpu: Station::new(f64::from(cores)),
            global_pool: Station::new(if max_connections.is_finite() {
                max_connections
            } else {
                1e9
            }),
            k8s,
            // Aurora DSQL (OCC) holds no row lock: writes never queue on the row
            lock: Station::new(if rules(cfg).occ { 1e6 } else { 1.0 }),
            occ: rules(cfg).occ,
            max_connections,
            db_connections: 0.0,
            p_ok,
            w_lock: Wait::default(),
            lock_frac: 0.0,
            facts: FlowFacts {
                initial: s.skus[0].stock,
                per_user_limit: s.skus[0].per_user_limit,
                row: s.skus[0].stock as f64,
                truth: s.skus[0].stock as f64,
                cache_value,
                ..FlowFacts::default()
            },
            lost_var: 0.0,
            splits: topo
                .faults
                .iter()
                .enumerate()
                .filter_map(|(i, f)| match f.kind {
                    failcraft_schema::FaultKind::Partition { duration_ms }
                        if f.stores.contains(&store) =>
                    {
                        Some(sql::Split::new(i, f.at_ns, duration_ms, dt_s))
                    }
                    _ => None,
                })
                .collect(),
            early_captured: 0.0,
            confirmed: Carry::default(),
            bot_confirmed: Carry::default(),
            commits: Carry::default(),
            aborts: Carry::default(),
            lock_waits: Carry::default(),
            lock_wait: Carry::default(),
            pay_counts: topo.payments.iter().map(|_| Default::default()).collect(),
            webhook_counts: topo.payments.iter().map(|_| Carry::default()).collect(),
            saga_counts: topo.sagas.iter().map(|_| Default::default()).collect(),
            saga_slots: topo
                .sagas
                .iter()
                .map(|g| {
                    g.cfg.slots.map(|n| SagaSlots {
                        station: Station::new(f64::from(n)),
                        wait_s: 0.0,
                        queue: VecDeque::new(),
                    })
                })
                .collect(),
            expiry_carry: Carry::default(),
            expiry_commits: 0.0,
            relays,
            queues,
            reconcilers,
            has_outbox_source,
            has_relay_worker_pays,
            direct_q_pub,
            outbox_orders_tick: 0.0,
            extra_db_stmts: 0.0,
            extra_db_commits: 0.0,
            recon_cancel_pending: 0.0,
        }
    }

    pub(crate) fn facts(&self) -> &FlowFacts {
        &self.facts
    }

    pub(crate) fn k8s_summary(&self) -> Option<K8sSummary> {
        self.k8s.as_ref().map(K8sFlow::summary)
    }

    /// The F1 digest input: every station backlog, the stock facts and every carry total.
    pub(crate) fn state_bits(&self, out: &mut Vec<u64>) {
        let f = &self.facts;
        let mut push = |v: f64| out.push(v.to_bits());
        for g in &self.groups {
            for v in [
                g.threads.backlog,
                g.pool.backlog,
                g.lock_backlog,
                g.rest_backlog,
                g.hbar,
                g.t_pool,
                g.limited,
            ]
            .into_iter()
            .chain(g.pool_q)
            .chain(g.comp_retry)
            {
                push(v);
            }
            let pending = g
                .pooler_waiting
                .into_iter()
                .chain(g.store_aborts.purchases)
                .chain(g.store_aborts.settlements);
            if pending.clone().any(|mass| mass > 0.0) {
                for mass in pending {
                    push(mass);
                }
            }
            if let Some(attempts) = &g.split_order_attempts {
                for mass in attempts.pool.into_iter().chain(attempts.paused_in_service) {
                    push(mass);
                }
            }
            for (&due, &[confirm, restore]) in &g.settlement_retries {
                push(due as f64);
                push(confirm);
                push(restore);
            }
            if let Some(settlements) = &g.exponential_settlements {
                for tries in &settlements.attempts {
                    for mass in tries.pool.into_iter().chain(tries.paused_in_service) {
                        push(mass);
                    }
                }
                for (&due, orders) in &settlements.scheduled {
                    push(due as f64);
                    for &mass in orders.iter().flatten() {
                        push(mass);
                    }
                }
            }
            for c in g
                .requests
                .iter()
                .chain(&g.errors)
                .chain([&g.retries, &g.pool_wait])
            {
                push(c.total());
            }
        }
        for v in [
            self.cpu.backlog,
            self.lock.backlog,
            self.p_ok,
            self.cost.cpu_wait_s,
            self.replica_stock,
            self.lock_busy,
            self.recon_cancel_pending,
        ] {
            push(v);
        }
        if let Some(t) = &self.tso {
            push(t.station.backlog);
            push(t.wait_s);
        }
        if let Some(rep) = &self.replica {
            rep.state_bits(&mut push);
        }
        if let Some(kv) = &self.kv_stock {
            kv.state_bits(&mut push);
            push(self.kv_incr_due);
        }
        if let Some(sql) = &self.split_order_sql {
            for (txn, checkout, write) in &sql.active {
                push(txn.due as f64);
                push(*checkout as f64);
                match write {
                    SplitOrderWrite::Purchase { attempts, early } => {
                        push(*early);
                        for &mass in attempts {
                            push(mass);
                        }
                    }
                    SplitOrderWrite::Settlement {
                        orders: [confirmed, restored],
                        attempts,
                    } => {
                        push(*confirmed);
                        push(*restored);
                        if let Some(attempts) = attempts {
                            for &mass in attempts.iter().flatten() {
                                push(mass);
                            }
                        }
                    }
                }
            }
        }
        if let Some(kvl) = &self.kv_lock {
            push(kvl.cmd_station.backlog);
            push(kvl.lock_station.backlog);
        }
        for pl in &self.poolers {
            pl.state_bits(&mut push);
        }
        for v in [
            f.created,
            f.confirmed,
            f.restored,
            f.row,
            f.truth,
            f.false_sold_out,
            f.duplicates,
            f.over_limit,
            f.late_captures,
            self.lost_var,
            self.early_captured,
        ] {
            push(v);
        }
        for split in &self.splits {
            split.state_bits(&mut push);
        }
        for grp in &self.groups {
            if let Some(stage) = &grp.pay {
                stage.state_bits(&mut push);
            }
            push(grp.replicas);
            push(grp.overflow_errs.total());
            push(grp.bad_release_errs.total());
        }
        if let Some(k8s) = &self.k8s {
            k8s.state_bits(&mut push);
        }
        for r in &self.relays {
            r.state_bits(&mut push);
        }
        for q in &self.queues {
            q.state_bits(&mut push);
        }
        for r in &self.reconcilers {
            push(r.stock_c.total());
            push(r.refund_c.total());
            if let Some(sql) = &r.sql {
                push(r.cancel_c.total());
                push(r.confirm_c.total());
                sql.state_bits(&mut push);
            }
        }
        let carries = [
            &self.confirmed,
            &self.commits,
            &self.aborts,
            &self.lock_waits,
            &self.lock_wait,
            &self.expiry_carry,
        ];
        for c in carries
            .into_iter()
            .chain(self.group_commit.as_ref().map(|_| &self.batches))
            .chain(&self.lb_forwarded)
            .chain(self.pay_counts.iter().flatten())
            .chain(&self.webhook_counts)
            .chain(self.saga_counts.iter().flatten())
        {
            push(c.total());
        }
        for slots in self.saga_slots.iter().flatten() {
            push(slots.station.backlog);
        }
    }

    /// Fire timers of primaries still waiting for a checkout thread before routing this tick.
    pub(super) fn refresh_queued(&mut self, k: usize, client: &mut Client) {
        for grp in &mut self.groups {
            let (Some(queue), Some(clocks)) = (&mut grp.buyer_visits, &mut grp.clocks) else {
                continue;
            };
            let Some(mut due) = queue.refresh_due.remove(&k) else {
                continue;
            };
            due.sort_unstable();
            due.dedup();
            for (tick, class) in due {
                if let Some(visits) = queue.waiting.get(&tick)
                    && let Some(clocks) = clocks.arrivals.get_mut(&tick)
                {
                    client.refresh_while_queued(
                        k,
                        tick as usize,
                        class,
                        &mut clocks[class],
                        &visits[class],
                    );
                }
                let start = grp
                    .dc_wait
                    .partition_point(|replay| replay.sent_tick < tick as usize);
                for replay in grp
                    .dc_wait
                    .iter_mut()
                    .skip(start)
                    .take_while(|replay| replay.sent_tick == tick as usize)
                    .filter(|replay| replay.try_ix == class)
                {
                    client.refresh_while_queued(
                        k,
                        tick as usize,
                        class,
                        &mut replay.clock,
                        &replay.visits,
                    );
                }
            }
        }
    }

    /// An LB with `max_conn_per_backend` sends a request to a backend below its cap. A checkout
    /// whose in-flight requests reached the cap takes only what it serves (`μ`); the rest goes
    /// to the LB's other checkouts in proportion to their nominal shares. When every checkout
    /// is full the arrivals follow the service capacities, as the LB's one FIFO does.
    // shortcut: one tick of lag, and a checkout's capacity is its threads over the last mean
    // hold; upgrade if hold times swing within a tick.
    fn steer_capped_lbs(&mut self, offered: f64) {
        if offered <= 0.0 {
            return;
        }
        let mut lbs: Vec<usize> = self
            .groups
            .iter()
            .filter_map(|g| g.lb_cap.map(|(l, _)| l))
            .collect();
        lbs.sort_unstable();
        lbs.dedup();
        for l in lbs {
            let ix: Vec<usize> = (0..self.groups.len())
                .filter(|&i| self.groups[i].lb_cap.is_some_and(|(x, _)| x == l))
                .collect();
            if ix.len() < 2 {
                continue;
            }
            // capacity of each group in shares of the offered load, and whether it is full
            let mu_full: Vec<(f64, bool)> = ix
                .iter()
                .map(|&i| {
                    let g = &self.groups[i];
                    let cap = g.lb_cap.map_or(f64::INFINITY, |(_, c)| c);
                    let hold = g.hbar.max(g.base_app_mean).max(1e-9);
                    let mu = g.replicas * g.threads.servers.min(cap) * self.dt_s / hold / offered;
                    let queue_room = (cap - g.base_threads).max(0.0);
                    let full = g.threads.backlog > 1e-9 && g.threads.backlog >= queue_room - 1e-9;
                    (mu, full)
                })
                .collect();
            let nominal: Vec<f64> = ix.iter().map(|&i| self.groups[i].nominal_share).collect();
            let total: f64 = nominal.iter().sum();
            let mut shares = nominal.clone();
            let free_nominal: f64 = (0..ix.len())
                .filter(|&j| !mu_full[j].1)
                .map(|j| nominal[j])
                .sum();
            if free_nominal <= 0.0 {
                let mu_sum: f64 = mu_full.iter().map(|m| m.0).sum();
                if mu_sum > 0.0 {
                    for (s, m) in shares.iter_mut().zip(&mu_full) {
                        *s = total * m.0 / mu_sum;
                    }
                }
            } else {
                let mut spare = 0.0;
                for j in 0..ix.len() {
                    if mu_full[j].1 && nominal[j] > mu_full[j].0 {
                        shares[j] = mu_full[j].0;
                        spare += nominal[j] - mu_full[j].0;
                    }
                }
                for j in 0..ix.len() {
                    if !mu_full[j].1 {
                        shares[j] += spare * nominal[j] / free_nominal;
                    }
                }
            }
            for (&i, s) in ix.iter().zip(shares) {
                self.groups[i].share = s;
            }
        }
    }

    /// Integrates tick `k`: threads and pools per checkout, then the store's row lock and CPU,
    /// then the client outcomes of the requests threads started, then replays.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(
        &mut self,
        k: usize,
        sends: Sends,
        client: &mut Client,
        room_tickets: Option<&RoomTickets>,
        faults: &super::faults::Timeline,
        m: &mut Metrics,
        h: &Handles,
    ) {
        self.steer_capped_lbs(sends.total());
        let mut eff_sends = sends.clone();
        let mut sid_over = vec![0.0; self.groups.len()];
        let mut k8s_zero_reps = vec![0.0; self.groups.len()];
        let mut resets = vec![0.0; self.groups.len()];
        let mut bad_release = vec![0.0; self.groups.len()];
        let mut pass_fraction = vec![1.0; self.groups.len()];
        if let Some(k8s) = &mut self.k8s {
            let co_ch = k8s.checkout_chaos();
            let st_ch = k8s.store_chaos();
            let pay_ch = k8s.payment_chaos();
            self.store_chaos_delay_s = st_ch.delay_s;
            for grp in &mut self.groups {
                // Exact arms the statement timeout before it schedules delayed delivery.
                grp.store_link_timeout = self.kv_stock.is_none()
                    && st_ch.min_delay_ns > 0
                    && st_ch.min_delay_ns >= ns(grp.db_timeout_s);
            }

            let tot_inflow: f64 = sends.full.iter().sum::<f64>()
                + sends.double_click
                + sends.bot
                + sends.orphaned[0]
                + sends.orphaned[2];
            let avg_lat: f64 = self
                .groups
                .iter()
                .map(|g| g.share * (g.hbar + g.thread_wait))
                .sum();
            let avg_err: f64 = if self.groups.iter().any(|g| g.replicas <= 0.0) {
                1.0
            } else {
                self.groups
                    .iter()
                    .map(|g| {
                        let bad = k8s.canary_fail_prob(g.checkout_ix, k);
                        g.share * (g.pool_frac + g.checkout_chaos_fail + bad).min(1.0)
                    })
                    .sum()
            };
            let amp = k8s.step_http_retries(k, tot_inflow, avg_lat, avg_err, m, h);
            if amp > 1.0 {
                for f in &mut eff_sends.full {
                    *f *= amp;
                }
                eff_sends.double_click *= amp;
                eff_sends.first_lottery_click *= amp;
                for mass in &mut eff_sends.prior_checkout {
                    *mass *= amp;
                }
                eff_sends.bot *= amp;
                eff_sends.prior_bot_checkout = eff_sends.prior_bot_checkout.map(|mass| mass * amp);
                eff_sends.orphan_bots *= amp;
                eff_sends.orphaned[0] *= amp;
                eff_sends.orphaned[2] *= amp;
                for ix in [0, 2] {
                    eff_sends.orphan_rooms[ix] *= amp;
                    eff_sends.orphan_expiry[ix] *= amp;
                }
            }
            for (grp, reset_share) in self.groups.iter_mut().zip(&mut resets) {
                grp.amp = amp;
                if let Some((replicas, stale)) = k8s.checkout_capacity(grp.checkout_ix, k) {
                    // Queues are per replica: keep their total mass when the count changes.
                    if grp.replicas > 0.0 && replicas > 0.0 && replicas != grp.replicas {
                        let f = grp.replicas / replicas;
                        grp.threads.backlog *= f;
                        grp.pool.backlog *= f;
                        grp.queue.scale(f);
                        grp.pool_q = grp.pool_q.map(|q| q * f);
                        grp.arrived *= f;
                        grp.begun *= f;
                    }
                    grp.replicas = replicas;
                    *reset_share = stale;
                }
                grp.app_cpu_scale = k8s.app_cpu_scale(grp.checkout_ix);
                grp.app.mean_s = grp.base_app_mean * grp.app_cpu_scale;
                grp.checkout_chaos_delay_s = co_ch.delay_s;
                grp.checkout_chaos_fail = co_ch.fail_prob;
                if let Some(stage) = &mut grp.pay {
                    stage.chaos_delay_s = pay_ch.delay_s;
                    stage.chaos_fail_prob = pay_ch.fail_prob;
                }
            }
            for qf in &mut self.queues {
                for w in &mut qf.workers {
                    if let Some(stage) = &mut w.pay {
                        stage.chaos_delay_s = pay_ch.delay_s;
                        stage.chaos_fail_prob = pay_ch.fail_prob;
                    }
                }
            }
            // Recompute pool capacities for dynamically scaled replicas
            let non_pooler_total: f64 = self
                .groups
                .iter()
                .filter(|g| g.pooler.is_none())
                .map(|g| g.replicas * g.base_pool_size)
                .sum();
            let non_pooler_reps: f64 = self
                .groups
                .iter()
                .filter(|g| g.pooler.is_none())
                .map(|g| g.replicas)
                .sum();
            let dyn_gated = non_pooler_total > self.max_connections;
            let dyn_unconnected =
                if self.max_connections.is_finite() && non_pooler_reps > self.max_connections {
                    (1.0 - self.max_connections / non_pooler_reps).clamp(0.0, 1.0)
                } else {
                    0.0
                };
            for grp in &mut self.groups {
                if grp.pooler.is_none() {
                    grp.gated = dyn_gated;
                    grp.unconnected_frac = dyn_unconnected;
                    let ps = if dyn_gated && non_pooler_total > 0.0 {
                        (self.max_connections * grp.base_pool_size / non_pooler_total)
                            .min(grp.base_pool_size)
                    } else {
                        grp.base_pool_size
                    };
                    grp.pool.servers = ps.max(0.0);
                    grp.pool_bypass = !dyn_gated && grp.base_threads <= ps;
                }
            }
            // Apply sidecar concurrency gate
            let full = eff_sends.full.iter().sum::<f64>() + eff_sends.bot + eff_sends.orphaned[0];
            let replay = eff_sends.replay.iter().sum::<f64>() + eff_sends.orphaned[1];
            let double_click = eff_sends.double_click + eff_sends.orphaned[2];
            let offered_total = full + replay + double_click;
            for (g, grp) in self.groups.iter_mut().enumerate() {
                let offered = offered_total * grp.share;
                resets[g] *= offered;
                if grp.replicas > 0.0 {
                    bad_release[g] = k8s.step_canary(grp.checkout_ix, k, offered - resets[g], m, h);
                }
                let g_in = offered - resets[g] - bad_release[g];
                if grp.replicas <= 0.0 {
                    k8s_zero_reps[g] = g_in;
                    grp.sidecar_extra_s = 0.0;
                } else {
                    let full_hold = grp.hbar.max(grp.base_app_mean);
                    let double_click_hold = if grp.idempotency {
                        (full_hold - self.dc_mean_s).max(0.0)
                    } else {
                        full_hold
                    };
                    let hold = if offered_total > 0.0 {
                        (full * full_hold + double_click * double_click_hold) / offered_total
                    } else {
                        full_hold
                    };
                    // As Exact's outlier detection: resets, bad releases and app errors.
                    let app_err = (grp.pool_frac + grp.checkout_chaos_fail).min(1.0);
                    let pod_err = if offered > 0.0 {
                        (resets[g] + bad_release[g] + g_in * app_err) / offered
                    } else {
                        0.0
                    };
                    let (_adm, ovf, sc_lat) = k8s.step_sidecar(
                        grp.checkout_ix,
                        g_in,
                        pod_err,
                        (hold, grp.thread_wait),
                        k,
                        m,
                        h,
                    );
                    sid_over[g] = ovf;
                    grp.sidecar_extra_s = sc_lat;
                }
            }
        }
        let total = sends.total();
        for (l, (share, carry)) in self.lb_share.iter().zip(&mut self.lb_forwarded).enumerate() {
            add_counter(m, h.lb_forwarded[l], carry, total * share);
        }
        if let Some(kv) = &mut self.kv_stock {
            kv.apply_failover_and_lag(k, m, h);
        }
        if let Some(rep) = &mut self.replica {
            self.replica_stock = rep.step(k, self.horizon_ticks, self.facts.row);
            rep.failover(k, self.facts.row, m, h.stores[self.store].lost_writes);
            if let Some(lag_id) = h.stores[self.store].replica_lag {
                m.set_gauge(lag_id, rep.lag_ns);
            }
        }
        let mut kv_res = if self.kv_stock.is_some() {
            Vec::with_capacity(self.groups.len())
        } else {
            Vec::new()
        };
        self.expiry_commits = 0.0;
        self.outbox_orders_tick = 0.0;
        let store_fault = faults.effect(self.store_box);
        self.settle_split_orders(k, store_fault, faults, m, h);
        let models_split_order = self.split_order_sql.is_some();
        let next_store_interrupt_s = if self.poolers.is_empty() && !models_split_order {
            f64::INFINITY
        } else {
            faults.time_to_interruption_s(self.store_box)
        };
        let interrupted = store_fault.disruption != self.store_disruption;
        if interrupted {
            self.store_disruption = store_fault.disruption;
            self.lock.backlog = 0.0;
            self.lock_busy = 0.0;
            self.cpu.backlog = 0.0;
            self.cost.cpu_wait_s = 0.0;
            self.db_connections = 0.0;
            self.global_pool.backlog = 0.0;
            for pooler in &mut self.poolers {
                pooler.servers.backlog = 0.0;
            }
        }
        let delay_s = store_fault.delay_ns.saturating_sub(store_fault.pause_ns) as f64 / 1e9;
        let pause_s = store_fault.pause_ns as f64 / 1e9;
        let delayed = |svc: Service| {
            let mean_s = svc.mean_s + delay_s;
            Service {
                mean_s,
                scv: if delay_s == 0.0 {
                    svc.scv
                } else {
                    var(svc) / (mean_s * mean_s)
                },
            }
        };
        self.cost.stmt = delayed(self.store_services[0]);
        self.cost.commit = delayed(self.store_services[1]);
        let has_kv_stock = self.kv_stock.is_some();
        let mut buyer_routed = 0.0;
        for (g, grp) in self.groups.iter_mut().enumerate() {
            let buyer_start = buyer_routed;
            buyer_routed += grp.share;
            grp.store_down = store_fault.down
                || grp
                    .pooler
                    .is_some_and(|p| faults.effect(self.poolers[p].box_ix).down);
            grp.unavailable = 0.0;
            grp.comp_unavailable = 0.0;
            if let (Some(pay), Some(stage)) = (grp.payment, grp.pay.as_mut()) {
                let retry = if let Some(settlements) = &mut grp.exponential_settlements {
                    settlements.begin_tick(k)
                } else {
                    grp.settlement_retries.remove(&k).unwrap_or_default()
                };
                for (pending, orders) in grp.comp_retry.iter_mut().zip(retry) {
                    *pending += orders;
                }
                stage.apply_fault(faults, self.payment_boxes[pay]);
            }
            self.cost.app = grp.app;
            grp.ok = walk(grp.purchase, &self.cost, grp.count_orders, false);
            if self.has_outbox_source {
                grp.ok.stmts += 1.0;
                grp.ok.mean += self.cost.stmt.mean_s + self.cost.cpu_wait_s;
            }
            grp.so = walk(grp.purchase, &self.cost, grp.count_orders, true);
            // A pause delays a purchase until the store resumes, once per transaction.
            grp.ok.mean += pause_s;
            grp.so.mean += pause_s;
            grp.cf = walk(self.confirm, &self.cost, false, false);
            grp.rs = walk(self.restore, &self.cost, false, false);
            if self.store_chaos_delay_s > 0.0 {
                let d = self.store_chaos_delay_s;
                grp.ok.mean += (grp.ok.stmts + grp.ok.commits) * d;
                grp.so.mean += (grp.so.stmts + grp.so.commits) * d;
                grp.cf.mean += (grp.cf.stmts + grp.cf.commits) * d;
                grp.rs.mean += (grp.rs.stmts + grp.rs.commits) * d;
                grp.ok.hold += (grp.ok.stmts + grp.ok.commits) * d;
                grp.so.hold += (grp.so.stmts + grp.so.commits) * d;
                grp.cf.hold += (grp.cf.stmts + grp.cf.commits) * d;
                grp.rs.hold += (grp.rs.stmts + grp.rs.commits) * d;
            }
            // payments due now (F9, D15): provider captures/errors/unknowns/webhooks & order confirms/restores
            if let (Some(pay), Some(stage)) = (grp.payment, grp.pay.as_mut()) {
                stage.apply_expiry_fault(faults);
                let d = stage.due(k);
                let (ids, c) = (&h.payments[pay], &mut self.pay_counts[pay]);
                add_counter(m, ids[CAPTURED], &mut c[CAPTURED], d.pay_captured);
                add_counter(m, ids[FAILED], &mut c[FAILED], d.pay_failed);
                add_counter(m, ids[PAY_TIMEOUT], &mut c[PAY_TIMEOUT], d.pay_timed_out);
                add_counter(m, ids[PAY_ERROR], &mut c[PAY_ERROR], d.pay_errors);
                add_counter(m, ids[RATE_LIMITED], &mut c[RATE_LIMITED], d.rate_limited);
                add_counter(m, ids[UNKNOWN], &mut c[UNKNOWN], d.unknown);
                add_counter(m, ids[PENDING], &mut c[PENDING], d.pending);
                add_counter(m, ids[REFUNDED], &mut c[REFUNDED], d.refunded);
                add_counter(m, ids[REPLAY], &mut c[REPLAY], d.replays);
                if let Some(sg) = grp.saga {
                    let sc = &mut self.saga_counts[sg];
                    add_counter(m, h.sagas[sg][0], &mut sc[0], d.replays + d.outage_retries);
                    add_counter(m, h.sagas[sg][1], &mut sc[1], d.restored);
                }
                add_counter(
                    m,
                    h.webhooks[pay],
                    &mut self.webhook_counts[pay],
                    d.webhooks,
                );
                self.facts.late_captures = (self.facts.late_captures + d.late_cap_delta).max(0.0);
                if stage.has_expiry && d.expired > 0.0 {
                    self.facts.truth += d.expired;
                    if has_kv_stock {
                        self.kv_incr_due += d.expired;
                    } else {
                        self.facts.row += d.expired;
                    }
                    self.expiry_commits += d.expiry_txn;
                    if let Some(exp_id) = h.expiry {
                        add_counter(m, exp_id, &mut self.expiry_carry, d.expired);
                    }
                }
                self.early_captured += d.early_confirmed;
                let inv = grp.inv_replicas();
                grp.comp_retry[0] += d.confirmed * inv;
                grp.comp_retry[1] += d.restored * inv;
                if let Some(settlements) = &mut grp.exponential_settlements {
                    settlements.start([d.confirmed * inv, d.restored * inv]);
                }
            }
            grp.comp_in = grp.comp_retry;
            if interrupted {
                grp.interrupt_store_waiters(k, models_split_order);
                let aborted =
                    grp.finish_predicted_store_aborts(k, self.horizon_ticks, m, &h.checkouts[g]);
                add_counter(m, h.stores[self.store].abort, &mut self.aborts, aborted);
            }
            let discarded = sid_over[g] + resets[g] + k8s_zero_reps[g] + bad_release[g];
            if discarded > 0.0 {
                let reject_s = self.k8s.as_ref().map_or(0.0, |k8s| {
                    k8s.proxy_reject_s(grp.checkout_ix) + k8s.retry_wait_s
                });
                let ov = sid_over[g];
                let hc = &h.checkouts[g];
                if ov > 0.0 {
                    add_counter(m, hc.errors[OVERFLOW], &mut grp.overflow_errs, ov);
                }
                add_counter(
                    m,
                    hc.errors[crate::metrics::RESET],
                    &mut grp.endpoint_resets,
                    resets[g],
                );
                if bad_release[g] > 0.0 {
                    add_counter(
                        m,
                        hc.errors[crate::metrics::BAD_RELEASE],
                        &mut grp.bad_release_errs,
                        bad_release[g],
                    );
                }
                let ix = outcome_ix(Outcome::Error);
                add_counter(m, hc.requests[ix], &mut grp.requests[ix], discarded);
                let tot_in = eff_sends.total() * grp.share;
                let drop_frac = if tot_in > 0.0 {
                    (discarded / tot_in).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                pass_fraction[g] = 1.0 - drop_frac;
                let inv_amp = 1.0 / grp.amp.max(1.0);
                let bot = eff_sends.live_bots() * grp.share * drop_frac * inv_amp;
                if bot > 0.0 {
                    client.bot_result(outcome_ix(Outcome::Error), bot, m, h);
                    for visit in eff_sends
                        .bot_visits
                        .iter()
                        .filter(|visit| !visit.timed_out && visit.issued_share.is_none())
                    {
                        if let Some(part) = visit.slice(buyer_start, grp.share * drop_frac) {
                            client.bot_checkout_response(k, reject_s, part, Some(Outcome::Error));
                        }
                    }
                }
                for try_ix in 0..MAX_TRIES {
                    let demand = eff_sends.full[try_ix] * inv_amp + eff_sends.replay[try_ix];
                    let m_try = demand * grp.share * drop_frac;
                    if m_try > 0.0 {
                        let visits = if grp.buyer_visits.is_some() {
                            eff_sends
                                .draw_visits
                                .iter()
                                .filter(|v| v.live_try(try_ix))
                                .filter_map(|v| v.slice(buyer_start, grp.share * drop_frac))
                                .collect()
                        } else {
                            Vec::new()
                        };
                        client.respond_with_visits(
                            k,
                            try_ix,
                            m_try,
                            eff_sends.early,
                            Outcome::Error,
                            reject_s,
                            eff_sends.clock(try_ix),
                            m,
                            h,
                            &visits,
                        );
                    }
                }
                let m_dc = eff_sends.double_click * grp.share * drop_frac * inv_amp;
                if m_dc > 0.0 {
                    client.respond(
                        k,
                        MAX_TRIES,
                        m_dc,
                        eff_sends.early,
                        Outcome::Error,
                        reject_s,
                        eff_sends.clock(MAX_TRIES),
                        m,
                        h,
                    );
                }
            }
            let mut g_sends = eff_sends.clone();
            if grp.bot_admissions.is_some() {
                let start = buyer_start + grp.share * (1.0 - pass_fraction[g]);
                let share = grp.share * pass_fraction[g];
                for visits in g_sends
                    .bot_checkout_visits
                    .iter_mut()
                    .chain([&mut g_sends.bot_visits])
                {
                    visits.retain_mut(|visit| {
                        if let Some(part) = visit.slice(start, share) {
                            *visit = part;
                            true
                        } else {
                            false
                        }
                    });
                }
            }
            if grp.buyer_visits.is_some() {
                let start = buyer_start + grp.share * (1.0 - pass_fraction[g]);
                let share = grp.share * pass_fraction[g];
                g_sends.draw_visits.retain_mut(|visit| {
                    if let Some(part) = visit.slice(start, share) {
                        *visit = part;
                        true
                    } else {
                        false
                    }
                });
            }
            for full in &mut g_sends.full {
                *full *= pass_fraction[g];
            }
            g_sends.double_click *= pass_fraction[g];
            g_sends.first_lottery_click *= pass_fraction[g];
            for mass in &mut g_sends.prior_checkout {
                *mass *= pass_fraction[g];
            }
            g_sends.bot *= pass_fraction[g];
            g_sends.prior_bot_checkout = g_sends
                .prior_bot_checkout
                .map(|mass| mass * pass_fraction[g]);
            g_sends.orphan_bots *= pass_fraction[g];
            g_sends.orphaned = g_sends.orphaned.map(|mass| mass * pass_fraction[g]);
            g_sends.orphan_rooms = g_sends.orphan_rooms.map(|mass| mass * pass_fraction[g]);
            g_sends.orphan_expiry = g_sends
                .orphan_expiry
                .map(|expiry| expiry * pass_fraction[g]);
            grp.admit(
                k,
                &g_sends,
                self.quantum,
                self.timeout_ticks,
                self.timeout_s,
                self.dt_s,
                !grp.reject_before_start || k >= self.sale_tick,
                room_tickets,
                client,
                m,
                h,
            );
            if grp.reject_before_start && k < self.sale_tick {
                let started = std::mem::take(&mut grp.started);
                grp.not_started(k, &started, None, client, m, h);
            }
            grp.pre_sold_out = [0.0; N];
            grp.direct_pub_ok = [0.0; N];
            if self.kv_stock.is_some() {
                let mut row = [0.0; KV_CLASSES];
                for (dst, &src) in row.iter_mut().zip(&grp.started) {
                    *dst = src * grp.replicas;
                }
                kv_res.push(row);
                grp.started = [0.0; N];
            } else if grp.stock_check != StockCheck::None {
                let empty = match grp.stock_check {
                    StockCheck::Primary => self.facts.row <= 0.5,
                    StockCheck::Replica => self.replica_stock <= 0.5,
                    StockCheck::None => false,
                };
                if empty {
                    grp.pre_sold_out = grp.started;
                    grp.started = [0.0; N];
                    if self.facts.truth > 0.5 {
                        let pre_mass: f64 = grp.pre_sold_out.iter().sum::<f64>() * grp.replicas;
                        self.facts.false_sold_out += pre_mass;
                    }
                }
            }
        }
        if let Some(kv) = &mut self.kv_stock {
            let incr = self.kv_incr_due;
            self.kv_incr_due = 0.0;
            let kv_out = kv.step(k, &kv_res, incr, self.dt_s, m, h);
            self.kv_wait = kv_out.wait;
            self.kv_svc_s = if kv.decr {
                kv.cmd.mean_s
            } else {
                kv.script.mean_s
            };
            self.facts.row = kv.stock;
            self.facts.cache_value = Some(kv.stock);
            for (g, grp) in self.groups.iter_mut().enumerate() {
                let mut won_tot = 0.0;
                let mut so_tot = 0.0;
                let inv = grp.inv_replicas();
                if let Some(q_ix) = grp.pub_queue {
                    for c in 0..N {
                        let w = kv_out.won[g][c];
                        let s = kv_out.sold_out[g][c];
                        grp.direct_pub_ok[c] = w * inv;
                        grp.pre_sold_out[c] = s * inv;
                        won_tot += w;
                        so_tot += s;
                    }
                    self.direct_q_pub[q_ix] += won_tot;
                } else {
                    for c in 0..N {
                        let w = kv_out.won[g][c];
                        let s = kv_out.sold_out[g][c];
                        grp.started[c] = w * inv;
                        grp.pre_sold_out[c] = s * inv;
                        won_tot += w;
                        so_tot += s;
                    }
                }
                self.facts.truth -= won_tot;
                // truth is the mean of a count of whole units waiting for their `INCR`: a refusal is
                // false when at least one is there (Poisson)
                if so_tot > 0.0 && self.facts.truth > 0.0 {
                    self.facts.false_sold_out += so_tot * (1.0 - libm::exp(-self.facts.truth));
                }
            }
        }
        let mut global_in = 0.0;
        let mut global_held_sum = 0.0;
        for (g, grp) in self.groups.iter_mut().enumerate() {
            grp.connect(k, self.dt_s, m, h.checkouts[g].pool_wait);
            if grp.pooler.is_none() && grp.gated {
                let g_in = (grp.through + grp.pool_timeout) * grp.replicas;
                global_in += g_in;
                global_held_sum += g_in * grp.t_pool;
            }
        }
        if global_in > 0.0 && self.max_connections.is_finite() {
            let g_svc = Service {
                mean_s: global_held_sum / global_in,
                scv: 1.0,
            };
            let rg = self.global_pool.step(global_in, g_svc, self.dt_s, None);
            let global_refused = self.global_pool.backlog + rg.served * rg.wait.p_wait;
            self.global_pool.backlog = 0.0;
            let ref_frac = (global_refused / global_in).clamp(0.0, 1.0);
            if ref_frac > 0.0 {
                for grp in self
                    .groups
                    .iter_mut()
                    .filter(|g| g.pooler.is_none() && g.gated)
                {
                    let drop_thr = grp.through * ref_frac;
                    grp.through -= drop_thr;
                    grp.refused += drop_thr;
                    if let Some(attempts) = &mut grp.split_order_attempts {
                        attempts.fail_ready(ref_frac);
                    }
                    if let Some(settlements) = &mut grp.exponential_settlements {
                        for tries in &mut settlements.attempts {
                            tries.fail_ready(ref_frac);
                        }
                    }
                    let drop_c = grp.conf_thr * ref_frac;
                    let drop_r = grp.rest_thr * ref_frac;
                    grp.conf_thr -= drop_c;
                    grp.rest_thr -= drop_r;
                    grp.comp_refused += (drop_c + drop_r) * grp.replicas;
                    grp.comp_retry[0] += drop_c;
                    grp.comp_retry[1] += drop_r;
                    grp.pool_frac = 1.0 - (1.0 - grp.pool_frac) * (1.0 - ref_frac);
                }
            }
        } else {
            self.global_pool.backlog = 0.0;
        }
        for (p, pl) in self.poolers.iter_mut().enumerate() {
            let mut inflow = 0.0;
            let mut total = 0.0;
            let mut held_sum = 0.0;
            let mut patience_num = 0.0;
            for grp in self.groups.iter().filter(|g| g.pooler == Some(p)) {
                let incoming =
                    [grp.through, grp.conf_thr, grp.rest_thr].map(|mass| mass * grp.replicas);
                inflow += incoming.iter().sum::<f64>();
                let [purchases, confirms, restores] =
                    std::array::from_fn(|a| incoming[a] + grp.pooler_waiting[a]);
                let g_total = purchases + confirms + restores;
                total += g_total;
                held_sum +=
                    purchases * grp.t_conn + confirms * grp.cf.mean + restores * grp.rs.mean;
                let ps = (grp.db_timeout_s - grp.w_pool.mean_s()).max(0.0);
                patience_num += g_total * ps;
            }
            let t_txn = if total > 0.0 { held_sum / total } else { 0.0 };
            let pat = if total > 0.0 {
                patience_num / total
            } else {
                0.0
            };
            let ps = pl.step(
                inflow,
                Service {
                    mean_s: t_txn,
                    scv: 1.0,
                },
                self.dt_s,
                pat,
                m,
                &h.poolers[p],
            );
            for grp in self.groups.iter_mut().filter(|g| g.pooler == Some(p)) {
                let inv_rep = grp.inv_replicas();
                let incoming = [grp.through, grp.conf_thr, grp.rest_thr];
                let [purchases, confirms, restores] =
                    std::array::from_fn(|a| incoming[a] * grp.replicas + grp.pooler_waiting[a]);
                grp.pool_timeout += purchases * inv_rep * ps.timeout_frac;
                grp.refused += purchases * inv_rep * ps.refused_frac;
                grp.comp_timeout += (confirms + restores) * ps.timeout_frac;
                grp.comp_refused += (confirms + restores) * ps.refused_frac;
                grp.comp_retry[0] += confirms * inv_rep * (ps.timeout_frac + ps.refused_frac);
                grp.comp_retry[1] += restores * inv_rep * (ps.timeout_frac + ps.refused_frac);
                grp.through = purchases * inv_rep * ps.through_frac;
                grp.conf_thr = confirms * inv_rep * ps.through_frac;
                grp.rest_thr = restores * inv_rep * ps.through_frac;
                grp.pooler_waiting =
                    [purchases, confirms, restores].map(|mass| mass * ps.waiting_frac);
                let accepted = ps.through_frac + ps.waiting_frac;
                grp.pool_frac = 1.0 - (1.0 - grp.pool_frac) * accepted.min(1.0);
                grp.w_pool.fluid_s += ps.wait.fluid_s;
                if ps.wait.cond_mean_s > grp.w_pool.cond_mean_s {
                    grp.w_pool.p_wait = ps.wait.p_wait;
                    grp.w_pool.cond_mean_s = ps.wait.cond_mean_s;
                }
            }
        }
        for grp in &mut self.groups {
            grp.stmt_timeout = 0.0;
            if grp.store_link_timeout {
                grp.stmt_timeout = std::mem::take(&mut grp.through);
                if let Some(attempts) = &mut grp.split_order_attempts {
                    attempts.fail_ready(1.0);
                }
                if let Some(settlements) = &mut grp.exponential_settlements {
                    for tries in &mut settlements.attempts {
                        tries.fail_ready(1.0);
                    }
                }
                let confirm = std::mem::take(&mut grp.conf_thr);
                let restore = std::mem::take(&mut grp.rest_thr);
                grp.comp_timeout += (confirm + restore) * grp.replicas;
                grp.comp_retry[0] += confirm;
                grp.comp_retry[1] += restore;
            }
            grp.predict_store_aborts(next_store_interrupt_s, models_split_order);
        }
        if store_fault.pause_ns > 0 {
            let cpu_slots = self.cpu.servers;
            let mut waiting = self.cpu.backlog;
            let mut occupied = 0.0;
            for grp in &mut self.groups {
                grp.pause_store(k, self.dt_s, cpu_slots * grp.share * grp.inv_replicas());
                waiting += grp.paused_waiting_mass * grp.replicas + grp.lock_backlog;
                occupied += grp.paused_in_service.iter().sum::<f64>() * grp.replicas;
            }
            self.w_lock = Wait::default();
            self.lock_frac = 0.0;
            self.q = 0.0;
            let sh = &h.stores[self.store];
            m.set_gauge(sh.queue_depth, waiting);
            m.set_gauge(sh.cpu_busy, occupied);
        } else {
            for grp in &mut self.groups {
                let [purchases, confirms, restores] = grp.resume_store();
                grp.through += purchases;
                grp.conf_thr += confirms;
                grp.rest_thr += restores;
            }
            self.db(k, store_fault, m, h);
        }
        self.step_async(k, faults, m, h);
        for g in 0..self.groups.len() {
            let failed =
                self.groups[g].errors_and_retries(k, self.horizon_ticks, m, &h.checkouts[g]);
            if models_split_order {
                self.facts.truth += failed;
                self.kv_incr_due += failed;
            }
            let group = &mut self.groups[g];
            if models_split_order && group.payment.is_some() {
                let settlement = std::mem::take(&mut group.comp_retry);
                if let Some(settlements) = &mut group.exponential_settlements {
                    settlements.schedule_failures(k);
                } else {
                    group.retry_settlement(k, settlement);
                }
            }
            self.respond(k, g, client, faults, m, h);
        }
        let mix = client.replay_mix();
        let dc_mix = client.double_click_mix();
        let (dt, timeout_s, timeout_ticks) = (self.dt_s, self.timeout_s, self.timeout_ticks);
        let mut bot_routed = 0.0;
        for (g, grp) in self.groups.iter_mut().enumerate() {
            let hc = &h.checkouts[g];
            let bot_start = bot_routed;
            bot_routed += grp.share;
            let rejected = grp.share * (1.0 - pass_fraction[g]);
            let admitted = grp.share * pass_fraction[g];
            let admitted_bot_start = bot_start + rejected;
            if grp.reject_before_start && k < self.sale_tick {
                let mut repeat = [0.0; N];
                let share = grp.share * pass_fraction[g] * grp.inv_replicas();
                for a in 1..MAX_TRIES {
                    repeat[2 * a] = sends.replay[a] * share;
                }
                if grp.idempotency {
                    for (a, mass) in sends.prior_checkout.into_iter().enumerate() {
                        repeat[2 * a] += mass * share;
                    }
                    repeat[2 * DC] =
                        (sends.double_click - sends.first_lottery_click).max(0.0) * share;
                    repeat[2 * BOT] = sends.prior_bot_checkout[0] * share;
                    repeat[2 * BOT_ORPHAN] = sends.prior_bot_checkout[1] * share;
                }
                let visits = if grp.buyer_visits.is_some() {
                    let start = bot_start + grp.share * (1.0 - pass_fraction[g]);
                    let share = grp.share * pass_fraction[g];
                    sends
                        .draw_visits
                        .iter()
                        .filter(|visit| visit.replay && !visit.timed_out)
                        .filter_map(|visit| visit.slice(start, share))
                        .collect()
                } else {
                    Vec::new()
                };
                grp.not_started(k, &repeat, Some((&sends, &visits)), client, m, h);
                let wait = grp.thread_wait + grp.sidecar_extra_s;
                let budget = (timeout_s - sends.bot_edge_s).max(0.0);
                if let Some(room) = &grp.bot_admissions {
                    for &(part, _) in &room.started {
                        client.bot_checkout_response(k, 0.0, part, Some(Outcome::NotStarted));
                    }
                }
                let visits = if grp.bot_admissions.is_some() {
                    if grp.idempotency {
                        &sends.bot_checkout_visits[1][..]
                    } else {
                        &[]
                    }
                } else {
                    &sends.bot_visits
                };
                for visit in visits
                    .iter()
                    .filter(|visit| !visit.timed_out && visit.issued_share.is_none())
                {
                    if let Some(part) = visit.slice(admitted_bot_start, admitted) {
                        let outcome = (wait <= budget).then_some(Outcome::NotStarted);
                        client.bot_checkout_response(k, wait.min(budget), part, outcome);
                    }
                }
                continue;
            }
            if grp.verify_room {
                let now_s = k as f64 * dt;
                let blocked = sends.orphaned[1] - sends.seated_orphans(1, now_s)
                    + if grp.idempotency {
                        sends.orphaned[2] - sends.seated_orphans(2, now_s)
                    } else {
                        0.0
                    };
                let ix = checkout_outcome_ix(Outcome::Blocked).expect("checkout records blocked");
                add_counter(
                    m,
                    hc.requests[ix],
                    &mut grp.requests[ix],
                    blocked * grp.share * pass_fraction[g],
                );
            }
            let verify_room = grp.verify_room;
            let draw_token_until_ns = grp.draw_token_until_ns;
            let bot_mix = grp.bot_replay_mix;
            if let Some(room) = &grp.bot_admissions {
                for &(visit, budget) in &room.started {
                    bot_checkout_feedback(
                        client,
                        k,
                        visit,
                        grp.hbar + grp.sidecar_extra_s,
                        budget,
                        bot_mix,
                    );
                }
            }
            let buyer_replay_mix = grp
                .buyer_visits
                .as_ref()
                .and_then(|visits| visits.replay_mix);
            for (class, visits) in sends.bot_checkout_visits.iter().enumerate() {
                if visits.is_empty() || grp.bot_admissions.is_some() {
                    continue;
                }
                let wait = grp.thread_wait + grp.sidecar_extra_s;
                let budget = (timeout_s - sends.bot_edge_s).max(0.0);
                let expired = draw_token_expired(draw_token_until_ns[1], k as f64 * dt + wait);
                let latency = if expired {
                    wait
                } else if class == 1 && grp.idempotency && sends.prior_bot_checkout[0] > 0.0 {
                    let owner_age = sends.bot_checkout_age_s[0] / sends.prior_bot_checkout[0];
                    wait.max(grp.hbar - owner_age)
                } else {
                    wait + grp.hbar
                };
                for part in visits
                    .iter()
                    .filter_map(|visit| visit.slice(admitted_bot_start, admitted))
                {
                    if expired && latency <= budget {
                        client.bot_checkout_response(k, latency, part, Some(Outcome::Blocked));
                    } else {
                        bot_checkout_feedback(client, k, part, latency, budget, bot_mix);
                    }
                }
            }
            let mut answer = |client: &mut Client,
                              try_ix: usize,
                              mut mass: f64,
                              mut early: f64,
                              lat: f64,
                              mut clock: AttemptClock,
                              (queued, visits): (bool, &[DrawVisit])| {
                let mut replies = BuyerReplies {
                    visits,
                    total: mass,
                    answered: 0.0,
                };
                let budget = clock.checkout_budget(timeout_s);
                let wait_s = if queued {
                    clock.queued_s
                } else {
                    lat.min(budget)
                };
                let started_s = k as f64 * dt + (wait_s - clock.queued_s).max(0.0);
                let is_bot = matches!(try_ix, BOT | BOT_ORPHAN);
                let expired_draw =
                    draw_token_expired(draw_token_until_ns[usize::from(is_bot)], started_s);
                let seats = if verify_room {
                    RoomStarts::verify(visits, started_s, expired_draw)
                } else {
                    None
                };
                let finish = |client: &mut Client,
                              m: &mut Metrics,
                              mass,
                              outcome,
                              latency,
                              (clock, early): (AttemptClock, f64),
                              visits: &[DrawVisit]| {
                    match (try_ix, outcome) {
                        (BOT_ORPHAN, _) => {}
                        (BOT, None) => client.bot_timeout(k, mass, budget - clock.queued_s, m, h),
                        (BOT, Some(outcome)) => client.bot_result(outcome_ix(outcome), mass, m, h),
                        (_, None) => client
                            .timeout_with_visits(k, try_ix, mass, early, true, clock, m, h, visits),
                        (_, Some(outcome)) => client.respond_with_visits(
                            k, try_ix, mass, early, outcome, latency, clock, m, h, visits,
                        ),
                    }
                };
                if verify_room || expired_draw {
                    let valid = if expired_draw {
                        0.0
                    } else if let Some(seats) = &seats {
                        seats.kept
                    } else if verify_room {
                        clock.valid_room(started_s)
                    } else {
                        1.0
                    };
                    let blocked = mass * (1.0 - valid);
                    if blocked > 0.0 {
                        let ix = checkout_outcome_ix(Outcome::Blocked)
                            .expect("checkout records blocked");
                        add_counter(m, hc.requests[ix], &mut grp.requests[ix], blocked);
                        let ended = AttemptClock {
                            room_share: 0.0,
                            ..clock
                        };
                        let blocked_visits;
                        let (answer_at, early, visits) = if let Some(seats) = &seats {
                            (wait_s, seats.blocked_early, seats.blocked.as_slice())
                        } else {
                            blocked_visits = replies.take(blocked);
                            (
                                if expired_draw { wait_s } else { lat },
                                early,
                                blocked_visits.as_slice(),
                            )
                        };
                        finish(
                            client,
                            m,
                            blocked,
                            (answer_at <= budget && lat.is_finite()).then_some(Outcome::Blocked),
                            wait_s,
                            (ended, early),
                            visits,
                        );
                        mass *= valid;
                    }
                }
                if mass <= 0.0 {
                    return;
                }
                if let Some(seats) = &seats {
                    clock.room_share = 1.0;
                    clock.room_until_s = seats.live_until_s;
                    early = seats.live_early;
                    replies = BuyerReplies {
                        visits: &seats.live,
                        total: mass,
                        answered: 0.0,
                    };
                }
                if lat > budget {
                    finish(
                        client,
                        m,
                        mass,
                        None,
                        lat,
                        (clock, early),
                        &replies.take(mass),
                    );
                }
                for (position, &o) in OUTCOMES.iter().enumerate() {
                    let ix = outcome_ix(o);
                    let share = if matches!(try_ix, BOT | BOT_ORPHAN) {
                        bot_mix[ix]
                    } else if !visits.is_empty()
                        && let Some(physical) = buyer_replay_mix
                    {
                        physical[ix]
                    } else if try_ix == DC {
                        dc_mix.get(position).copied().unwrap_or_default()
                    } else {
                        mix.get(position).copied().unwrap_or_default()
                    };
                    if share > 0.0 {
                        if let Some(ix) = checkout_outcome_ix(o) {
                            add_counter(m, hc.requests[ix], &mut grp.requests[ix], mass * share);
                        }
                        if lat <= budget {
                            finish(
                                client,
                                m,
                                mass * share,
                                Some(o),
                                lat,
                                (clock, early),
                                &replies.take(mass * share),
                            );
                        }
                    }
                }
            };
            for a in 1..MAX_TRIES {
                let r = sends.replay[a] * grp.share * pass_fraction[g];
                if r > 0.0 {
                    let visits = if grp.buyer_visits.is_some() {
                        let start = bot_start + grp.share * (1.0 - pass_fraction[g]);
                        routed_visits(&sends, a, Some(true), start, grp.share * pass_fraction[g])
                    } else {
                        Vec::new()
                    };
                    answer(
                        client,
                        a,
                        r,
                        sends.early,
                        grp.thread_wait,
                        sends.clock(a),
                        (false, &visits),
                    );
                }
            }
            // with idempotency on, a double click replays its original's answer (F10): it
            // queues for a thread behind everything sent before it, then waits out what is
            // left of the original's hold. shortcut: the thread it holds meanwhile is not
            // counted.
            if grp.idempotency {
                let share = grp.share * pass_fraction[g];
                let double_clicks = sends.double_click - sends.first_lottery_click;
                for (try_ix, offered) in sends
                    .prior_checkout
                    .into_iter()
                    .chain([double_clicks])
                    .enumerate()
                {
                    let mass = offered * share;
                    if mass > 0.0 {
                        let visits = if grp.buyer_visits.is_some()
                            && (grp.lottery || grp.verify_room)
                        {
                            let start = bot_start + grp.share * (1.0 - pass_fraction[g]);
                            routed_visits(&sends, try_ix, grp.lottery.then_some(true), start, share)
                        } else {
                            Vec::new()
                        };
                        let owner_age_s = visits
                            .iter()
                            .filter_map(|visit| {
                                visit
                                    .first_checkout_s
                                    .map(|first| visit.mass() * (k as f64 * dt - first).max(0.0))
                            })
                            .sum::<f64>()
                            / mass;
                        let clock = sends.clock(try_ix);
                        if try_ix < MAX_TRIES
                            && !visits.is_empty()
                            && let Some(queue) = &mut grp.buyer_visits
                        {
                            queue.schedule_refreshes(k, try_ix, clock, client);
                        }
                        grp.dc_wait.push_back(CheckoutReplay {
                            position: grp.arrived,
                            mass,
                            early: sends.early,
                            sent_tick: k,
                            try_ix,
                            clock,
                            owner_age_s,
                            visits,
                            bot_visits: Vec::new(),
                        });
                    }
                }
                for (class, (offered, age)) in [BOT, BOT_ORPHAN].into_iter().zip(
                    sends
                        .prior_bot_checkout
                        .into_iter()
                        .zip(sends.bot_checkout_age_s),
                ) {
                    let mass = offered * share;
                    if mass > 0.0 {
                        let bot_visits = if grp.bot_admissions.is_none() {
                            Vec::new()
                        } else if class == BOT {
                            sends.bot_checkout_visits[1]
                                .iter()
                                .filter_map(|visit| visit.slice(admitted_bot_start, admitted))
                                .collect()
                        } else {
                            let mass_share = offered / sends.orphan_bots.max(offered);
                            sends
                                .bot_visits
                                .iter()
                                .filter(|visit| visit.timed_out)
                                .filter_map(|visit| {
                                    visit.slice(
                                        admitted_bot_start * mass_share,
                                        admitted * mass_share,
                                    )
                                })
                                .collect()
                        };
                        grp.dc_wait.push_back(CheckoutReplay {
                            position: grp.arrived,
                            mass,
                            early: 0.0,
                            sent_tick: k,
                            try_ix: class,
                            clock: AttemptClock {
                                edge_s: sends.bot_edge_s,
                                ..Default::default()
                            },
                            owner_age_s: age / offered,
                            visits: Vec::new(),
                            bot_visits,
                        });
                    }
                }
            }
            let rest = if grp.lottery {
                grp.hbar
            } else {
                (grp.hbar - self.dc_mean_s).max(0.0)
            };
            while let Some(replay) = grp.dc_wait.front_mut() {
                let age = k - replay.sent_tick;
                if replay.clock.edge_s > 0.0 || grp.verify_room || grp.lottery {
                    replay.clock.queued_s = age as f64 * dt;
                }
                // the positions are long running sums: allow their rounding
                let position = replay.position;
                let latency = if position - grp.begun <= 1e-9 * (1.0 + position) {
                    let waited = age as f64 * dt;
                    if matches!(replay.try_ix, BOT | BOT_ORPHAN)
                        || (grp.lottery && !replay.visits.is_empty())
                    {
                        waited.max(rest - replay.owner_age_s)
                    } else {
                        waited + rest
                    }
                } else if replay.try_ix != BOT_ORPHAN
                    && (age >= timeout_ticks
                        || (replay.clock.edge_s > 0.0
                            && replay.clock.queued_s >= replay.clock.checkout_budget(timeout_s)))
                {
                    f64::INFINITY
                } else {
                    break;
                };
                if let Some(tickets) =
                    room_tickets.filter(|_| verify_room && !replay.bot_visits.is_empty())
                {
                    if latency.is_infinite() {
                        client.bot_result(crate::metrics::TIMEOUT, replay.mass, m, h);
                        client.bot_edge_response(k, None, replay.bot_visits.iter().copied());
                        replay.try_ix = BOT_ORPHAN;
                        for visit in &mut replay.bot_visits {
                            visit.timed_out = true;
                        }
                        break;
                    }
                    let wait = replay.clock.queued_s;
                    let budget = (replay.clock.checkout_budget(timeout_s) - wait).max(0.0);
                    let remaining = (latency - wait).max(0.0);
                    let expired_draw = draw_token_expired(draw_token_until_ns[1], k as f64 * dt);
                    let mut mass_seated = 0.0;
                    let mut mass_unseated = 0.0;
                    for &part in &replay.bot_visits {
                        let (seated, unseated) =
                            if expired_draw || (part.timed_out && !client.bot_can_retry(part)) {
                                (Vec::new(), vec![part])
                            } else {
                                tickets.bot_seats(part, ns(k as f64 * dt))
                            };
                        mass_seated += seated.iter().map(|visit| visit.mass()).sum::<f64>();
                        mass_unseated += unseated.iter().map(|visit| visit.mass()).sum::<f64>();
                        if replay.try_ix == BOT {
                            for visit in seated {
                                bot_checkout_feedback(client, k, visit, remaining, budget, bot_mix);
                            }
                            for mut visit in unseated {
                                visit.reset_checkout = true;
                                let outcome = (wait <= replay.clock.checkout_budget(timeout_s))
                                    .then_some(Outcome::Blocked);
                                client.bot_checkout_response(k, 0.0, visit, outcome);
                            }
                        }
                    }
                    let live = mass_seated / (mass_seated + mass_unseated);
                    let seated = AttemptClock {
                        room_share: 1.0,
                        room_until_s: f64::INFINITY,
                        ..replay.clock
                    };
                    answer(
                        client,
                        replay.try_ix,
                        replay.mass * live,
                        0.0,
                        latency,
                        seated,
                        (true, &[]),
                    );
                    answer(
                        client,
                        replay.try_ix,
                        replay.mass * (1.0 - live),
                        0.0,
                        wait,
                        replay.clock,
                        (true, &[]),
                    );
                } else {
                    answer(
                        client,
                        replay.try_ix,
                        replay.mass,
                        replay.early,
                        latency,
                        replay.clock,
                        (true, &replay.visits),
                    );
                }
                grp.dc_wait.pop_front();
            }
        }
        if let Some(k8s) = &mut self.k8s {
            let db_lats: Vec<f64> = self
                .groups
                .iter()
                .map(|grp| grp.w_pool.mean_s() + self.cost.stmt.mean_s + self.cost.cpu_wait_s)
                .collect();
            let db_exh: Vec<bool> = self
                .groups
                .iter()
                .map(|grp| grp.unconnected_frac >= 0.99 || grp.pool_frac > 0.5)
                .collect();
            let q_lags: Vec<f64> = self
                .queues
                .iter()
                .map(|q| q.ready_fresh + q.ready_dup)
                .collect();
            for grp in &self.groups {
                let served = (grp.through + grp.conf_thr + grp.rest_thr) * grp.replicas;
                k8s.record_app_cpu(grp.checkout_ix, served, grp.base_app_mean);
            }
            k8s.step(k, &db_lats, &db_exh, &q_lags, m, h);
        }
        self.lag(k, m, h);
    }

    fn settle_split_orders(
        &mut self,
        k: usize,
        effect: Effect,
        faults: &Timeline,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let Some(sql) = &mut self.split_order_sql else {
            return;
        };
        let mut created = 0.0;
        let mut confirmed = 0.0;
        let mut restored = 0.0;
        let mut committed = 0.0;
        let mut aborted = 0.0;
        let mut terminal = 0.0;
        // Exact reschedules a paused in-flight SQL statement by the full pause duration.
        let settlement_effect = Effect {
            pause_ns: faults.active_pause_duration_ns(self.store_box),
            ..effect
        };
        sql.active.retain_mut(|(txn, g, write)| {
            let effect = match write {
                SplitOrderWrite::Settlement { .. } => settlement_effect,
                SplitOrderWrite::Purchase { .. } => effect,
            };
            match txn.advance(k, sql.timing, effect) {
                Status::Active => return true,
                Status::Committed => {
                    let mass = write.mass();
                    committed += mass;
                    match *write {
                        SplitOrderWrite::Purchase { early, .. } => {
                            created += mass;
                            let group = &mut self.groups[*g];
                            if let (Some(pay), Some(stage)) = (group.payment, &mut group.pay) {
                                stage.apply_fault(faults, self.payment_boxes[pay]);
                                match group.saga.and_then(|sg| self.saga_slots[sg].as_mut()) {
                                    Some(slots) => slots.queue.push_back((*g, mass, early)),
                                    None => stage.start(k, mass, early),
                                }
                            } else {
                                confirmed += mass;
                            }
                        }
                        SplitOrderWrite::Settlement {
                            orders: [confirms, restores],
                            ..
                        } => {
                            confirmed += confirms;
                            restored += restores;
                        }
                    }
                }
                Status::Interrupted => {
                    let mass = write.mass();
                    aborted += mass;
                    let group = &mut self.groups[*g];
                    match *write {
                        SplitOrderWrite::Purchase {
                            attempts: purchases,
                            ..
                        } => {
                            let inv_rep = group.inv_replicas();
                            if let Some(attempts) = &mut group.split_order_attempts {
                                for (failed, interrupted) in
                                    attempts.failed.iter_mut().zip(purchases)
                                {
                                    *failed += interrupted * inv_rep;
                                }
                            } else {
                                terminal += mass;
                            }
                        }
                        SplitOrderWrite::Settlement {
                            orders,
                            ref attempts,
                        } => {
                            let inv_rep = group.inv_replicas();
                            if let Some(settlements) = &mut group.exponential_settlements {
                                settlements.fail(attempts.as_ref().expect("settlement attempts"));
                            } else {
                                group.retry_settlement(k, orders.map(|mass| mass * inv_rep));
                            }
                            add_counter(m, h.checkouts[*g].retries, &mut group.retries, mass);
                        }
                    }
                    add_counter(
                        m,
                        h.checkouts[*g].errors[UNAVAILABLE],
                        &mut group.errors[UNAVAILABLE],
                        mass,
                    );
                }
            }
            false
        });
        self.facts.created += created;
        self.facts.confirmed += confirmed;
        self.facts.restored += restored;
        self.facts.truth += terminal + restored;
        self.kv_incr_due += terminal + restored;
        add_counter(m, h.skus[0].confirmed, &mut self.confirmed, confirmed);
        let sh = &h.stores[self.store];
        add_counter(m, sh.commit, &mut self.commits, committed);
        add_counter(m, sh.abort, &mut self.aborts, aborted);
    }

    /// The store: the row lock and its decisions on purchases and restores, then the CPU work
    /// of the txns it let through and of the confirms (F7, F9). The CPU wait feeds next tick's
    /// walks.
    fn db(&mut self, k: usize, store_fault: Effect, m: &mut Metrics, h: &Handles) {
        let sh = &h.stores[self.store];
        for split in &mut self.splits {
            if let Some(started) = split.step(k, &mut self.facts.row)
                && let Some(g) = h.faults[split.fault]
            {
                m.set_gauge(g, f64::from(started));
            }
        }
        self.facts.lost_updates = self.splits.iter().map(|s| s.lost).sum();
        let p = self.p_ok;
        let into_lock = |g: &Group| g.through * g.replicas;
        let restores_in = |g: &Group| g.rest_thr * g.replicas;
        let purchases: f64 = self.groups.iter().map(into_lock).sum();
        let restores_total: f64 = self.groups.iter().map(restores_in).sum();
        let confirms_total: f64 = self.groups.iter().map(|g| g.conf_thr * g.replicas).sum();
        if let Some(tso) = &mut self.tso {
            tso.step(purchases + restores_total + confirms_total, self.dt_s);
            self.cost.tso_s = tso.total_s();
        }
        let items = self.bucketed.map_or(1, |b| b.buckets);
        let dyn_throttled = self
            .nosql
            .as_ref()
            .map_or(0.0, |n| n.throttle(purchases, items, self.dt_s));
        let throttle_frac = if purchases > 0.0 {
            dyn_throttled / purchases
        } else {
            0.0
        };
        let (rpu_fast_sold_out_frac, fast_sold_out_total) =
            if self.row_per_unit == Some(OnEmpty::SoldOut) && purchases > 0.0 {
                let free_now = (self.facts.row - self.lock_busy).max(0.0);
                let fast = (purchases - free_now).max(0.0);
                (fast / purchases, fast)
            } else {
                (0.0, 0.0)
            };
        if fast_sold_out_total > 0.0 && self.facts.truth > 0.5 {
            self.facts.false_sold_out += fast_sold_out_total;
        }
        for g in &mut self.groups {
            g.nosql_throttled = g.through * throttle_frac;
            g.nosql_cas_timeout = 0.0;
            g.kv_busy_err = 0.0;
            g.fencing_err = 0.0;
        }
        let admit_purchases = purchases - dyn_throttled - fast_sold_out_total;
        let arrivals: f64 = admit_purchases + restores_total;
        let weight = |g: &Group| {
            if purchases > 0.0 {
                into_lock(g) / purchases
            } else {
                g.share
            }
        };
        let (
            batch,
            r_wait,
            r_reneged,
            deadlocks,
            wait_prob,
            cas_err_sum,
            fencing_tot,
            out,
            out_r,
            w,
            q,
        ) = if self.kv_stock.is_some() {
            for g in &mut self.groups {
                g.lock_served = g.through * g.replicas;
                g.lock_reneged = 0.0;
                g.lock_deadlock = 0.0;
                g.lock_backlog = 0.0;
                g.rest_served = g.rest_thr * g.replicas;
                g.rest_backlog = 0.0;
            }
            self.w_lock = Wait::default();
            self.kv_busy_frac = 0.0;
            self.lock_frac = 0.0;
            self.q = 0.0;
            (
                None,
                Wait::default(),
                0.0,
                0.0,
                0.0,
                0.0,
                0.0,
                purchases,
                restores_total,
                0.0,
                0.0,
            )
        } else if let Some(kvl) = &mut self.kv_lock {
            let (mut p_exp, mut eff_hold, mut excess_s, mut patience_s, mut avg_tries) =
                (0.0, 0.0, 0.0, 0.0, 0.0);
            for g in &self.groups {
                let wg = weight(g);
                let base_cs =
                    (g.ok.mean - self.cost.kv_cmd_s - self.cost.kv_script_s - g.app.mean_s
                        + g.base_app_mean)
                        .max(0.0);
                let (pe, eh, ex) = kvl.expiry_profile(base_cs, &g.gc_pause);
                p_exp += wg * pe;
                eff_hold += wg * eh;
                excess_s += wg * ex;
                let max_bo: f64 = g.backoff_mean.iter().sum();
                let ps = (g.db_timeout_s - g.w_pool.mean_s()).max(0.0);
                patience_s += wg * ps.min(if g.tries > 1 { max_bo } else { 0.0 });
                avg_tries += wg * (g.tries as f64);
            }
            let r_kvl = kvl.lock_station.step(
                purchases,
                Service {
                    mean_s: eff_hold,
                    scv: 0.2,
                },
                self.dt_s,
                Some(patience_s),
            );
            let won_lock = r_kvl.served;
            let busy_err = r_kvl.reneged;
            let acquires = purchases + busy_err * avg_tries + kvl.lock_station.backlog;
            let w_cmd = kvl.step_cmds(acquires, won_lock, self.dt_s, m, h);
            self.cost.kv_cmd_s = kvl.cmd.mean_s + w_cmd.mean_s();
            self.cost.kv_script_s = kvl.script.mean_s + w_cmd.mean_s();
            kvl.lock_wait = r_kvl.wait;
            self.w_lock = r_kvl.wait;
            let lock_rate = won_lock / self.dt_s;
            let q_exp = p_exp * (1.0 - libm::exp(-(lock_rate * excess_s).max(0.0)));
            let (fencing_tot, q_val, w_val) = if kvl.fencing {
                (won_lock * q_exp, 0.0, 0.0)
            } else {
                if self.race != Race::Abort {
                    self.race = if p_exp > 0.0 {
                        Race::LostUpdate
                    } else {
                        Race::None
                    };
                }
                let qv = if self.race == Race::Abort { q_exp } else { 0.0 };
                (0.0, qv, p_exp * (eff_hold + excess_s))
            };
            self.q = q_val;
            self.kv_busy_frac = fate(busy_err, purchases);
            self.lock_frac = fate(fencing_tot, (purchases - busy_err).max(0.0));
            if self.race == Race::Abort {
                self.lock_frac += (1.0 - self.lock_frac) * q_val;
            }
            for g in &mut self.groups {
                let wg = weight(g);
                let inv = g.inv_replicas();
                g.kv_busy_err = busy_err * wg * inv;
                g.fencing_err = fencing_tot * wg * inv;
                g.lock_served = (won_lock - fencing_tot) * wg;
                g.lock_reneged = 0.0;
                g.lock_deadlock = 0.0;
                g.lock_backlog = kvl.lock_station.backlog * wg;
                g.rest_served = g.rest_thr * g.replicas;
                g.rest_backlog = 0.0;
            }
            (
                None,
                r_kvl.wait,
                0.0,
                0.0,
                0.0,
                0.0,
                fencing_tot,
                won_lock - fencing_tot,
                restores_total,
                w_val,
                q_val,
            )
        } else {
            let batch = self.group_commit.as_ref().map(|config| {
                let writer = writer_path(&self.cost);
                let queued = self.groups.iter().map(|g| g.lock_backlog).sum();
                let (members, window_s) =
                    config.batch(queued, admit_purchases / self.dt_s, writer.mean);
                let mean = writer.mean / members;
                let m2 = mean * mean + writer.hold_var / (members * members);
                (members, window_s, mean, m2)
            });
            if let Some(b) = self.bucketed {
                self.lock.servers = f64::from(b.buckets);
            } else if self.row_per_unit.is_some() {
                self.lock.servers = self.facts.row.max(1.0);
            }
            // row lock: hold mix by success share, stale share, restores and checkout, patience
            // db_timeout − pool wait. The stale share lags one tick like `p`.
            let qs = self.q;
            let stale_h = stale_hold(self.race, &self.cost);
            let (mut mean, mut m2, mut patience) = (0.0, 0.0, 0.0);
            for g in &mut self.groups {
                let g_purch =
                    g.through * g.replicas * (1.0 - throttle_frac - rpu_fast_sold_out_frac);
                let (wp, wr) = if arrivals > 0.0 {
                    (g_purch / arrivals, restores_in(g) / arrivals)
                } else {
                    (g.share, 0.0)
                };
                let (h1, h2) = if let Some((members, window_s, mean, m2)) = batch {
                    // A member keeps its connection through collection and the full write.
                    let collection = window_s * (1.0 + 1.0 / members) / 2.0;
                    g.ok.mean += collection;
                    g.so.mean += collection;
                    (mean, m2)
                } else {
                    hold_moments(p, qs, &g.ok, &g.so, stale_h)
                };
                let rs = &g.rs;
                mean += wp * h1 + wr * rs.hold;
                m2 += wp * h2 + wr * (rs.hold_var + rs.hold * rs.hold);
                let patience_s = (g.db_timeout_s - g.w_pool.mean_s()).max(0.0);
                patience += (wp + wr) * patience_s.min(self.lock_wait_timeout_s);
            }
            let base_svc = Service {
                mean_s: mean,
                scv: scv_of(mean, m2),
            };
            let (svc, pat_opt) = match &self.nosql {
                Some(ns @ sql::NoSql::CassandraLwt { .. }) => {
                    (ns.service(self.lock.backlog, base_svc), None)
                }
                _ => (base_svc, Some(patience)),
            };
            let before = self.lock.backlog + arrivals;
            let mut r = self.lock.step(arrivals, svc, self.dt_s, pat_opt);
            self.lock_busy = r.busy;
            // Vitess has no deadlock detection, so its refused share rides the deadlock path
            // and is counted as `hot_row_protection` in `errors_and_retries`
            let deadlocks = if self.deadlock_check_s.is_some() {
                sql::trim_deadlocks(&mut self.lock, &mut r.wait)
            } else if self.hot_row_gate {
                sql::trim_hot_row(&mut self.lock, &mut r.wait)
            } else {
                0.0
            };
            self.w_lock = r.wait;
            let cas_to_frac = match self.nosql {
                Some(sql::NoSql::CassandraLwt { cas_timeout_s, .. }) => {
                    r.wait.survival(cas_timeout_s)
                }
                _ => 0.0,
            };
            let (fs, fr, fd) = if before > 0.0 {
                (r.served / before, r.reneged / before, deadlocks / before)
            } else {
                (0.0, 0.0, 0.0)
            };
            // race window (F8): mass-weighted over the checkouts' purchases (shortcut: restores
            // share it); `λ_c` is this tick's commits, restores included
            let w: f64 = self
                .groups
                .iter()
                .map(|g| {
                    weight(g)
                        * race::window_s(
                            self.race,
                            self.cost.stmt.mean_s,
                            g.app.mean_s,
                            self.cost.cpu_wait_s,
                            r.wait.mean_s(),
                            g.ok.snap_to_lock,
                            if self.occ || self.race == Race::LostUpdate {
                                g.ok.hold
                            } else {
                                0.0
                            },
                        )
                })
                .sum();
            let (mut out, mut out_r) = (0.0, 0.0);
            for g in &mut self.groups {
                let g_in = g.through * g.replicas * (1.0 - throttle_frac - rpu_fast_sold_out_frac);
                let total = g.lock_backlog + g_in;
                let raw_served = total * fs;
                g.nosql_cas_timeout = raw_served * cas_to_frac * g.inv_replicas();
                g.lock_served = raw_served * (1.0 - cas_to_frac);
                g.lock_reneged = total * fr;
                g.lock_deadlock = total * fd;
                g.lock_backlog = total - raw_served - g.lock_reneged - g.lock_deadlock;
                let total = g.rest_backlog + g.rest_thr * g.replicas;
                g.rest_served = total * fs;
                let reneged = total * fr;
                g.comp_deadlock = total * fd;
                g.rest_backlog = total - g.rest_served - reneged - g.comp_deadlock;
                // Failed restores run again (P2a D7).
                g.comp_timeout += reneged;
                g.comp_retry[1] += (reneged + g.comp_deadlock) * g.inv_replicas();
                out += g.lock_served;
                out_r += g.rest_served;
            }
            let cas_orphans: f64 = self
                .groups
                .iter()
                .map(|g| g.nosql_cas_timeout * g.replicas)
                .sum();
            if cas_orphans > 0.0 && self.facts.row > 0.0 {
                self.facts.row = (self.facts.row - cas_orphans * p).max(0.0);
            }
            let a = w / self.dt_s;
            let q = match self.race {
                Race::Abort | Race::Rerun => race::stale_in_tick(out, self.facts.row, a, out_r),
                Race::None | Race::LostUpdate => 0.0,
            };
            self.q = q;
            let cas_err_sum: f64 = self
                .groups
                .iter()
                .map(|g| (g.nosql_throttled + g.nosql_cas_timeout) * g.replicas)
                .sum();
            self.kv_busy_frac = 0.0;
            self.lock_frac = fate(r.reneged + deadlocks + cas_err_sum, purchases.max(arrivals));
            if self.race == Race::Abort {
                // 40001 is a DB error like a lock timeout: it fails the DB try (F7)
                self.lock_frac += (1.0 - self.lock_frac) * q;
            }
            (
                batch,
                r.wait,
                r.reneged,
                deadlocks,
                r.wait.survival(0.0),
                cas_err_sum,
                0.0,
                out,
                out_r,
                w,
                q,
            )
        };
        let mut limited = 0.0;
        for g in &mut self.groups {
            g.stale = g.lock_served * q;
            limited += g.lock_served * g.limited;
            // stale restores run again without a cap (F8)
            let stale_r = g.rest_served * q;
            match self.race {
                Race::Abort => g.comp_abort += stale_r,
                Race::Rerun => g.comp_rerun += stale_r,
                Race::None | Race::LostUpdate => {}
            }
            g.comp_retry[1] += stale_r * g.inv_replicas();
        }
        // decisions at lock outflow: a fresh decrement succeeds while R > 0; a success a
        // per-user check refuses is rolled back (F10)
        let dt = self.dt_s;
        let f = &mut self.facts;
        let stale = out * q;
        let mut decided = out - stale;
        // attempts whose start bucket is empty are refused; those while stock remains elsewhere
        // are false sold-outs. A tick can decide more attempts than units are left, so walk it in
        // steps that each sell a small share of what is left.
        if let Some(b) = self.bucketed {
            let (initial, mut left, mut units) = (f.initial as f64, decided, f.truth);
            decided = 0.0;
            for i in 0..=BUCKET_STEPS {
                let (refused, false_share) = b.refusal(initial, units);
                let share = (0.05 * units).max(0.25) / (1.0 - refused).max(0.05);
                // the last step takes the rest whole
                let step = if i == BUCKET_STEPS {
                    left
                } else {
                    left.min(share)
                };
                f.false_sold_out += step * false_share;
                let sold = (step * (1.0 - refused)).min(units.max(0.0));
                decided += sold;
                units -= sold;
                left -= step;
                if left <= 1e-9 || units <= 0.01 {
                    break;
                }
            }
            // what is left once the stock is gone is a true sold-out; `success` caps by the row
        }
        let restored = out_r * (1.0 - q);
        let kept = if out > 0.0 { 1.0 - limited / out } else { 1.0 };
        let a = w / self.dt_s;
        let (orders, restored) = if self.kv_stock.is_some() {
            let orders = out * kept;
            let restored = if self.split_order_sql.is_some() {
                0.0
            } else {
                out_r
            };
            f.truth += restored;
            self.kv_incr_due += restored;
            if self.split_order_sql.is_none() {
                f.created += orders;
            }
            f.restored += restored;
            self.p_ok = 1.0;
            (orders, restored)
        } else {
            let success = match self.race {
                // stale reads still see stock: orders at the full rate while the row moves at
                // net / (1 + m), so the truth can go negative (the oversell); restores are written
                // over the same way
                Race::LostUpdate => {
                    let s = race::lost_update_orders(decided, f.row, a);
                    let commits = s * kept + restored;
                    let net = restored - s * kept;
                    f.row = (f.row + race::row_rate(net / dt, commits / dt, w) * dt).max(0.0);
                    let m = a * commits;
                    self.lost_var += commits * m / (1.0 + m);
                    s
                }
                Race::None | Race::Abort | Race::Rerun => {
                    if let Some(split) = self.splits.iter_mut().find(|s| s.active()) {
                        split.sell(decided, &mut f.row, restored, kept)
                    } else {
                        let s = decided.min(f.row.max(0.0));
                        f.row += restored - s * kept;
                        s
                    }
                }
            };
            let orders = success * kept;
            f.truth += restored - orders;
            f.created += orders;
            f.restored += restored;
            // a sold-out decision is false while stock truly remains. Lost updates make the gap
            // between truth and row a count of random events (variance `lost_var`), so the truth
            // is taken as normal around its mean.
            let sold_out = decided - success;
            if sold_out > 0.0 {
                let truly_left = if self.lost_var > 0.0 {
                    norm_cdf((f.truth - 0.5) / self.lost_var.sqrt())
                } else if f.truth > 0.5 {
                    1.0
                } else {
                    0.0
                };
                f.false_sold_out += sold_out * truly_left;
            }
            self.p_ok = if out - stale > 0.0 {
                success / (out - stale) * (1.0 - rpu_fast_sold_out_frac)
            } else if rpu_fast_sold_out_frac > 0.0 {
                0.0
            } else if f.row > 0.0 {
                1.0
            } else {
                0.0
            };
            (orders, restored)
        };
        // an order without a payment link confirms at commit (P2a D5); one with a link calls
        // the provider now (F9); a confirm commits when it gets its connection
        let mut confirmed = 0.0;
        for (group, g) in self.groups.iter_mut().enumerate() {
            let mine = if out > 0.0 {
                orders * g.lock_served / out
            } else {
                0.0
            };
            if let Some(q_ix) = g.pub_queue {
                self.direct_q_pub[q_ix] += mine;
            } else {
                if self.has_outbox_source {
                    self.outbox_orders_tick += mine;
                }
                if let Some(sql) = &mut self.split_order_sql {
                    if mine > 0.0 {
                        let purchases = if let Some(attempts) = &mut g.split_order_attempts {
                            std::mem::take(&mut attempts.ready).map(|mass| mass * g.replicas)
                        } else {
                            let mut first = [0.0; MAX_TRIES];
                            first[0] = mine;
                            first
                        };
                        sql.active.push((
                            sql.timing.start(k, store_fault),
                            group,
                            SplitOrderWrite::Purchase {
                                attempts: purchases,
                                early: g.early,
                            },
                        ));
                    }
                } else if let Some(stage) = &mut g.pay {
                    match g.saga.and_then(|sg| self.saga_slots[sg].as_mut()) {
                        Some(slots) => slots.queue.push_back((group, mine, g.early)),
                        None => stage.start(k, mine, g.early),
                    }
                } else if !self.has_relay_worker_pays {
                    confirmed += mine;
                }
            }
            let settlement = [g.conf_thr, g.rest_thr].map(|mass| mass * g.replicas);
            if let Some(sql) = &mut self.split_order_sql {
                if settlement.iter().any(|&mass| mass > 0.0) {
                    let attempts = g
                        .exponential_settlements
                        .as_mut()
                        .map(|settlements| Box::new(settlements.take_ready()));
                    sql.active.push((
                        sql.timing.start(k, store_fault),
                        group,
                        SplitOrderWrite::Settlement {
                            orders: settlement,
                            attempts,
                        },
                    ));
                }
            } else {
                confirmed += settlement[0];
            }
        }
        f.confirmed += confirmed;
        add_counter(m, h.skus[0].confirmed, &mut self.confirmed, confirmed);
        let confirms: f64 = if self.split_order_sql.is_some() {
            0.0
        } else {
            self.groups.iter().map(|g| g.conf_thr * g.replicas).sum()
        };
        let purchase_commits = if let Some((members, ..)) = batch {
            let commits = (out - stale) / members;
            let samples = self.batches.add(commits);
            if samples > 0 {
                m.observe_ns_n(sh.batch_size, members.round() as u64, samples);
            }
            commits
        } else {
            out - stale
        };
        let completed_purchases = if self.split_order_sql.is_some() {
            0.0
        } else {
            purchase_commits
        };
        add_counter(
            m,
            sh.commit,
            &mut self.commits,
            completed_purchases + restored + confirms + self.expiry_commits + self.extra_db_commits,
        );
        add_counter(
            m,
            sh.abort,
            &mut self.aborts,
            r_reneged + deadlocks + stale + out_r * q + cas_err_sum + fencing_tot,
        );
        let through = out + out_r;
        if self.kv_stock.is_none() && self.kv_lock.is_none() {
            let wait_count = if self.row_per_unit.is_some() && wait_prob < 1e-6 {
                0.0
            } else {
                through * wait_prob
            };
            add_counter(m, sh.lock_waits, &mut self.lock_waits, wait_count);
            observe_wait(
                m,
                sh.lock_wait[0],
                &mut self.lock_wait,
                through,
                &r_wait,
                LOCK,
            );
        }
        // CPU: the statements of the txns through the lock and of the confirms (shortcut: the
        // few statements a reneged txn ran before its lock wait are not charged, and a stale
        // restore is charged in full)
        let p = self.p_ok;
        let (mut stmts, mut commits) = (0.0, 0.0);
        for g in &self.groups {
            let (st, co) = cpu_work(self.race, p, q, &g.ok, &g.so);
            let conf = g.conf_thr * g.replicas;
            let pre_stmts = if g.stock_check == StockCheck::Primary {
                g.pre_sold_out.iter().sum::<f64>() * g.replicas
            } else {
                0.0
            };
            stmts += g.lock_served * st
                + g.rest_served * g.rs.stmts
                + conf * g.cf.stmts
                + g.through * g.replicas * rpu_fast_sold_out_frac
                + pre_stmts;
            commits += g.lock_served * co + g.rest_served * g.rs.commits + conf * g.cf.commits;
            if g.idempotency {
                // D8: each request's claim and finish are one autocommit statement each, once per
                // request (not per DB retry), so only the first-try share of the pool's throughput
                let tries: f64 = g.comp.iter().sum();
                let first = if tries > 0.0 {
                    (g.started.iter().sum::<f64>() / tries).min(1.0)
                } else {
                    1.0
                };
                let key_writes = 2.0 * g.through * g.replicas * first;
                stmts += key_writes;
                commits += key_writes;
            }
        }
        if batch.is_some() {
            // Member walks exclude the shared write; charge it once per fluid batch.
            stmts += purchase_commits;
            commits += purchase_commits;
        }
        stmts += self.expiry_commits * 2.0 + self.extra_db_stmts;
        commits += self.expiry_commits + self.extra_db_commits;
        self.extra_db_stmts = 0.0;
        self.extra_db_commits = 0.0;
        let (s, c) = (self.cost.stmt, self.cost.commit);
        let mut n = stmts + commits;
        let (mut work, mut m2) = (
            stmts * s.mean_s + commits * c.mean_s,
            stmts * (var(s) + s.mean_s * s.mean_s) + commits * (var(c) + c.mean_s * c.mean_s),
        );
        if let Some(check_s) = self.deadlock_check_s {
            let waiting = arrivals * wait_prob;
            let check = check_s * self.lock.backlog;
            n += waiting;
            work += waiting * check;
            m2 += waiting * check * check;
        }
        let cpu_svc = if n > 0.0 {
            let mean = work / n;
            let m2 = m2 / n;
            Service {
                mean_s: mean,
                scv: scv_of(mean, m2),
            }
        } else {
            s
        };
        let rc = self.cpu.step(n, cpu_svc, self.dt_s, None);
        self.cost.cpu_wait_s = rc.wait.mean_s();
        m.set_gauge(sh.cpu_busy, rc.busy);
        m.set_gauge(sh.queue_depth, self.cpu.backlog);
    }

    fn step_async(
        &mut self,
        k: usize,
        faults: &super::faults::Timeline,
        m: &mut Metrics,
        h: &Handles,
    ) {
        if self.relays.is_empty() && self.queues.is_empty() && self.reconcilers.is_empty() {
            return;
        }
        let mut delta = AsyncTickDelta::default();
        let mut q_fresh = vec![0.0; self.queues.len()];
        let mut q_dup = vec![0.0; self.queues.len()];
        let outbox_new = self.outbox_orders_tick;
        for r in &mut self.relays {
            let new_m = if r.source == self.store {
                outbox_new
            } else {
                0.0
            };
            if self.has_relay_worker_pays && new_m > 0.0 && r.queue < self.queues.len() {
                let queue = &mut self.queues[r.queue];
                queue.pending_age.push_back((k, new_m));
                if let Some(stage) = queue.workers.first_mut().and_then(|w| w.pay.as_mut()) {
                    stage.reserve_relay_order(k, new_m);
                }
            }
            let (fr, dp, pc, ps) = r.step(k, new_m, self.horizon_ticks, faults, m, h);
            if r.queue < self.queues.len() {
                q_fresh[r.queue] += fr;
                q_dup[r.queue] += dp;
            }
            delta.db_commits += pc;
            delta.db_stmts += ps;
        }
        let is_kv_stock = self.kv_stock.is_some();
        for (q, qf) in self.queues.iter_mut().enumerate() {
            for worker in &mut qf.workers {
                if let (Some(pay), Some(stage)) = (worker.topo.payment, worker.pay.as_mut()) {
                    stage.apply_fault(faults, self.payment_boxes[pay]);
                }
            }
            let pub_f = self.direct_q_pub[q] + q_fresh[q];
            self.direct_q_pub[q] = 0.0;
            qf.step(
                k,
                pub_f,
                q_dup[q],
                is_kv_stock,
                self.dt_s,
                self.horizon_ticks,
                faults,
                m,
                h,
                &mut delta,
            );
        }
        for rec in &mut self.reconcilers {
            rec.step(k, faults, m, h, &mut delta);
        }
        for payment in delta.recon_payments.drain(..) {
            let stage = self
                .queues
                .iter_mut()
                .flat_map(|queue| &mut queue.workers)
                .find(|worker| worker.w_ix == payment.worker)
                .and_then(|worker| worker.pay.as_mut())
                .expect("reconciled settlement belongs to a payment worker");
            delta.late_captures_delta += stage.commit_payment_settlement(payment.settlement);
        }

        // Apply async worker / relay / reconciler effects onto store, KV & truth
        let f = &mut self.facts;
        f.created += delta.order_creates;
        if delta.confirmed > 0.0 {
            let confirmed = normalize_order_mass(f.confirmed + delta.confirmed);
            add_counter(
                m,
                h.skus[0].confirmed,
                &mut self.confirmed,
                confirmed - f.confirmed,
            );
            f.confirmed = confirmed;
        }
        self.early_captured += delta.early_confirmed;
        f.duplicates += delta.duplicates;
        f.restored += delta.stock_restore;
        f.truth += delta.stock_restore;
        if delta.stock_restore > 0.0 {
            if self.kv_stock.is_some() {
                self.kv_incr_due += delta.stock_restore;
            } else {
                f.row += delta.stock_restore;
            }
        }
        f.late_captures = (f.late_captures + delta.late_captures_delta).max(0.0);
        if delta.expired > 0.0
            && let Some(exp_id) = h.expiry
        {
            add_counter(m, exp_id, &mut self.expiry_carry, delta.expired);
        }
        for (pay_ix, ids) in h.payments.iter().enumerate() {
            let c = &mut self.pay_counts[pay_ix];
            add_counter(
                m,
                ids[CAPTURED],
                &mut c[CAPTURED],
                delta.pay_captured[pay_ix],
            );
            add_counter(m, ids[FAILED], &mut c[FAILED], delta.pay_failed[pay_ix]);
            add_counter(
                m,
                ids[PAY_TIMEOUT],
                &mut c[PAY_TIMEOUT],
                delta.pay_timeout[pay_ix],
            );
            add_counter(
                m,
                ids[PAY_ERROR],
                &mut c[PAY_ERROR],
                delta.pay_errors[pay_ix],
            );
            add_counter(
                m,
                ids[RATE_LIMITED],
                &mut c[RATE_LIMITED],
                delta.pay_rate_limited[pay_ix],
            );
            add_counter(m, ids[UNKNOWN], &mut c[UNKNOWN], delta.pay_unknown[pay_ix]);
            add_counter(m, ids[PENDING], &mut c[PENDING], delta.pay_pending[pay_ix]);
            add_counter(
                m,
                ids[REFUNDED],
                &mut c[REFUNDED],
                delta.pay_refunded[pay_ix],
            );
            add_counter(m, ids[REPLAY], &mut c[REPLAY], delta.pay_replays[pay_ix]);
            add_counter(
                m,
                h.webhooks[pay_ix],
                &mut self.webhook_counts[pay_ix],
                delta.webhooks[pay_ix],
            );
        }
        self.extra_db_commits += delta.db_commits;
        self.extra_db_stmts += delta.db_stmts;
        let sh = &h.stores[self.store];
        add_counter(m, sh.commit, &mut self.commits, delta.db_commits);

        if delta.recon_stock_due
            && let Some(kv) = &mut self.kv_stock
        {
            let recon_w = self.cost.stmt.mean_s + self.cost.commit.mean_s;
            let in_flight_pg: f64 = self
                .groups
                .iter()
                .filter(|g| g.pub_queue.is_none())
                .map(|g| {
                    (g.pool.backlog + (g.through / self.dt_s) * (g.t_pool + recon_w)) * g.replicas
                })
                .sum();
            let in_flight_q: f64 = self
                .queues
                .iter()
                .filter(|q| !q.has_relay)
                .map(|q| q.ready_fresh + q.workers.iter().map(|w| w.station.backlog).sum::<f64>())
                .sum();
            let orders_in_pg = (f.created - f.restored - in_flight_pg).max(0.0);
            let live_pg = if self.groups.iter().all(|g| g.pub_queue.is_none()) {
                orders_in_pg
            } else {
                (f.created - f.restored + in_flight_q * 0.0).max(0.0)
            };
            let target = (f.initial as f64 - live_pg).max(0.0);
            if (target - kv.stock).abs() >= 0.5 {
                kv.set_stock(k, target);
                f.row = kv.stock;
                f.cache_value = Some(kv.stock);
                if let Some(rec) = self.reconcilers.get_mut(delta.recon_ix) {
                    add_counter(
                        m,
                        h.reconcilers[rec.r_ix][RECON_STOCK],
                        &mut rec.stock_c,
                        1.0,
                    );
                }
            }
        }
        if delta.recon_payments_due
            && let Some(rec) = self.reconcilers.get_mut(delta.recon_ix)
        {
            let mut selected = BTreeMap::new();
            let mut payments = Vec::new();
            let mut protected_captures = 0.0;
            if let Some(sql) = &rec.sql {
                protected_captures = sql.claimed_captures;
                let checkouts = self
                    .groups
                    .iter_mut()
                    .filter_map(|group| group.pay.as_mut());
                for stage in checkouts {
                    protected_captures +=
                        stage.claim_pending(k, delta.recon_settle_ticks, &mut selected);
                }
                for worker in self.queues.iter_mut().flat_map(|queue| &mut queue.workers) {
                    let Some(stage) = worker.pay.as_mut() else {
                        continue;
                    };
                    protected_captures +=
                        stage.claim_pending(k, delta.recon_settle_ticks, &mut selected);
                    payments.extend(
                        stage
                            .claim_authorizations(k, delta.recon_settle_ticks)
                            .into_iter()
                            .chain(stage.take_payment_settlements())
                            .map(|settlement| ReconciledPayment {
                                worker: worker.w_ix,
                                settlement,
                            }),
                    );
                }
            }
            let fixed = (f.late_captures - protected_captures).max(0.0);
            if fixed > 0.0 {
                f.late_captures -= fixed;
                let fixed = normalize_order_mass(fixed);
                add_counter(
                    m,
                    h.reconcilers[rec.r_ix][RECON_REFUND],
                    &mut rec.refund_c,
                    fixed,
                );
                if rec.sql.is_some()
                    && let Some(pay) = rec.payment
                {
                    add_counter(
                        m,
                        h.payments[pay][REFUNDED],
                        &mut self.pay_counts[pay][REFUNDED],
                        fixed,
                    );
                    if let Some(stage) = self
                        .queues
                        .iter_mut()
                        .flat_map(|queue| &mut queue.workers)
                        .find(|worker| worker.topo.payment == Some(pay))
                        .and_then(|worker| worker.pay.as_mut())
                        .or_else(|| {
                            self.groups
                                .iter_mut()
                                .find(|group| group.payment == Some(pay))
                                .and_then(|group| group.pay.as_mut())
                        })
                    {
                        stage.schedule_refund_webhook(k, fixed);
                    }
                }
            }
            let txn_s = (self.cost.stmt.mean_s + self.cost.commit.mean_s).max(0.0005);
            let mut cap = if rec.sql.is_some() {
                f64::INFINITY
            } else {
                (delta.recon_interval_s / txn_s).max(1.0)
            };
            let mut recon_cancelled = 0.0;
            while cap > 1e-9 {
                let mut drained_any = false;
                for qf in &mut self.queues {
                    if let Some(&(created_k, amt)) = qf.pending_age.front()
                        && k.saturating_sub(created_k) >= delta.recon_settle_ticks
                    {
                        let take = amt.min(cap);
                        cap -= take;
                        let claimed = qf
                            .workers
                            .first_mut()
                            .and_then(|w| w.pay.as_mut())
                            .map_or(take, |stage| stage.claim_unpaid(created_k, take));
                        recon_cancelled += claimed;
                        // Selection marks these orders as settling while restores wait for SQL.
                        if rec.sql.is_some() {
                            qf.cancelled_in_q += claimed;
                            selected.entry(created_k).or_default().restored += claimed;
                        }
                        if amt - take <= 1e-12 {
                            qf.pending_age.pop_front();
                        } else if let Some((_, front_amt)) = qf.pending_age.front_mut() {
                            *front_amt -= take;
                        }
                        drained_any = true;
                        if cap <= 1e-9 {
                            break;
                        }
                    }
                }
                if !drained_any {
                    break;
                }
            }
            if let Some(sql) = &mut rec.sql {
                if payments.is_empty() {
                    sql.start_writes(
                        k,
                        selected.into_values().map(|orders| (orders, None)),
                        faults,
                    );
                } else {
                    let mut ordered: Vec<_> = selected
                        .into_iter()
                        .map(|(created, orders)| (created, orders, None))
                        .collect();
                    ordered.extend(payments.into_iter().map(|payment| {
                        (
                            payment.settlement.created(),
                            payment.settlement.orders,
                            Some(payment),
                        )
                    }));
                    ordered.sort_by_key(|(created, _, _)| *created);
                    sql.start_writes(
                        k,
                        ordered.into_iter().map(|(_, orders, auth)| (orders, auth)),
                        faults,
                    );
                }
            } else {
                self.recon_cancel_pending += recon_cancelled;
            }
        }
        if self.recon_cancel_pending > 0.0 && !self.queues.is_empty() {
            let txn_s = (self.cost.stmt.mean_s + self.cost.commit.mean_s).max(0.0005);
            let step_cap = (self.dt_s / txn_s).max(1.0);
            let step_c = self.recon_cancel_pending.min(step_cap);
            self.recon_cancel_pending -= step_c;
            self.queues[0].cancelled_in_q += step_c;
            f.restored += step_c;
            f.truth += step_c;
            if is_kv_stock {
                self.kv_incr_due += step_c;
            } else {
                f.row += step_c;
            }
            self.extra_db_commits += step_c;
            self.extra_db_stmts += step_c;
            add_counter(m, sh.commit, &mut self.commits, step_c);
            if let Some(rec) = self.reconcilers.first_mut() {
                add_counter(
                    m,
                    h.reconcilers[rec.r_ix][RECON_CANCEL],
                    &mut rec.cancel_c,
                    step_c,
                );
            }
        }
    }

    /// Client outcomes of the requests group `g`'s threads started this tick (F5, F6), with
    /// their payment (F9) and, for a resend whose original succeeded, the per-user check (F10).
    fn respond(
        &mut self,
        k: usize,
        g: usize,
        client: &mut Client,
        faults: &Timeline,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let (w_lock, timeout_s, p, q) = (self.w_lock, self.timeout_s, self.p_ok, self.q);
        let (has_limit, is_kv_stock, kv_wait, kv_svc_s, busy_frac) = (
            self.facts.per_user_limit.is_some(),
            self.kv_stock.is_some(),
            self.kv_wait,
            self.kv_svc_s,
            self.kv_busy_frac,
        );
        let q_pub_lat = self.groups[g].pub_queue.map_or(0.0, |qi| {
            self.queues[qi].pub_svc.mean_s + self.queues[qi].pub_wait_s
        });
        let idem_s = self.groups[g].key_writes_s(&self.cost);
        let grp = &mut self.groups[g];
        let e = grp.db_try_fail(self.lock_frac);
        let (rerun_extra, exhausted) = grp.rerun_times(q);
        let (_, retry_extra, all_fail) = grp.retry_times(e);
        let (db_fail, retry_extra, all_fail) = grp
            .project_split_order_retry(faults, self.store_box, k, self.dt_s)
            .unwrap_or((pow(e, grp.tries), retry_extra, all_fail));
        // every DB try fails, or a try's optimistic re-runs run out (P2a D7), or Redis lock busy
        let fail = 1.0
            - (1.0 - grp.checkout_chaos_fail)
                * (1.0 - busy_frac)
                * (1.0 - db_fail)
                * (1.0 - exhausted);
        let extra = retry_extra + rerun_extra + idem_s;
        let app_mean = grp.app.mean_s;
        let path_lat = |path: &Path, j: usize| {
            let lock = if path.locks {
                w_lock.quantile_s(probe_u(LOCK, j))
            } else {
                0.0
            };
            // the kv checkout spends app_time before its reservation (checkout/kv.go `Reserve`)
            // shortcut: the reservation still runs at the thread's start, app_time early; shift
            // it if the sell-out instant matters to within one app_time
            let kv = if is_kv_stock {
                grp.app_q[j] * grp.app_cpu_scale + kv_svc_s + kv_wait.quantile_s(probe_u(POOL, j))
            } else {
                0.0
            };
            grp.wait_s
                + grp.sidecar_extra_s
                + grp.checkout_chaos_delay_s
                + kv
                + grp.w_pool.quantile_s(probe_u(POOL, j))
                + path.apps * grp.app_q[j] * grp.app_cpu_scale
                + (path.mean - path.apps * app_mean)
                + lock
                + extra
                + q_pub_lat
        };
        let lat_ok: [f64; PROBES] = std::array::from_fn(|j| path_lat(&grp.ok, j));
        let lat_so: [f64; PROBES] = std::array::from_fn(|j| path_lat(&grp.so, j));
        let mut lat_err = grp.wait_s + all_fail;
        if busy_frac > 0.0 && all_fail == 0.0 {
            lat_err += grp.backoff_mean.iter().sum::<f64>();
        }
        // an order's payment, then its confirm or restore (F9)
        let w_pool = grp.w_pool.mean_s();
        let t_confirm = w_pool + grp.cf.mean;
        let t_restore = w_pool + grp.rs.mean + if grp.rs.locks { w_lock.mean_s() } else { 0.0 };
        let commit_ns = ns(self.cost.commit.mean_s
            + self.cost.cpu_wait_s
            + self.cost.raft.map_or(0.0, |raft| raft.mean_s));
        let mut ok_path = Answers::new();
        for (j, &l_ok) in lat_ok.iter().enumerate() {
            match &grp.pay {
                None => ok_path.push(Outcome::Ok, 1.0, l_ok),
                Some(s) if self.split_order_sql.is_some() => {
                    let tick_ns = ns(self.dt_s);
                    let now = (k as u64).saturating_mul(tick_ns);
                    let settle_backoff =
                        tick_ns.saturating_mul(grp.settlement_backoff_ticks as u64);
                    let retry_delay = |attempt| {
                        grp.exponential_settlements
                            .as_ref()
                            .map_or((settle_backoff, true), |settlements| {
                                settlements.cadence_ns(attempt)
                            })
                    };
                    s.push_probe_outcomes(j, 0.0, 0.0, |outcome, weight, provider| {
                        let service = match outcome {
                            Outcome::Ok => t_confirm,
                            Outcome::PaymentFailed => t_restore,
                            _ => 0.0,
                        };
                        let mut latency = l_ok + provider;
                        if service > 0.0 {
                            let ready = now.saturating_add(ns(latency));
                            latency = faults
                                .order_store_completion(
                                    self.store_box,
                                    ready,
                                    ns(service),
                                    commit_ns,
                                    retry_delay,
                                )
                                .map_or(timeout_s + self.dt_s, |end| (end - now) as f64 / 1e9);
                        }
                        ok_path.push(outcome, weight, latency);
                    });
                }
                Some(s) => s.push_probe_outcomes(j, t_confirm, t_restore, |o, w, dt| {
                    ok_path.push(o, w, l_ok + dt);
                }),
            }
        }
        let confirm_share = grp.pay.as_ref().map_or(1.0, |s| s.confirm_share());
        // a double click whose original succeeded, idempotency off (F10): the unique index
        // refuses its insert after the decrement; a naive count refuses it before, unless the
        // two purchases overlap; otherwise it is a second order
        let p_first = (1.0 - fail) * p;
        let (refused, dup, refused_lat) = if grp.idempotency {
            (0.0, 0.0, &lat_ok)
        } else {
            match grp.check {
                PerUserLimitCheck::UniqueConstraint | PerUserLimitCheck::LockingRead => {
                    (p_first, 0.0, &lat_ok)
                }
                PerUserLimitCheck::Naive if has_limit => {
                    let txn_s = grp.ok.mean + w_lock.mean_s();
                    let ov = payment::overlap(&self.dc_delays, txn_s);
                    (p_first * (1.0 - ov), p_first * ov, &lat_so)
                }
                PerUserLimitCheck::Naive | PerUserLimitCheck::None => (0.0, p_first, &lat_ok),
            }
        };
        let paths = [
            ok_path,
            Answers::of(Outcome::SoldOut, &lat_so),
            Answers::of(Outcome::LimitExceeded, refused_lat),
        ];
        let late = paths.map(|a| a.late(timeout_s));
        let reps = grp.replicas;
        let buyer_scale = 1.0 / grp.amp.max(1.0);
        let mut buyer_replies: [BuyerReplies<'_>; MAX_TRIES + 1] = std::array::from_fn(|a| {
            let visits = grp
                .buyer_visits
                .as_ref()
                .and_then(|queue| queue.started.get(a))
                .map_or(&[][..], Vec::as_slice);
            let total = [&grp.started, &grp.pre_sold_out, &grp.direct_pub_ok]
                .into_iter()
                .map(|mass| mass[2 * a] + mass[2 * a + 1])
                .sum::<f64>()
                * reps
                * buyer_scale;
            BuyerReplies {
                visits,
                total,
                answered: 0.0,
            }
        });
        // per path, [mass, early] of answers by buyer try (including double clicks)
        let mut acc = [[[0.0; 2]; MAX_TRIES + 1]; 3];
        // the checkout answers every started request, orphans included
        let mut counts = [0.0; 7];
        let mut bot_replies = [0.0; 7];
        let (mut duplicates, mut limited, mut succeeded, mut kv_give_up) = (0.0, 0.0, 0.0, 0.0);
        for class in 0..CLASSES {
            let clock = grp.clock(class);
            let is_bot = matches!(class, BOT | BOT_ORPHAN);
            let checkout_budget = clock.checkout_budget(timeout_s);
            let bot_clock = class == BOT && grp.clocks.is_some();
            let budget_s = if bot_clock {
                // Path probes include the group mean thread wait. Use this cohort's wait instead.
                checkout_budget + grp.wait_s - clock.queued_s
            } else {
                checkout_budget
            };
            let reply_budget = checkout_budget - clock.queued_s;
            let (pre_l, pre_e) = (
                grp.pre_sold_out[2 * class] * reps,
                grp.pre_sold_out[2 * class + 1] * reps,
            );
            let pre_mass = pre_l + pre_e;
            if pre_mass > 0.0 {
                let try_ix = if class == DC { MAX_TRIES } else { class };
                let early = pre_e / pre_mass;
                let lat = if is_kv_stock {
                    grp.wait_s + grp.app.mean_s + kv_svc_s + kv_wait.mean_s()
                } else {
                    grp.wait_s + grp.app.mean_s + self.cost.stmt.mean_s
                };
                counts[outcome_ix(Outcome::SoldOut)] += pre_mass;
                if is_bot {
                    bot_replies[outcome_ix(Outcome::SoldOut)] += pre_mass;
                }
                if class == BOT {
                    if lat > budget_s {
                        client.bot_timeout(k, pre_mass, reply_budget, m, h);
                    } else {
                        client.bot_result(outcome_ix(Outcome::SoldOut), pre_mass, m, h);
                    }
                } else if !matches!(class, ORPHAN | BOT_ORPHAN) {
                    if lat > budget_s {
                        client.timeout_with_visits(
                            k,
                            try_ix,
                            pre_mass,
                            early,
                            grp.idempotency,
                            grp.clock(try_ix),
                            m,
                            h,
                            &buyer_replies[try_ix].take(pre_mass * buyer_scale),
                        );
                    } else {
                        client.respond_with_visits(
                            k,
                            try_ix,
                            pre_mass,
                            early,
                            Outcome::SoldOut,
                            lat,
                            grp.clock(try_ix),
                            m,
                            h,
                            &buyer_replies[try_ix].take(pre_mass * buyer_scale),
                        );
                    }
                }
            }
            let (pub_l, pub_e) = (
                grp.direct_pub_ok[2 * class] * reps,
                grp.direct_pub_ok[2 * class + 1] * reps,
            );
            let pub_mass = pub_l + pub_e;
            if pub_mass > 0.0 {
                let try_ix = if class == DC { MAX_TRIES } else { class };
                let early = pub_e / pub_mass;
                let lat = grp.wait_s + grp.app.mean_s + kv_svc_s + kv_wait.mean_s() + q_pub_lat;
                counts[outcome_ix(Outcome::Ok)] += pub_mass;
                if is_bot {
                    bot_replies[outcome_ix(Outcome::Ok)] += pub_mass;
                    if class == BOT {
                        if lat > budget_s {
                            client.bot_timeout(k, pub_mass, reply_budget, m, h);
                        } else {
                            client.bot_result(outcome_ix(Outcome::Ok), pub_mass, m, h);
                        }
                    }
                    add_counter(
                        m,
                        h.skus[0].bot_confirmed,
                        &mut self.bot_confirmed,
                        pub_mass,
                    );
                } else if class != ORPHAN {
                    if lat > budget_s {
                        client.timeout_with_visits(
                            k,
                            try_ix,
                            pub_mass,
                            early,
                            grp.idempotency,
                            grp.clock(try_ix),
                            m,
                            h,
                            &buyer_replies[try_ix].take(pub_mass * buyer_scale),
                        );
                    } else {
                        client.respond_with_visits(
                            k,
                            try_ix,
                            pub_mass,
                            early,
                            Outcome::Ok,
                            lat,
                            grp.clock(try_ix),
                            m,
                            h,
                            &buyer_replies[try_ix].take(pub_mass * buyer_scale),
                        );
                    }
                }
            }
            let (l, e_m) = (
                grp.started[2 * class] * reps,
                grp.started[2 * class + 1] * reps,
            );
            let mass = l + e_m;
            if mass <= 0.0 {
                continue;
            }
            let m_ok = mass * (1.0 - fail) * p;
            let repeat = match class {
                DC => 1.0 - clock.lottery_click_share,
                0..MAX_TRIES | BOT | BOT_ORPHAN => clock.lottery_click_share,
                _ => 0.0,
            };
            let (m_lim, m_dup) = (m_ok * repeat * refused, m_ok * repeat * dup);
            let masses = [m_ok - m_lim, mass * (1.0 - fail) * (1.0 - p), m_lim];
            let m_err = mass * fail;
            succeeded += m_ok;
            limited += m_lim;
            duplicates += m_dup;
            kv_give_up += m_err + m_lim;
            for o in OUTCOMES {
                let ix = outcome_ix(o);
                let answered = masses
                    .iter()
                    .zip(&paths)
                    .map(|(x, a)| x * a.share(o))
                    .sum::<f64>();
                counts[ix] += answered;
                if is_bot {
                    bot_replies[ix] += answered;
                }
            }
            counts[outcome_ix(Outcome::Error)] += m_err;
            if is_bot {
                bot_replies[outcome_ix(Outcome::Error)] += m_err;
                add_counter(
                    m,
                    h.skus[0].bot_confirmed,
                    &mut self.bot_confirmed,
                    masses[0] * paths[0].share(Outcome::Ok),
                );
            }
            if matches!(class, ORPHAN | BOT_ORPHAN) {
                continue;
            }
            let early = e_m / mass;
            let try_ix = if class == DC { MAX_TRIES } else { class };
            let late = if clock.edge_s > 0.0 || bot_clock {
                paths.map(|a| a.late(budget_s))
            } else {
                late
            };
            let to_err = f64::from(lat_err > budget_s);
            let timed_out = (masses.iter().zip(late).map(|(x, t)| x * t).sum::<f64>()
                + m_err * to_err)
                * buyer_scale;
            if class == BOT {
                client.bot_timeout(k, timed_out, reply_budget, m, h);
                client.bot_result(
                    outcome_ix(Outcome::Error),
                    m_err * (1.0 - to_err) * buyer_scale,
                    m,
                    h,
                );
                for (answers, mass) in paths.iter().zip(masses) {
                    if mass > 0.0 {
                        let part = mass * buyer_scale / PROBES as f64;
                        for &(o, w, l) in answers.all() {
                            if l <= budget_s && w > 0.0 {
                                client.bot_result(outcome_ix(o), part * w, m, h);
                            }
                        }
                    }
                }
                continue;
            }
            if timed_out > 0.0 {
                client.timeout_with_visits(
                    k,
                    try_ix,
                    timed_out,
                    early,
                    grp.idempotency,
                    grp.clock(try_ix),
                    m,
                    h,
                    &buyer_replies[try_ix].take(timed_out),
                );
            }
            let m_err = m_err * (1.0 - to_err) * buyer_scale;
            if m_err > 0.0 {
                client.respond_with_visits(
                    k,
                    try_ix,
                    m_err,
                    early,
                    Outcome::Error,
                    lat_err,
                    grp.clock(try_ix),
                    m,
                    h,
                    &buyer_replies[try_ix].take(m_err),
                );
            }
            let response_try = if client.has_room() || grp.clocks.is_some() || try_ix == 0 {
                try_ix
            } else {
                MAX_TRIES
            };
            for (acc, x) in acc.iter_mut().zip(masses) {
                acc[response_try][0] += x * buyer_scale;
                acc[response_try][1] += x * buyer_scale * early;
            }
        }
        for (answers, acc) in paths.iter().zip(acc) {
            for (try_ix, [mass, early]) in acc.into_iter().enumerate() {
                if mass <= 0.0 {
                    continue;
                }
                let part = mass / PROBES as f64;
                let budget_s = grp.clock(try_ix).checkout_budget(timeout_s);
                for &(o, w, l) in answers.all() {
                    debug_assert!(l.is_finite(), "non-finite latency k={k} o={o:?} l={l}");
                    if l <= budget_s && w > 0.0 {
                        client.respond_with_visits(
                            k,
                            try_ix,
                            part * w,
                            early / mass,
                            o,
                            l,
                            grp.clock(try_ix),
                            m,
                            h,
                            &buyer_replies[try_ix].take(part * w),
                        );
                    }
                }
            }
        }
        let hc = &h.checkouts[g];
        let bot_reply_mass = bot_replies.iter().sum::<f64>();
        if bot_reply_mass > 0.0 {
            grp.bot_replay_mix = bot_replies.map(|mass| mass / bot_reply_mass);
        }
        if let Some(visits) = &mut grp.buyer_visits
            && grp.idempotency
        {
            let human_replies = std::array::from_fn(|ix| (counts[ix] - bot_replies[ix]).max(0.0));
            let total = human_replies.iter().sum::<f64>();
            if total > 0.0 {
                visits.replay_mix = Some(human_replies.map(|mass| mass / total));
            }
        }
        for o in OUTCOMES {
            let ix = outcome_ix(o);
            add_counter(m, hc.requests[ix], &mut grp.requests[ix], counts[ix]);
        }
        if grp.check == PerUserLimitCheck::UniqueConstraint {
            let ix = UNIQUE_VIOLATION;
            add_counter(m, hc.errors[ix], &mut grp.errors[ix], limited);
        }
        grp.limited = if succeeded > 0.0 {
            limited / succeeded
        } else {
            0.0
        };
        // shortcut: only double clicks are resends here; a full retry after a client timeout
        // whose original also succeeded is not counted (track timeout resends in `Sends`)
        let f = &mut self.facts;
        f.duplicates += duplicates * confirm_share;
        if has_limit {
            // shortcut: a buyer with three or more orders counts once per extra order
            f.over_limit += duplicates * confirm_share;
        }
        // The timed split-store path returns stock at the terminal database result.
        if is_kv_stock && self.split_order_sql.is_none() && kv_give_up > 0.0 {
            f.truth += kv_give_up;
            self.kv_incr_due += kv_give_up;
        }
    }

    /// Next tick's lagged path times, and the gauges.
    fn lag(&mut self, k: usize, m: &mut Metrics, h: &Handles) {
        let mut lb_waiting = vec![0.0; h.lb_queue.len()];
        let (p, w_lock) = (self.p_ok, self.w_lock.mean_s());
        let kv_extra = if self.kv_stock.is_some() {
            self.kv_svc_s + self.kv_wait.mean_s()
        } else {
            0.0
        };
        for (sg, slots) in self.saga_slots.iter_mut().enumerate() {
            let (Some(slots), Some([backlog, busy])) = (slots, h.saga_queues[sg]) else {
                continue;
            };
            let (mut hold, mut payers) = (0.0, 0.0);
            for stage in self
                .groups
                .iter()
                .filter(|g| g.saga == Some(sg))
                .filter_map(|g| g.pay.as_ref())
            {
                hold += stage.mean_held_s();
                payers += 1.0;
            }
            let arrived: f64 = slots.queue.iter().map(|e| e.1).sum::<f64>() - slots.station.backlog;
            let service = Service {
                mean_s: if payers > 0.0 { hold / payers } else { 0.0 },
                scv: 1.0,
            };
            let step = slots
                .station
                .step(arrived.max(0.0), service, self.dt_s, None);
            slots.wait_s = step.wait.mean_s();
            // the oldest orders take the slots that freed; the stage sees them next tick
            let mut free = step.served;
            while free > 1e-12 {
                let Some(front) = slots.queue.front_mut() else {
                    break;
                };
                let take = front.1.min(free);
                let (g, early) = (front.0, front.2);
                front.1 -= take;
                free -= take;
                if front.1 <= 1e-12 {
                    slots.queue.pop_front();
                }
                if let Some(stage) = &mut self.groups[g].pay {
                    stage.start(k + 1, take, early);
                }
            }
            m.set_gauge(backlog, slots.station.backlog);
            m.set_gauge(busy, step.busy);
        }
        let mut open = 0.0;
        for (g, grp) in self.groups.iter_mut().enumerate() {
            let conn = |path: &Path| path.mean + if path.locks { w_lock } else { 0.0 };
            grp.t_conn = if grp.store_link_timeout {
                grp.db_timeout_s
            } else {
                p * conn(&grp.ok) + (1.0 - p) * conn(&grp.so)
            };
            grp.t_refused = if self.hot_row_gate {
                grp.ok.to_lock.min(grp.t_conn)
            } else {
                grp.t_conn
            };
            // A try the hot-row gate refuses gives its connection back at once, so the mean
            // connection time of a try is the admitted share's wait plus the refused share's
            // pre-lock time (the pool and the thread's hold both read it).
            if self.hot_row_gate {
                let tries = grp.lock_served + grp.lock_reneged + grp.lock_deadlock;
                if tries > 0.0 {
                    let r = grp.lock_deadlock / tries;
                    grp.t_conn = (1.0 - r) * grp.t_conn + r * grp.t_refused;
                }
            }
            let (t_cf, t_rs) = (conn(&grp.cf), conn(&grp.rs));
            let e = grp.db_try_fail(self.lock_frac);
            let (tf, _, _) = grp.retry_times(e);
            let t_try = grp.w_pool.mean_s() + grp.t_conn;
            let mut hbar = 0.0;
            for d in 0..grp.tries {
                let at = pow(e, d);
                hbar += at * ((1.0 - e) * t_try + e * tf);
                if d + 1 < grp.tries {
                    hbar += at * e * grp.backoff_mean[d];
                }
            }
            let (rerun_extra, exhausted) = grp.rerun_times(self.q);
            // an order holds its thread through the payment and its confirm or restore (F6)
            if let Some(s) = &grp.pay {
                let cs = s.confirm_share();
                let rs = s.sync_restore_share();
                let slot_wait = grp
                    .saga
                    .and_then(|sg| self.saga_slots[sg].as_ref())
                    .map_or(0.0, |slots| slots.wait_s);
                let t_pay =
                    s.mean_held_s() + slot_wait + grp.w_pool.mean_s() + cs * t_cf + rs * t_rs;
                let orders =
                    (1.0 - pow(e, grp.tries)) * (1.0 - exhausted) * p * (1.0 - grp.limited);
                hbar += orders * t_pay;
            }
            // D8: the key writes take the pool connection too, once per purchase try
            let key_s = grp.key_writes_s(&self.cost);
            // a kv checkout's app_time holds the thread once per request, before the reservation
            let kv_app = if self.kv_stock.is_some() {
                grp.app.mean_s
            } else {
                0.0
            };
            grp.hbar = hbar + rerun_extra + kv_extra + kv_app + key_s;
            // the pool serves purchases, confirms and restores
            let held = (grp.through + grp.stmt_timeout) * (grp.t_conn + key_s)
                + grp.conf_thr * t_cf
                + grp.rest_thr * t_rs;
            let thr = grp.through + grp.stmt_timeout + grp.conf_thr + grp.rest_thr;
            grp.t_pool = if thr > 0.0 { held / thr } else { grp.t_conn };
            let busy = if grp.pool_bypass {
                grp.threads.servers.min(held / self.dt_s)
            } else {
                grp.pool.servers.min(held / self.dt_s)
            };
            open += busy * grp.replicas;
            // Under `max_conn_per_backend` the checkout holds at most `cap − threads` waiting
            // requests; the rest wait at the LB (its `queue_depth`).
            let waiting = grp.threads.backlog;
            let at_checkout = grp.lb_cap.map_or(waiting, |(_, cap)| {
                waiting.min((cap - grp.base_threads).max(0.0))
            });
            m.set_gauge(h.checkouts[g].queue_depth, at_checkout * grp.replicas);
            if let Some((l, _)) = grp.lb_cap {
                lb_waiting[l] += (waiting - at_checkout) * grp.replicas;
            }
        }
        for (l, gauge) in h.lb_queue.iter().enumerate() {
            if let Some(g) = gauge {
                m.set_gauge(*g, lb_waiting[l]);
            }
        }
        // connections stay open once opened, as in the exact pool
        self.db_connections = self.db_connections.max(open.min(self.max_connections));
        m.set_gauge(h.stores[self.store].db_connections, self.db_connections);
    }
}

fn draw_token_expired(until_ns: Option<u64>, now_s: f64) -> bool {
    until_ns.is_some_and(|until| (now_s * 1e9).round() as u64 >= until)
}

impl Group {
    fn clock(&self, try_ix: usize) -> AttemptClock {
        let mut clock = self
            .clocks
            .as_ref()
            .and_then(|clocks| clocks.started.get(try_ix).copied())
            .unwrap_or_default();
        // The draw admits only token holders to checkout.
        if self.lottery {
            clock.lottery_share = 1.0;
        }
        clock
    }

    fn inv_replicas(&self) -> f64 {
        if self.replicas > 0.0 {
            1.0 / self.replicas
        } else {
            0.0
        }
    }

    fn not_started(
        &mut self,
        k: usize,
        started: &[f64; N],
        replays: Option<(&Sends, &[DrawVisit])>,
        client: &mut Client,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let outcome = Outcome::NotStarted;
        let ix = checkout_outcome_ix(outcome).expect("checkout reports pre-sale rejections");
        for class in 0..CLASSES {
            let early = started[2 * class + 1];
            let per_replica = started[2 * class] + early;
            let mass = per_replica * self.replicas;
            if mass <= 0.0 {
                continue;
            }
            add_counter(
                m,
                h.checkouts[self.checkout_ix].requests[ix],
                &mut self.requests[ix],
                mass,
            );
            let logical = mass / self.amp.max(1.0);
            let (latency_s, clock) = match replays {
                Some((sends, _)) if self.clocks.is_some() => (0.0, sends.clock(class)),
                _ => {
                    let clock = self.clock(class);
                    let wait = if self.clocks.is_some() {
                        clock.queued_s
                    } else {
                        self.wait_s
                    };
                    (wait, clock)
                }
            };
            match class {
                ORPHAN | BOT_ORPHAN => {}
                BOT => client.bot_result(outcome_ix(outcome), logical, m, h),
                _ => {
                    let visits = if let Some((_, visits)) = replays {
                        visits
                    } else {
                        self.buyer_visits
                            .as_ref()
                            .and_then(|queue| queue.started.get(class))
                            .map_or(&[][..], Vec::as_slice)
                    };
                    client.respond_with_visits(
                        k,
                        class,
                        logical,
                        early / per_replica,
                        outcome,
                        latency_s,
                        clock,
                        m,
                        h,
                        visits,
                    );
                }
            }
        }
    }

    /// Sends join the thread FIFO; queued chunks past the client timeout become orphans; the
    /// thread station starts `served` mass (hold `h̄`, lagged). With idempotency on, double
    /// clicks replay instead (F10).
    #[allow(clippy::too_many_arguments)]
    fn admit(
        &mut self,
        k: usize,
        s: &Sends,
        quantum: usize,
        timeout_ticks: usize,
        timeout_s: f64,
        dt_s: f64,
        verify_admission: bool,
        room_tickets: Option<&RoomTickets>,
        client: &mut Client,
        m: &mut Metrics,
        h: &Handles,
    ) {
        // Age metadata is keyed by the exact ingress tick when retry patience is enabled.
        let quantum = if self.clocks.is_some() { 1 } else { quantum };
        let verify_room = verify_admission && self.verify_room;
        let now_s = k as f64 * dt_s;
        let expired_draw = self
            .draw_token_until_ns
            .map(|until| verify_admission && draw_token_expired(until, now_s));
        let x = self.share * self.inv_replicas();
        let e = s.early;
        let mut chunk = [0.0; N];
        for a in 0..MAX_TRIES {
            let fresh = if self.idempotency {
                (s.full[a] - s.prior_checkout[a]).max(0.0)
            } else {
                s.full[a]
            };
            chunk[2 * a] = fresh * x * (1.0 - e);
            chunk[2 * a + 1] = fresh * x * e;
        }
        let clicks = if self.idempotency {
            s.first_lottery_click
        } else {
            s.double_click
        };
        if clicks > 0.0 {
            chunk[2 * DC] = clicks * x * (1.0 - e);
            chunk[2 * DC + 1] = clicks * x * e;
        }
        let orphaned = (s.orphaned[0] + if self.idempotency { 0.0 } else { s.orphaned[2] }) * x;
        chunk[2 * ORPHAN] = orphaned * (1.0 - e);
        chunk[2 * ORPHAN + 1] = orphaned * e;
        for (i, (class, offered)) in [(BOT, s.live_bots()), (BOT_ORPHAN, s.orphan_bots)]
            .into_iter()
            .enumerate()
        {
            let replay = if self.idempotency {
                s.prior_bot_checkout[i]
            } else {
                0.0
            };
            chunk[2 * class] = (offered - replay).max(0.0) * x;
        }
        let inflow: f64 = chunk.iter().sum();
        self.arrived += inflow;
        if let Some(room) = &mut self.bot_admissions {
            room.started.clear();
            if inflow > 0.0 {
                room.enqueue(k as u32, s, self.idempotency);
            }
        }
        if let Some(visits) = &mut self.buyer_visits {
            visits.started.iter_mut().for_each(Vec::clear);
            if inflow > 0.0 {
                let cohort: [_; CLASSES] = std::array::from_fn(|a| match a {
                    a if a < MAX_TRIES => {
                        let replay = (!self.lottery || self.idempotency).then_some(false);
                        routed_visits(s, a, replay, 0.0, 1.0)
                    }
                    DC if self.verify_room && !self.idempotency => {
                        routed_visits(s, DC, None, 0.0, 1.0)
                    }
                    ORPHAN if self.verify_room => s
                        .draw_visits
                        .iter()
                        .filter(|visit| {
                            visit.timed_out
                                && !visit.replay
                                && (visit.try_ix < MAX_TRIES || !self.idempotency)
                        })
                        .copied()
                        .collect(),
                    _ => Vec::new(),
                });
                for (class, _) in cohort
                    .iter()
                    .take(MAX_TRIES)
                    .enumerate()
                    .filter(|(_, list)| !list.is_empty())
                {
                    visits.schedule_refreshes(k, class, s.clock(class), client);
                }
                visits.waiting.insert(k as u32, cohort);
            }
        }
        if inflow > 0.0 {
            self.queue.push(((k / quantum) * quantum) as u32, chunk);
            if let Some(clocks) = &mut self.clocks {
                let mut arrival = std::array::from_fn(|a| s.clock(a));
                arrival[BOT].edge_s = s.bot_edge_s;
                if !self.idempotency {
                    for (i, (class, offered)) in [(BOT, s.live_bots()), (BOT_ORPHAN, s.orphan_bots)]
                        .into_iter()
                        .enumerate()
                    {
                        if offered > 0.0 {
                            arrival[class].lottery_click_share =
                                (s.prior_bot_checkout[i] / offered).clamp(0.0, 1.0);
                        }
                    }
                }
                let (mut sessions, mut expiry) = (s.orphan_rooms[0], s.orphan_expiry[0]);
                if !self.idempotency {
                    sessions += s.orphan_rooms[2];
                    expiry += s.orphan_expiry[2];
                }
                if sessions > 0.0 && orphaned > 0.0 {
                    arrival[ORPHAN].room_share = sessions * x / orphaned;
                    arrival[ORPHAN].room_until_s = expiry / sessions;
                }
                if let Some(deadlines) = &mut clocks.deadlines {
                    for (a, clock) in arrival.iter().take(BOT + 1).enumerate() {
                        if chunk[2 * a] + chunk[2 * a + 1] > 0.0 {
                            let budget = clock.checkout_budget(timeout_s);
                            let ticks = if a == BOT {
                                ns(budget).div_ceil(ns(dt_s)) as usize
                            } else {
                                (budget / dt_s).ceil() as usize
                            };
                            let at = k.saturating_add(ticks);
                            deadlines.entry(at).or_default().push((k as u32, a));
                        }
                    }
                }
                clocks.arrivals.insert(k as u32, arrival);
            }
        }
        if let Some(clocks) = &mut self.clocks
            && let Some(deadlines) = &mut clocks.deadlines
        {
            for (tick, class) in deadlines.remove(&k).into_iter().flatten() {
                let Some(c) = self.queue.cohort_mut(tick) else {
                    continue;
                };
                let [late, early] = [c.mass[2 * class], c.mass[2 * class + 1]];
                let mass = late + early;
                if mass <= 0.0 {
                    continue;
                }
                if class == BOT {
                    client.bot_result(
                        crate::metrics::TIMEOUT,
                        mass * self.replicas / self.amp.max(1.0),
                        m,
                        h,
                    );
                    if let Some(room) = &mut self.bot_admissions {
                        room.timeout(k, tick, client);
                    }
                    let orphaned = c.mass[2 * BOT_ORPHAN];
                    if let Some(arrival) = clocks.arrivals.get_mut(&tick) {
                        arrival[BOT_ORPHAN].lottery_click_share = (mass
                            * arrival[BOT].lottery_click_share
                            + orphaned * arrival[BOT_ORPHAN].lottery_click_share)
                            / (mass + orphaned);
                    }
                    c.mass[2 * BOT_ORPHAN] += mass;
                    c.mass[2 * BOT] = 0.0;
                    continue;
                }
                let arrival = clocks
                    .arrivals
                    .get_mut(&tick)
                    .expect("queued timing exists");
                let mut clock = arrival[class];
                clock.queued_s = (k - tick as usize) as f64 * dt_s;
                let visits = self
                    .buyer_visits
                    .as_mut()
                    .map_or_else(Vec::new, |queue| queue.waiting(tick, class));
                client.timeout_with_visits(
                    k,
                    class,
                    mass * self.replicas / self.amp.max(1.0),
                    early / mass,
                    self.idempotency,
                    clock,
                    m,
                    h,
                    &visits,
                );
                let now_s = k as f64 * dt_s;
                let keep = client.session_after_timeout(class);
                let kept = mass * clock.valid_room(now_s) * keep;
                if self.verify_room
                    && !visits.is_empty()
                    && let Some(queue) = &mut self.buyer_visits
                {
                    queue.orphan(tick, visits, keep);
                }
                let was_orphaned = c.mass[2 * ORPHAN] + c.mass[2 * ORPHAN + 1];
                let was_seated = was_orphaned * arrival[ORPHAN].valid_room(now_s);
                if kept + was_seated > 0.0 {
                    arrival[ORPHAN].room_until_s = (kept * clock.room_until_s
                        + was_seated * arrival[ORPHAN].room_until_s)
                        / (kept + was_seated);
                }
                arrival[ORPHAN].room_share = (kept + was_seated) / (was_orphaned + mass);
                c.mass[2 * ORPHAN] += late;
                c.mass[2 * ORPHAN + 1] += early;
                c.mass[2 * class] = 0.0;
                c.mass[2 * class + 1] = 0.0;
            }
        } else if k >= timeout_ticks {
            let (reps, replay, inv_amp) =
                (self.replicas, self.idempotency, 1.0 / self.amp.max(1.0));
            let cutoff = (k - timeout_ticks) as u32;
            let clocks = self.clocks.as_ref();
            let lottery = self.lottery;
            self.queue.age_out(cutoff, |c| {
                let bots = std::mem::take(&mut c.mass[2 * BOT]);
                if bots > 0.0 {
                    client.bot_result(crate::metrics::TIMEOUT, bots * reps * inv_amp, m, h);
                    c.mass[2 * BOT_ORPHAN] += bots;
                }
                for class in 0..BOT {
                    let (l, e) = (c.mass[2 * class], c.mass[2 * class + 1]);
                    let mass = l + e;
                    if mass > 0.0 {
                        let try_ix = if class == DC { MAX_TRIES } else { class };
                        let mut clock = clocks
                            .and_then(|clock| clock.arrivals.get(&c.tick))
                            .and_then(|ages| ages.get(try_ix))
                            .copied()
                            .unwrap_or_default();
                        clock.queued_s = (k - c.tick as usize) as f64 * dt_s;
                        if lottery {
                            clock.lottery_share = 1.0;
                        }
                        client.timeout(
                            k,
                            try_ix,
                            mass * reps * inv_amp,
                            e / mass,
                            replay,
                            clock,
                            m,
                            h,
                        );
                        c.mass[2 * ORPHAN] += mass;
                        c.mass[2 * class] = 0.0;
                        c.mass[2 * class + 1] = 0.0;
                    }
                }
            });
        }
        if let Some(clocks) = &mut self.clocks
            && clocks.deadlines.is_none()
            && let Some(cutoff) = k.checked_sub(timeout_ticks)
        {
            clocks.arrivals.remove(&(cutoff as u32));
        }
        let svc = Service {
            mean_s: self.hbar,
            scv: 1.0,
        };
        let r = self.threads.step(inflow, svc, dt_s, None);
        self.begun += r.served;
        self.thread_wait = r.wait.mean_s();
        self.scratch.clear();
        self.queue.pop_into(r.served, &mut self.scratch);
        self.started = [0.0; N];
        if let Some(clocks) = &mut self.clocks {
            clocks.started.fill(AttemptClock::default());
        }
        let (mut mass, mut waited) = (0.0, 0.0);
        // a chunk's sends spread over its quantum: take the middle
        let centre = (quantum - 1) as f64 / 2.0;
        for c in &mut self.scratch {
            let remaining = self.queue.cohort_mut(c.tick).map(|remaining| &*remaining);
            let started = self
                .buyer_visits
                .as_mut()
                .map(|visits| visits.start(c, remaining));
            let age = k.saturating_sub(c.tick as usize);
            let queued_s = age as f64 * dt_s;
            let mut room_expiries = [None; CLASSES];
            if let Some(room) = &mut self.bot_admissions {
                let arrival = self
                    .clocks
                    .as_ref()
                    .and_then(|clocks| clocks.arrivals.get(&c.tick));
                let transit_s = arrival.map_or(0.0, |clocks| clocks[BOT].edge_s);
                let budget = (timeout_s - transit_s - queued_s).max(0.0);
                for (class, visits) in [BOT, BOT_ORPHAN].into_iter().zip(room.start(c, remaining)) {
                    let mut valid = 0.0;
                    let mut expired = 0.0;
                    for visit in visits {
                        let (seated, unseated) = if expired_draw[1] {
                            (Vec::new(), vec![visit])
                        } else if let Some(tickets) = room_tickets.filter(|_| verify_room) {
                            if visit.timed_out && !client.bot_can_retry(visit) {
                                (Vec::new(), vec![visit])
                            } else {
                                tickets.bot_seats(visit, ns(now_s))
                            }
                        } else {
                            (vec![visit], Vec::new())
                        };
                        for mut visit in unseated {
                            expired += visit.mass();
                            if class == BOT {
                                visit.reset_checkout = true;
                                client.bot_edge_response(k, Some(Outcome::Blocked), [visit]);
                            }
                        }
                        for visit in seated {
                            valid += visit.mass();
                            if class == BOT {
                                room.started.push((visit, budget));
                            }
                        }
                    }
                    if expired <= 0.0 {
                        continue;
                    }
                    let late = &mut c.mass[2 * class];
                    let blocked = *late * expired / (expired + valid) * self.replicas;
                    *late *= valid / (expired + valid);
                    let ix = outcome_ix(Outcome::Blocked);
                    let counter =
                        checkout_outcome_ix(Outcome::Blocked).expect("checkout records blocked");
                    add_counter(
                        m,
                        h.checkouts[self.checkout_ix].requests[counter],
                        &mut self.requests[counter],
                        blocked,
                    );
                    if class == BOT {
                        client.bot_result(ix, expired, m, h);
                    }
                }
            }
            if verify_room || expired_draw.contains(&true) {
                let arrival = self
                    .clocks
                    .as_ref()
                    .and_then(|clocks| clocks.arrivals.get(&c.tick));
                for class in 0..CLASSES {
                    let is_bot = matches!(class, BOT | BOT_ORPHAN);
                    let expired_draw = expired_draw[usize::from(is_bot)];
                    if (!expired_draw && (is_bot || !verify_room))
                        || (is_bot && self.bot_admissions.is_some())
                    {
                        continue;
                    }
                    let [late, early] = [c.mass[2 * class], c.mass[2 * class + 1]];
                    let mass = late + early;
                    if mass <= 0.0 {
                        continue;
                    }
                    let mut clock =
                        arrival.map_or_else(AttemptClock::default, |clocks| clocks[class]);
                    let seats = if (verify_room || expired_draw)
                        && let Some(offsets) = started
                        && let Some(queue) = &mut self.buyer_visits
                    {
                        let visits = &mut queue.started[class];
                        RoomStarts::verify(&visits[offsets[class]..], now_s, expired_draw).map(
                            |mut seats| {
                                if !seats.blocked.is_empty() {
                                    visits.truncate(offsets[class]);
                                    visits.append(&mut seats.live);
                                }
                                seats
                            },
                        )
                    } else {
                        None
                    };
                    let valid = if expired_draw {
                        0.0
                    } else if let Some(seats) = &seats {
                        room_expiries[class] = Some(seats.live_until_s);
                        seats.kept
                    } else {
                        clock.valid_room(now_s)
                    };
                    let blocked = mass * (1.0 - valid) * self.replicas;
                    if blocked <= 0.0 {
                        continue;
                    }
                    let ix =
                        checkout_outcome_ix(Outcome::Blocked).expect("checkout records blocked");
                    add_counter(
                        m,
                        h.checkouts[self.checkout_ix].requests[ix],
                        &mut self.requests[ix],
                        blocked,
                    );
                    if class == BOT {
                        client.bot_result(
                            outcome_ix(Outcome::Blocked),
                            blocked / self.amp.max(1.0),
                            m,
                            h,
                        );
                    } else if !matches!(class, ORPHAN | BOT_ORPHAN) {
                        clock.queued_s = queued_s;
                        clock.room_share = 0.0;
                        client.respond_with_visits(
                            k,
                            class,
                            blocked / self.amp.max(1.0),
                            seats
                                .as_ref()
                                .map_or(early / mass, |seats| seats.blocked_early),
                            Outcome::Blocked,
                            queued_s,
                            clock,
                            m,
                            h,
                            seats
                                .as_ref()
                                .map_or(&[][..], |seats| seats.blocked.as_slice()),
                        );
                    }
                    let remaining = mass * valid;
                    let early = remaining
                        * seats
                            .as_ref()
                            .map_or(early / mass, |seats| seats.live_early);
                    c.mass[2 * class] = remaining - early;
                    c.mass[2 * class + 1] = early;
                }
            }
            let cm: f64 = c.mass.iter().sum();
            mass += cm;
            let w = if age >= quantum {
                (age as f64 - centre).max(0.0) * dt_s
            } else {
                self.thread_wait
            };
            waited += cm * w;
            if let Some(clocks) = &mut self.clocks
                && let Some(arrival) = clocks.arrivals.get(&c.tick)
            {
                for (a, clock) in clocks.started.iter_mut().enumerate() {
                    let served = c.mass[2 * a] + c.mass[2 * a + 1];
                    clock.prior_s += served * arrival[a].prior_s;
                    clock.queued_s += served * queued_s;
                    clock.edge_s += served * arrival[a].edge_s;
                    clock.held_s += served * arrival[a].held_s;
                    clock.refresh_used += served * arrival[a].refresh_used;
                    clock.refresh_suppressed += served * arrival[a].refresh_suppressed;
                    clock.suppressed_refresh_used += served * arrival[a].suppressed_refresh_used;
                    clock.lottery_click_share += served * arrival[a].lottery_click_share;
                    clock.tarpit_share += served * arrival[a].tarpit_share;
                    let sessions = served
                        * if verify_room {
                            1.0
                        } else {
                            arrival[a].room_share
                        };
                    clock.room_share += sessions;
                    clock.room_until_s +=
                        sessions * room_expiries[a].unwrap_or(arrival[a].room_until_s);
                }
            }
            for (s, x) in self.started.iter_mut().zip(c.mass) {
                *s += x;
            }
            if let Some(clocks) = &mut self.clocks
                && clocks.deadlines.is_some()
                && self.queue.cohort_mut(c.tick).is_none()
            {
                clocks.arrivals.remove(&c.tick);
            }
        }
        if let Some(clocks) = &mut self.clocks {
            for (a, clock) in clocks.started.iter_mut().enumerate() {
                let served = self.started[2 * a] + self.started[2 * a + 1];
                if served > 0.0 {
                    clock.prior_s /= served;
                    clock.queued_s /= served;
                    clock.edge_s /= served;
                    clock.held_s /= served;
                    clock.refresh_used /= served;
                    clock.refresh_suppressed /= served;
                    clock.suppressed_refresh_used /= served;
                    clock.lottery_click_share /= served;
                    clock.tarpit_share /= served;
                    if clock.room_share > 0.0 {
                        clock.room_until_s /= clock.room_share;
                    }
                    clock.room_share /= served;
                }
            }
        }
        self.wait_s = if mass > 0.0 { waited / mass } else { 0.0 };
        let early: f64 = (0..CLASSES).map(|c| self.started[2 * c + 1]).sum();
        self.early = if mass > 0.0 { early / mass } else { 0.0 };
    }

    /// Started requests, due DB retries and this tick's compensations take a pool connection:
    /// patience `db_timeout_ms` (P2a D6); behind the gate, would-wait requests are refused
    /// (`too_many_clients`). The classes share the pool's outcome in proportion to what each
    /// has queued.
    fn connect(&mut self, k: usize, dt_s: f64, m: &mut Metrics, hist: HistId) {
        self.comp = [0.0; MAX_TRIES];
        self.comp[0] = self.started.iter().sum();
        for d in 1..self.tries {
            self.comp[d] = self.retry[d - 1].take(k)[0];
        }
        self.runs = [0.0; MAX_TRIES + 1];
        self.runs[0] = self.comp.iter().sum();
        for i in 1..=self.rerun.len() {
            self.runs[i] = self.rerun[i - 1].take(k)[0];
        }
        // shortcut: a re-run counts as DB try 0 when DB errors split over the tries; track
        // (re-run, DB try) pairs if re-runs that also hit DB errors matter
        self.comp[0] += self.runs[1..].iter().sum::<f64>();
        let ins = [
            self.comp.iter().sum::<f64>(),
            self.comp_in[0],
            self.comp_in[1],
        ];
        let inflow: f64 = ins.iter().sum();
        if self.store_down {
            if let Some(attempts) = &mut self.split_order_attempts {
                for (failed, incoming) in attempts.failed.iter_mut().zip(self.comp) {
                    *failed += incoming;
                }
            }
            if let Some(settlements) = &mut self.exponential_settlements {
                settlements.admit_pool(0.0, 1.0);
            }
            self.unavailable += ins[0];
            self.comp_unavailable += (ins[1] + ins[2]) * self.replicas;
            self.comp_retry = [ins[1], ins[2]];
            self.through = 0.0;
            self.conf_thr = 0.0;
            self.rest_thr = 0.0;
            self.pool_timeout = 0.0;
            self.refused = 0.0;
            self.comp_timeout = 0.0;
            self.comp_refused = 0.0;
            self.comp_abort = 0.0;
            self.comp_rerun = 0.0;
            self.pool_frac = 1.0;
            self.w_pool = Wait::default();
            return;
        }
        let before = self.pool.backlog + inflow;
        let svc = Service {
            mean_s: self.t_pool,
            scv: 1.0,
        };
        let (through, timeout, refused, wait) = if self.pool_bypass {
            (inflow, 0.0, 0.0, Wait::default())
        } else if self.gated {
            let unconn_ref = inflow * self.unconnected_frac;
            let live_in = inflow - unconn_ref;
            let r = self.pool.step(live_in, svc, dt_s, Some(self.db_timeout_s));
            (r.served, r.reneged, unconn_ref, r.wait)
        } else {
            let r = self.pool.step(inflow, svc, dt_s, Some(self.db_timeout_s));
            (r.served, r.reneged, 0.0, r.wait)
        };
        self.w_pool = wait;
        let frac = |x: f64| if before > 0.0 { x / before } else { 0.0 };
        let (ft, fo, fr) = (frac(through), frac(timeout), frac(refused));
        if let Some(attempts) = &mut self.split_order_attempts {
            attempts.admit_pool(self.comp, ft, fo + fr);
        }
        if let Some(settlements) = &mut self.exponential_settlements {
            settlements.admit_pool(ft, fo + fr);
        }
        let (mut thr, mut to, mut rf) = ([0.0; 3], [0.0; 3], [0.0; 3]);
        for c in 0..3 {
            let total = self.pool_q[c] + ins[c];
            (thr[c], to[c], rf[c]) = (total * ft, total * fo, total * fr);
            self.pool_q[c] = (total - thr[c] - to[c] - rf[c]).max(0.0);
        }
        (self.through, self.pool_timeout, self.refused) = (thr[0], to[0], rf[0]);
        (self.conf_thr, self.rest_thr) = (thr[1], thr[2]);
        // a compensation that fails its DB try runs again, without a cap (P2a D7)
        let reps = self.replicas;
        self.comp_timeout = (to[1] + to[2]) * reps;
        self.comp_refused = (rf[1] + rf[2]) * reps;
        (self.comp_abort, self.comp_rerun) = (0.0, 0.0);
        self.comp_retry = [to[1] + rf[1], to[2] + rf[2]];
        self.pool_frac = fate(to[0] + rf[0], ins[0]);
        let mass = thr.iter().sum::<f64>() * reps;
        observe_wait(m, hist, &mut self.pool_wait, mass, &self.w_pool, POOL);
    }

    fn predict_store_aborts(&mut self, wait_s: f64, timed_writes: bool) {
        self.store_aborts.forecast = 0.0;
        self.store_aborts.wait_s = 0.0;
        if !wait_s.is_finite() {
            return;
        }
        let pool_wait = self.w_pool.mean_s();
        if self.through > 0.0 && wait_s <= pool_wait + self.ok.mean {
            self.store_aborts.forecast = self.through;
            self.store_aborts.wait_s = wait_s;
            self.pool_frac = 1.0;
            // A timed write settles through its SQL transaction. Other purchases make the
            // stock decision at lock outflow, so hold their mass for the fault to resolve.
            if timed_writes {
                return;
            }
            let purchases = std::mem::take(&mut self.through);
            let mass = purchases * self.replicas;
            let inflow = self.comp.iter().sum::<f64>();
            for (a, (pending, input)) in self
                .store_aborts
                .purchases
                .iter_mut()
                .zip(self.comp)
                .enumerate()
            {
                let share = if inflow > 0.0 {
                    input / inflow
                } else {
                    f64::from(a == 0)
                };
                *pending += mass * share;
            }
        }
        if timed_writes {
            return;
        }
        for ((pending, through), service) in self
            .store_aborts
            .settlements
            .iter_mut()
            .zip([&mut self.conf_thr, &mut self.rest_thr])
            .zip([self.cf.mean, self.rs.mean])
        {
            if wait_s <= pool_wait + service {
                *pending += std::mem::take(through) * self.replicas;
            }
        }
    }

    fn finish_predicted_store_aborts(
        &mut self,
        k: usize,
        horizon: usize,
        m: &mut Metrics,
        hc: &CheckoutHandles,
    ) -> f64 {
        let mut purchases = std::mem::take(&mut self.store_aborts.purchases);
        let [waiting_purchase, waiting_confirm, waiting_restore] =
            std::mem::take(&mut self.pooler_waiting);
        purchases[0] += waiting_purchase;
        let mut settlements = std::mem::take(&mut self.store_aborts.settlements);
        settlements[0] += waiting_confirm;
        settlements[1] += waiting_restore;
        let total: f64 = purchases.iter().sum();
        let aborted = total + settlements.iter().sum::<f64>();
        let inv_rep = self.inv_replicas();
        let retried = schedule(
            total * inv_rep,
            &purchases[..self.tries - 1],
            total,
            &self.retry_delays,
            &mut self.retry,
            k,
            horizon,
        );
        for (input, lost) in self.comp_in.iter_mut().zip(settlements) {
            *input += lost * inv_rep;
        }
        add_counter(
            m,
            hc.errors[UNAVAILABLE],
            &mut self.errors[UNAVAILABLE],
            aborted,
        );
        add_counter(
            m,
            hc.retries,
            &mut self.retries,
            retried * self.replicas + settlements.iter().sum::<f64>(),
        );
        aborted
    }

    fn retry_settlement(&mut self, k: usize, orders: [f64; 2]) {
        if orders == [0.0; 2] {
            return;
        }
        let due = k.saturating_add(self.settlement_backoff_ticks);
        let pending = self.settlement_retries.entry(due).or_default();
        for (retried, mass) in pending.iter_mut().zip(orders) {
            *retried += mass;
        }
    }

    fn interrupt_store_waiters(&mut self, k: usize, timed_writes: bool) {
        let [purchases, confirms, restores] = std::mem::take(&mut self.pool_q);
        let [paused_purchases, paused_confirms, paused_restores] = self.resume_store();
        if let Some(attempts) = &mut self.split_order_attempts {
            attempts.fail_pool();
        }
        let inv_rep = self.inv_replicas();
        self.unavailable +=
            purchases + paused_purchases + std::mem::take(&mut self.lock_backlog) * inv_rep;
        let confirms = confirms + paused_confirms;
        let restores =
            restores + paused_restores + std::mem::take(&mut self.rest_backlog) * inv_rep;
        self.comp_unavailable += (confirms + restores) * self.replicas;
        if let Some(settlements) = &mut self.exponential_settlements {
            for tries in &mut settlements.attempts {
                tries.fail_pool();
            }
        } else if timed_writes && self.payment.is_some() {
            self.retry_settlement(k, [confirms, restores]);
        } else {
            self.comp_in[0] += confirms;
            self.comp_in[1] += restores;
        }
        self.pool.backlog = 0.0;
    }

    fn pause_store(&mut self, k: usize, dt_s: f64, cpu_slots: f64) {
        let arrivals = [
            std::mem::take(&mut self.through),
            std::mem::take(&mut self.conf_thr),
            std::mem::take(&mut self.rest_thr),
        ];
        let mass: f64 = arrivals.iter().sum();
        if mass > 0.0 {
            let free = (cpu_slots - self.paused_in_service.iter().sum::<f64>()).max(0.0);
            let start = free.min(mass) / mass;
            if let Some(attempts) = &mut self.split_order_attempts {
                attempts.pause(k, start);
            }
            if let Some(settlements) = &mut self.exponential_settlements {
                for tries in &mut settlements.attempts {
                    tries.pause(k, start);
                }
            }
            for (held, arrived) in self.paused_in_service.iter_mut().zip(arrivals) {
                *held += start * arrived;
            }
            if start < 1.0 {
                self.paused_waiting_mass += mass * (1.0 - start);
                self.paused_waiting
                    .push(k as u32, arrivals.map(|x| x * (1.0 - start)));
            }
        }
        let patience_ticks = ((self.db_timeout_s / dt_s).ceil() as usize).max(1);
        if let Some(cutoff) = k.checked_sub(patience_ticks) {
            let mut expired = 0.0;
            self.paused_waiting
                .age_out(cutoff as u32, |c| expired += c.mass.iter().sum::<f64>());
            let [purchases, confirms, restores] = self.pop_paused(expired);
            if let Some(attempts) = &mut self.split_order_attempts {
                attempts.expire_paused(cutoff as u32);
            }
            if let Some(settlements) = &mut self.exponential_settlements {
                for tries in &mut settlements.attempts {
                    tries.expire_paused(cutoff as u32);
                }
            }
            self.stmt_timeout += purchases;
            self.comp_timeout += (confirms + restores) * self.replicas;
            self.comp_retry[0] += confirms;
            self.comp_retry[1] += restores;
            self.pool_frac += (1.0 - self.pool_frac) * fate(purchases, self.comp.iter().sum());
        }
        self.lock_reneged = 0.0;
        self.lock_deadlock = 0.0;
        self.lock_served = 0.0;
        self.rest_served = 0.0;
        self.comp_deadlock = 0.0;
        self.stale = 0.0;
    }

    fn resume_store(&mut self) -> [f64; 3] {
        let mut resumed = std::mem::take(&mut self.paused_in_service);
        if let Some(attempts) = &mut self.split_order_attempts {
            attempts.resume();
        }
        if let Some(settlements) = &mut self.exponential_settlements {
            for tries in &mut settlements.attempts {
                tries.resume();
            }
        }
        if self.paused_waiting_mass > 0.0 {
            for (mass, queued) in resumed.iter_mut().zip(self.pop_paused(f64::INFINITY)) {
                *mass += queued;
            }
            self.paused_waiting_mass = 0.0;
        }
        resumed
    }

    fn pop_paused(&mut self, mass: f64) -> [f64; 3] {
        self.paused_chunks.clear();
        self.paused_waiting.pop_into(mass, &mut self.paused_chunks);
        let mut out = [0.0; 3];
        for chunk in &self.paused_chunks {
            for (sum, x) in out.iter_mut().zip(chunk.mass) {
                *sum += x;
            }
        }
        self.paused_waiting_mass = (self.paused_waiting_mass - out.iter().sum::<f64>()).max(0.0);
        out
    }

    /// Counts this tick's DB errors and re-runs each failed DB try after the checkout backoff,
    /// split over the tries in proportion to the pool inflow (F7); re-runs optimistic conflicts
    /// the same way over the runs (F8). Compensations re-run next tick (shortcut: without the
    /// backoff).
    fn errors_and_retries(
        &mut self,
        k: usize,
        horizon: usize,
        m: &mut Metrics,
        hc: &CheckoutHandles,
    ) -> f64 {
        let reps = self.replicas;
        let inv_rep = self.inv_replicas();
        let lock_err = self.lock_reneged * inv_rep;
        let aborted = self.aborted();
        let timeouts =
            (self.pool_timeout + self.stmt_timeout + lock_err) * reps + self.comp_timeout;
        for (code, mass) in [
            (DB_TIMEOUT, timeouts),
            (UNAVAILABLE, self.unavailable * reps + self.comp_unavailable),
            (TOO_MANY_CLIENTS, self.refused * reps + self.comp_refused),
            (SERIALIZATION, aborted * reps + self.comp_abort),
            (THROTTLED, self.nosql_throttled * reps),
            (CAS_TIMEOUT, self.nosql_cas_timeout * reps),
            (FENCING, self.fencing_err * reps),
        ] {
            add_counter(m, hc.errors[code], &mut self.errors[code], mass);
        }
        add_counter(
            m,
            hc.hot_row.unwrap_or(hc.errors[DEADLOCK]),
            &mut self.deadlocks,
            self.lock_deadlock + self.comp_deadlock,
        );
        let errs = self.pool_timeout
            + self.stmt_timeout
            + self.unavailable
            + self.refused
            + lock_err
            + aborted
            + self.lock_deadlock * inv_rep
            + self.nosql_throttled
            + self.nosql_cas_timeout
            + self.fencing_err;
        let (failed, by_attempt, inflow) = if let Some(attempts) = &mut self.split_order_attempts {
            let failed = std::mem::take(&mut attempts.failed);
            let total = failed.iter().sum();
            (total, failed, total)
        } else {
            (errs, self.comp, self.comp.iter().sum())
        };
        let retried = schedule(
            failed,
            &by_attempt[..self.tries - 1],
            inflow,
            &self.retry_delays,
            &mut self.retry,
            k,
            horizon,
        );
        let conflicts = match self.race {
            Race::Rerun => self.stale * inv_rep,
            Race::None | Race::LostUpdate | Race::Abort => 0.0,
        };
        // the conflicts of the last re-run run out: the client gets `error`
        let runs: f64 = self.runs.iter().sum();
        let reruns = schedule(
            conflicts,
            &self.runs[..self.rerun.len()],
            runs,
            &self.rerun_delays,
            &mut self.rerun,
            k,
            horizon,
        );
        let comp = self.comp_timeout
            + self.comp_unavailable
            + self.comp_refused
            + self.comp_abort
            + self.comp_rerun
            + self.comp_deadlock;
        add_counter(
            m,
            hc.retries,
            &mut self.retries,
            (retried + reruns) * reps + comp,
        );
        (failed - retried).max(0.0) * reps
    }

    /// 40001 aborts this tick, per replica.
    fn aborted(&self) -> f64 {
        let inv_rep = self.inv_replicas();
        match self.race {
            Race::Abort => self.stale * inv_rep,
            Race::None | Race::LostUpdate | Race::Rerun => 0.0,
        }
    }

    /// F10/D8: a request's idempotency claim and finish, two pooled autocommit writes
    /// (`stmt_time` + `commit_time` each). shortcut: charged per purchase try (a retry pays them
    /// again) and not on replays; split them out if key-write load matters.
    fn key_writes_s(&self, cost: &PgCost) -> f64 {
        if self.idempotency {
            2.0 * (cost.stmt.mean_s + cost.commit.mean_s)
        } else {
            0.0
        }
    }

    /// `(extra, exhausted)` of optimistic re-runs at stale fraction `q`: the expected time the
    /// re-runs and their backoffs add, and the share whose every run conflicts.
    fn rerun_times(&self, q: f64) -> (f64, f64) {
        if self.race != Race::Rerun {
            return (0.0, 0.0);
        }
        let (mut extra, mut at) = (0.0, 1.0);
        for bo in &self.rerun_backoff {
            at *= q;
            extra += at * (bo + self.t_conn);
        }
        (extra, at * q)
    }

    fn db_try_fail(&self, lock_frac: f64) -> f64 {
        if self.store_link_timeout || self.store_down {
            1.0
        } else {
            self.pool_frac + (1.0 - self.pool_frac) * lock_frac
        }
    }

    /// Buyer responses start with the first try and project completion using mean backoff.
    /// Each actual SQL retry still carries the claim through the modeled delay and write.
    fn project_split_order_retry(
        &self,
        faults: &Timeline,
        store_box: usize,
        k: usize,
        dt_s: f64,
    ) -> Option<(f64, f64, f64)> {
        self.split_order_attempts.as_ref()?;
        if !self.store_down && self.store_aborts.forecast <= 0.0 {
            return None;
        }
        let tick_ns = ns(dt_s);
        let now = (k as u64).saturating_mul(tick_ns);
        let mut failed_at = now.saturating_add(ns(self.store_aborts.wait_s));
        for &backoff in &self.backoff_mean {
            let retry_at = failed_at.saturating_add(ns(backoff).max(tick_ns));
            if faults.order_store_down_at(retry_at) {
                failed_at = retry_at;
            } else if let Some(interruption) = faults.interruption_after(store_box, retry_at)
                && interruption <= retry_at.saturating_add(ns(self.ok.mean))
            {
                failed_at = interruption;
            } else {
                return Some((0.0, (retry_at - now) as f64 / 1e9, 0.0));
            }
        }
        Some((1.0, 0.0, (failed_at - now) as f64 / 1e9))
    }

    /// `(tf, extra, all_fail)`: the mean time of a failed DB try (a pool or lock timeout waits
    /// out `db_timeout_ms`, a refusal is immediate), the expected time failed tries and their
    /// backoffs add before the last try, and the time when every try fails.
    fn retry_times(&self, e: f64) -> (f64, f64, f64) {
        let inv_rep = self.inv_replicas();
        let lock_err = self.lock_reneged * inv_rep;
        let aborted = self.aborted();
        let errs = self.store_aborts.forecast
            + self.pool_timeout
            + self.stmt_timeout
            + self.unavailable
            + self.refused
            + lock_err
            + aborted
            + self.lock_deadlock * inv_rep
            + self.nosql_throttled
            + self.nosql_cas_timeout
            + self.fencing_err;
        let tf = if errs > 0.0 {
            let lock_s = self.db_timeout_s.max(self.w_pool.mean_s());
            // a 40001 abort comes at the lock grant: about one connection hold in
            (self.store_aborts.forecast * self.store_aborts.wait_s
                + self.pool_timeout * self.db_timeout_s
                + self.stmt_timeout * (self.db_timeout_s + self.w_pool.mean_s())
                + lock_err * lock_s
                + (aborted + self.nosql_cas_timeout + self.fencing_err) * self.t_conn
                + self.lock_deadlock * inv_rep * self.t_refused)
                / errs
        } else {
            0.0
        };
        let (mut extra, mut all_fail) = (0.0, tf);
        for (d, bo) in self.backoff_mean.iter().enumerate() {
            extra += pow(e, d + 1) * (tf + bo);
            all_fail += tf + bo;
        }
        (tf, extra, all_fail)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::StockStrategy;

    fn cost() -> PgCost {
        let s = |mean_s| Service { mean_s, scv: 0.0 };
        PgCost {
            stmt: s(0.0003),
            commit: s(0.001),
            raft: None,
            app: s(0.002),
            cpu_wait_s: 0.0,
            shared_plain_reads: false,
            tso_s: 0.0,
            probes: 1,
            kv_cmd_s: 0.0,
            kv_script_s: 0.0,
        }
    }

    /// The row-lock hold `H` (F7): the walk of `program` from its first `locks_row` step
    /// through `Commit`, as (mean s, scv). Component variances add; the CPU wait counts as fixed.
    fn hold(program: &[Step], c: &PgCost) -> (f64, f64) {
        let p = walk(program, c, false, false);
        let scv = if p.hold > 0.0 {
            p.hold_var / (p.hold * p.hold)
        } else {
            0.0
        };
        (p.hold, scv)
    }

    fn purchase_hold(s: StockStrategy) -> f64 {
        hold(
            crate::sql::programs::program(&s, TxnKind::Purchase),
            &cost(),
        )
        .0
    }

    #[test]
    fn hold_walks_the_program() {
        let close = |a: f64, b: f64| assert!((a - b).abs() <= 1e-12, "{a} vs {b}");
        close(purchase_hold(StockStrategy::SelectForUpdate {}), 0.0039);
        close(purchase_hold(StockStrategy::ConditionalUpdate {}), 0.0016);
        close(purchase_hold(StockStrategy::NaiveRmw {}), 0.0016);
        // F7: a sold-out decision walks the lock step plus Commit
        close(
            hold(&[Step::UpdateDecrementIf, Step::Commit], &cost()).0,
            0.0013,
        );
        // constant services: no variance
        assert_eq!(
            hold(
                crate::sql::programs::program(
                    &StockStrategy::SelectForUpdate {},
                    TxnKind::Purchase
                ),
                &cost()
            )
            .1,
            0.0
        );
    }

    #[test]
    fn sold_out_walks_follow_the_exact_programs() {
        let c = cost();
        let so = |s: StockStrategy| {
            walk(
                crate::sql::programs::program(&s, TxnKind::Purchase),
                &c,
                false,
                true,
            )
        };
        // conditional update: the lock goes right after its statement, then Commit
        let p = so(StockStrategy::ConditionalUpdate {});
        assert!(p.locks && (p.hold - 0.0003).abs() <= 1e-12 && (p.mean - 0.0033).abs() <= 1e-12);
        // select for update: the locking read holds through app and Commit
        let p = so(StockStrategy::SelectForUpdate {});
        assert!(p.locks && (p.hold - 0.0033).abs() <= 1e-12);
        // naive read-modify-write never issues its update: no lock
        let p = so(StockStrategy::NaiveRmw {});
        assert!(!p.locks && p.hold == 0.0 && (p.mean - 0.0033).abs() <= 1e-12);
        // the naive per-user count adds one statement before the lock
        let p = walk(
            crate::sql::programs::program(&StockStrategy::ConditionalUpdate {}, TxnKind::Purchase),
            &c,
            true,
            false,
        );
        assert_eq!((p.stmts, p.commits), (3.0, 1.0));
    }

    #[test]
    fn snap_to_lock_runs_from_the_first_statement() {
        let c = cost();
        let snap = |s: StockStrategy, count_orders: bool| {
            walk(
                crate::sql::programs::program(&s, TxnKind::Purchase),
                &c,
                count_orders,
                false,
            )
            .snap_to_lock
        };
        let close = |a: f64, b: f64| assert!((a - b).abs() <= 1e-12, "{a} vs {b}");
        // Read + App before the UPDATE
        close(snap(StockStrategy::NaiveRmw {}, false), 0.0023);
        // the UPDATE is the first statement
        close(snap(StockStrategy::ConditionalUpdate {}, false), 0.0);
        // the naive count takes the snapshot: count + App before the UPDATE
        close(snap(StockStrategy::ConditionalUpdate {}, true), 0.0023);
        // the locking read is the first statement
        close(snap(StockStrategy::SelectForUpdate {}, false), 0.0);
    }

    /// F8: a 40001 abort releases the lock at the grant and an optimistic conflict holds it for
    /// its one statement, so the stale share shortens the hold.
    #[test]
    fn stale_share_holds_the_lock_briefly() {
        let c = cost();
        let naive = crate::sql::programs::program(&StockStrategy::NaiveRmw {}, TxnKind::Purchase);
        let (ok, so) = (walk(naive, &c, false, false), walk(naive, &c, false, true));
        let close = |a: f64, b: f64| assert!((a - b).abs() <= 1e-12, "{a} vs {b}");
        assert_eq!(stale_hold(Race::Abort, &c), (0.0, 0.0));
        assert_eq!(stale_hold(Race::None, &c), (0.0, 0.0));
        assert_eq!(stale_hold(Race::LostUpdate, &c), (0.0, 0.0));
        let rerun = stale_hold(Race::Rerun, &c);
        close(rerun.0, 0.0003);
        let fresh = hold_moments(1.0, 0.0, &ok, &so, (0.0, 0.0)).0;
        close(fresh, ok.hold);
        close(
            hold_moments(1.0, 0.5, &ok, &so, (0.0, 0.0)).0,
            0.5 * ok.hold,
        );
        close(
            hold_moments(1.0, 0.5, &ok, &so, rerun).0,
            0.5 * ok.hold + 0.5 * 0.0003,
        );
        // E[H²] of the stale share: variance plus mean²
        close(
            hold_moments(0.0, 1.0, &ok, &so, (0.002, 1e-6)).1,
            1e-6 + 0.002 * 0.002,
        );
        // a stale txn runs the pre-lock statements and never commits
        let (st, co) = cpu_work(Race::Abort, 1.0, 0.5, &ok, &so);
        close(st, 0.5 * ok.stmts + 0.5 * so.stmts);
        close(co, 0.5 * ok.commits);
        // an optimistic stale txn also runs its versioned UPDATE
        let (st, _) = cpu_work(Race::Rerun, 1.0, 0.5, &ok, &so);
        close(st, 0.5 * ok.stmts + 0.5 * (so.stmts + 1.0));
    }
}
