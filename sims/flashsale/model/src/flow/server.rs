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
use std::collections::VecDeque;

use failcraft_schema::{Backoff, Dist, LbAlgorithm, PerUserLimitCheck, Scenario, StockStrategy};

use super::client::{self, Client, MAX_TRIES, Sends};
use super::payment::{self, PaymentStage};
use super::race::{self, Race};
use super::sql;
use crate::entities::{Outcome, TxnKind};
use crate::metrics::{
    CAPTURED, CheckoutHandles, DB_TIMEOUT, DEADLOCK, FAILED, Handles, PAY_TIMEOUT, SERIALIZATION,
    TOO_MANY_CLIENTS, UNIQUE_VIOLATION, outcome_ix,
};
use crate::sql::programs::{Step, program};
use crate::sql::{deadlock_check_ns, lock_wait_timeout_ms, nodes, rules, times};
use crate::validate::{StoreCfg, Target, Topology};

/// Probe stages (F3) of the hold: the client uses 0–2.
const POOL: usize = 3;
const APP: usize = 4;
const LOCK: usize = 5;

/// Thread-queue classes: full try `a` (`0..MAX_TRIES`), double clicks, and orphans (mass whose
/// client already timed out; the server still works on it, P2a D3). Each class has a late and
/// an early component, so a chunk's components partition its mass.
const DC: usize = MAX_TRIES;
const ORPHAN: usize = MAX_TRIES + 1;
const CLASSES: usize = MAX_TRIES + 2;
const N: usize = 2 * CLASSES;

const OUTCOMES: [Outcome; 5] = [
    Outcome::Ok,
    Outcome::SoldOut,
    Outcome::PaymentFailed,
    Outcome::LimitExceeded,
    Outcome::Error,
];

/// One path's client answers per probe: `(outcome, weight, latency s)`; a probe's weights sum
/// to 1. Fixed capacity, so a tick allocates nothing.
#[derive(Clone, Copy)]
struct Answers {
    n: usize,
    e: [(Outcome, f64, f64); 2 * PROBES],
}

impl Answers {
    fn new() -> Answers {
        Answers {
            n: 0,
            e: [(Outcome::Ok, 0.0, 0.0); 2 * PROBES],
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
}

fn var(s: Service) -> f64 {
    s.scv * s.mean_s * s.mean_s
}

fn service(d: &Dist) -> Service {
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
        // ponytail: the snapshot is taken at the first statement's submit, not when it runs,
        // so the RR window is about one W_cpu too long; a Task 9 window term if it matters
        if runs && snapshot.is_none() {
            snapshot = Some(p.mean);
        }
        let takes_lock = s.locks_row() || (c.shared_plain_reads && s == Step::Read);
        if takes_lock && !p.locks {
            p.snap_to_lock = p.mean - snapshot.unwrap_or(p.mean);
        }
        match s {
            Step::CountUserOrders if !count_orders => {}
            Step::UpdateLiteral(d) | Step::UpdateIfVersion(d) if sold_out && d < 0 => {
                p.commit(c, locked);
                break;
            }
            Step::UpdateDecrementIf if sold_out => {
                p.locks = true;
                p.stmt(c, true);
                p.commit(c, false);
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
            // flow refuses row_per_unit and bucketed (`kind_flow_arm`);
            // unreachable until it models them
            | Step::ClaimSkipLocked
            | Step::MarkReserved
            | Step::MarkFree
            | Step::ProbeDecrement
            // flow refuses nosql (`kind_flow_arm`)
            | Step::PutLiteral(_)
            | Step::PutIfVersion(_)
            | Step::PutDecrementIf
            | Step::PutProbe
            | Step::PutIncrement
            | Step::PutOrder
            // flow refuses redis_lock and advisory_lock (`kind_flow_arm`)
            | Step::AcquireKvLock
            | Step::AdvisoryLock
            | Step::ReleaseKvLock
            | Step::AdvisoryUnlock => {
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
        Target::Replica { checkout, .. } => {
            f64::from(topo.checkouts[checkout].cfg.threads_per_replica)
        }
        Target::Lb(l) => topo.lbs[l]
            .targets
            .iter()
            .map(|&t| threads_behind(topo, t))
            .sum(),
        Target::Pods { .. } | Target::Gateway(_) => {
            unreachable!("k8s kinds rejected by check_kinds for flow")
        }
    }
}

/// Adds share `w` of the sends to every box from `t` down (F6). A checkout front spreads over
/// all its replicas; an LB's replica target is one replica.
fn route(topo: &Topology, t: Target, w: f64, checkouts: &mut [f64], lbs: &mut [f64]) {
    match t {
        Target::Replica { checkout, .. } => checkouts[checkout] += w,
        Target::Lb(l) => {
            lbs[l] += w;
            let lb = &topo.lbs[l];
            // ponytail: algorithm differences under load are not modelled
            let weight = |t: Target| match lb.algorithm {
                LbAlgorithm::RoundRobin => 1.0,
                LbAlgorithm::LeastConn | LbAlgorithm::P2c => threads_behind(topo, t),
            };
            let total: f64 = lb.targets.iter().map(|&t| weight(t)).sum();
            if total > 0.0 {
                for &t in &lb.targets {
                    route(topo, t, w * weight(t) / total, checkouts, lbs);
                }
            }
        }
        Target::Pods { .. } | Target::Gateway(_) => {
            unreachable!("k8s kinds rejected by check_kinds for flow")
        }
    }
}

/// Mean of the checkout backoff before DB retry `r` (full jitter: half the bound).
fn backoff_mean_s(b: &Backoff, r: usize) -> f64 {
    let bound = client::backoff_bound_s(b, r);
    match b {
        Backoff::FullJitter { .. } | Backoff::DecorrelatedJitter { .. } => bound / 2.0,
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

fn add_counter(m: &mut Metrics, id: CounterId, carry: &mut Carry, mass: f64) {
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

/// One checkout: its stations model one replica fed `share / replicas` (F6).
struct Group {
    replicas: f64,
    /// Share of all sends that reach this checkout.
    share: f64,
    threads: Station,
    queue: Fifo<N>,
    pool: Station,
    /// Threads never outnumber connections: no pool wait, no gate refusal.
    pool_bypass: bool,
    /// `Σ replicas·pool_size > max_connections`: would-wait requests are refused.
    gated: bool,
    db_timeout_s: f64,
    /// DB tries per purchase (capped at `MAX_TRIES`).
    tries: usize,
    idempotency: bool,
    count_orders: bool,
    check: PerUserLimitCheck,
    payment: Option<usize>,
    pay: Option<PaymentStage>,
    /// Confirm and restore walks (F9).
    cf: Path,
    rs: Path,
    /// This tick's compensations reaching the pool, per replica: confirm, restore.
    comp_in: [f64; 2],
    /// Compensations that failed a DB try, re-run next tick without a cap, per replica.
    comp_retry: [f64; 2],
    /// Pool backlog by class, per replica: purchase, confirm, restore.
    pool_q: [f64; 3],
    /// Through the pool this tick, per replica: confirms and restores.
    conf_thr: f64,
    rest_thr: f64,
    /// This tick's compensation DB errors (total mass): timeouts, refusals, 40001s and
    /// optimistic re-runs.
    comp_timeout: f64,
    comp_deadlock: f64,
    comp_refused: f64,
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
    dc_wait: VecDeque<(f64, f64, f64, usize)>,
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
    requests: [Carry; 5],
    errors: [Carry; 4],
    deadlocks: Carry,
    retries: Carry,
    pool_wait: Carry,
    /// Chunks the thread station started this tick.
    scratch: Vec<Chunk<N>>,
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
    purchase: &'static [Step],
    confirm: &'static [Step],
    restore: &'static [Step],
    /// Double-click delay probes: the resend delay of F10's overlap; and their mean.
    dc_delays: [f64; PROBES],
    dc_mean_s: f64,
    group_commit: Option<sql::GroupCommit>,
    batches: Carry,
    deadlock_check_s: Option<f64>,
    lock_wait_timeout_s: f64,
    race: Race,
    /// This tick's stale fraction (F8).
    q: f64,
    cost: PgCost,
    cpu: Station,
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
    /// Early share of the captures (F9), for the fairness estimate.
    early_captured: f64,
    confirmed: Carry,
    commits: Carry,
    aborts: Carry,
    lock_waits: Carry,
    lock_wait: Carry,
    /// Per payment box: captured, failed, timeout.
    pay_counts: Vec<[Carry; 3]>,
}

impl Server {
    /// `horizon_ticks` is the run's tick count: retry mass due at or after it is dropped.
    pub(crate) fn new(topo: &Topology, s: &Scenario, dt_s: f64, horizon_ticks: usize) -> Server {
        let store = topo.stock_store;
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
        let max_connections =
            f64::from(cfg.max_connections().expect("Flow lock station needs SQL"));
        let gated = total_pool > max_connections;
        let strategy = cfg.strategy();
        let purchase = program(strategy, TxnKind::Purchase);
        let confirm = program(cfg.strategy(), TxnKind::Confirm);
        let restore = program(cfg.strategy(), TxnKind::Restore);
        let race = sql::race_for(cfg);
        let mut cost = PgCost {
            stmt: service(stmt),
            commit: service(commit),
            raft: match cfg {
                StoreCfg::DistributedSql(c) => Some(service(&c.raft_rtt)),
                _ => None,
            },
            app: Service {
                mean_s: 0.0,
                scv: 0.0,
            },
            cpu_wait_s: 0.0,
            shared_plain_reads: rules(cfg).shared_plain_reads,
        };
        let p_ok = if s.skus[0].stock > 0 { 1.0 } else { 0.0 };
        let timeout_s = f64::from(s.buyers.timeout_ms) / 1e3;
        let timeout_ticks = ((timeout_s / dt_s).ceil() as usize).max(1);
        let groups = topo
            .checkouts
            .iter()
            .zip(&co_share)
            .map(|(c, &share)| {
                let cfg = &c.cfg;
                let pool_servers = if gated {
                    max_connections * f64::from(cfg.pool_size) / total_pool
                } else {
                    f64::from(cfg.pool_size)
                };
                // ponytail: DB tries cap at MAX_TRIES; the mass left after 10 failures is
                // e^10 of the attempts.
                let tries = (cfg.retry.max_attempts as usize).clamp(1, MAX_TRIES);
                // ponytail: optimistic re-runs cap at MAX_TRIES too
                let reruns = match (race, strategy) {
                    (Race::Rerun, StockStrategy::Optimistic { max_retries }) => {
                        (*max_retries as usize).min(MAX_TRIES)
                    }
                    _ => 0,
                };
                let mut g = Group {
                    replicas: f64::from(cfg.replicas),
                    share,
                    threads: Station::new(f64::from(cfg.threads_per_replica)),
                    queue: Fifo::default(),
                    pool: Station::new(pool_servers),
                    pool_bypass: f64::from(cfg.threads_per_replica) <= pool_servers,
                    gated,
                    db_timeout_s: f64::from(cfg.db_timeout_ms) / 1e3,
                    tries,
                    idempotency: cfg.idempotency,
                    count_orders: cfg.per_user_limit_check == PerUserLimitCheck::Naive,
                    check: cfg.per_user_limit_check,
                    payment: c.payment,
                    pay: c.payment.map(|p| {
                        PaymentStage::new(
                            &topo.payments[p].1,
                            s.payment_window_ms,
                            dt_s,
                            horizon_ticks,
                        )
                    }),
                    cf: Path::default(),
                    rs: Path::default(),
                    comp_in: [0.0; 2],
                    comp_retry: [0.0; 2],
                    pool_q: [0.0; 3],
                    conf_thr: 0.0,
                    rest_thr: 0.0,
                    comp_timeout: 0.0,
                    comp_deadlock: 0.0,
                    comp_refused: 0.0,
                    comp_abort: 0.0,
                    comp_rerun: 0.0,
                    rest_backlog: 0.0,
                    rest_served: 0.0,
                    early: 0.0,
                    limited: 0.0,
                    arrived: 0.0,
                    begun: 0.0,
                    dc_wait: VecDeque::with_capacity(timeout_ticks.min(horizon_ticks)),
                    app: service(&cfg.app_time),
                    app_q: std::array::from_fn(|j| quantile_s(&cfg.app_time, probe_u(APP, j))),
                    retry: Vec::new(),
                    retry_delays: Vec::new(),
                    backoff_mean: (1..tries)
                        .map(|r| backoff_mean_s(&cfg.retry.backoff, r))
                        .collect(),
                    hbar: 0.0,
                    t_conn: 0.0,
                    t_pool: 0.0,
                    ok: Path::default(),
                    so: Path::default(),
                    started: [0.0; N],
                    wait_s: 0.0,
                    thread_wait: 0.0,
                    comp: [0.0; MAX_TRIES],
                    through: 0.0,
                    pool_timeout: 0.0,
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
                g.ok = walk(purchase, &cost, g.count_orders, false);
                g.so = walk(purchase, &cost, g.count_orders, true);
                g.cf = walk(confirm, &cost, false, false);
                g.rs = walk(restore, &cost, false, false);
                g.t_conn = p_ok * g.ok.mean + (1.0 - p_ok) * g.so.mean;
                g.t_pool = g.t_conn;
                g.hbar = g.t_conn;
                g
            })
            .collect();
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
            purchase,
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
            deadlock_check_s: deadlock_check_ns(cfg).map(|ns| f64::from(ns) / 1e9),
            lock_wait_timeout_s: lock_wait_timeout_ms(cfg)
                .map_or(f64::INFINITY, |ms| f64::from(ms) / 1e3),
            race,
            q: 0.0,
            cost,
            cpu: Station::new(f64::from(cores)),
            lock: Station::new(1.0),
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
                ..FlowFacts::default()
            },
            lost_var: 0.0,
            early_captured: 0.0,
            confirmed: Carry::default(),
            commits: Carry::default(),
            aborts: Carry::default(),
            lock_waits: Carry::default(),
            lock_wait: Carry::default(),
            pay_counts: topo.payments.iter().map(|_| Default::default()).collect(),
        }
    }

    pub(crate) fn facts(&self) -> &FlowFacts {
        &self.facts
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
            for c in g
                .requests
                .iter()
                .chain(&g.errors)
                .chain([&g.retries, &g.pool_wait])
                .chain(self.deadlock_check_s.map(|_| &g.deadlocks))
            {
                push(c.total());
            }
        }
        for v in [
            self.cpu.backlog,
            self.lock.backlog,
            self.p_ok,
            self.cost.cpu_wait_s,
        ] {
            push(v);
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
        let carries = [
            &self.confirmed,
            &self.commits,
            &self.aborts,
            &self.lock_waits,
            &self.lock_wait,
        ];
        for c in carries
            .into_iter()
            .chain(self.group_commit.as_ref().map(|_| &self.batches))
            .chain(&self.lb_forwarded)
            .chain(self.pay_counts.iter().flatten())
        {
            push(c.total());
        }
    }

    /// Integrates tick `k`: threads and pools per checkout, then the store's row lock and CPU,
    /// then the client outcomes of the requests threads started, then replays.
    pub(crate) fn step(
        &mut self,
        k: usize,
        sends: Sends,
        client: &mut Client,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let total: f64 =
            sends.full.iter().sum::<f64>() + sends.replay.iter().sum::<f64>() + sends.double_click;
        for (l, (share, carry)) in self.lb_share.iter().zip(&mut self.lb_forwarded).enumerate() {
            add_counter(m, h.lb_forwarded[l], carry, total * share);
        }
        for (g, grp) in self.groups.iter_mut().enumerate() {
            self.cost.app = grp.app;
            grp.ok = walk(self.purchase, &self.cost, grp.count_orders, false);
            grp.so = walk(self.purchase, &self.cost, grp.count_orders, true);
            grp.cf = walk(self.confirm, &self.cost, false, false);
            grp.rs = walk(self.restore, &self.cost, false, false);
            // payments due now (F9): captures confirm, failures and timeouts restore
            if let (Some(pay), Some(stage)) = (grp.payment, grp.pay.as_mut()) {
                let d = stage.due(k);
                let (ids, c) = (&h.payments[pay], &mut self.pay_counts[pay]);
                add_counter(
                    m,
                    ids[CAPTURED],
                    &mut c[CAPTURED],
                    d.captured + d.late_captured,
                );
                add_counter(m, ids[FAILED], &mut c[FAILED], d.failed);
                add_counter(m, ids[PAY_TIMEOUT], &mut c[PAY_TIMEOUT], d.timed_out);
                self.facts.late_captures += d.late_captured;
                self.early_captured += d.early_captured;
                grp.comp_retry[0] += d.captured / grp.replicas;
                grp.comp_retry[1] += (d.failed + d.timed_out) / grp.replicas;
            }
            grp.comp_in = grp.comp_retry;
            grp.admit(
                k,
                &sends,
                self.quantum,
                self.timeout_ticks,
                self.dt_s,
                client,
                m,
                h,
            );
            grp.connect(k, self.dt_s, m, h.checkouts[g].pool_wait);
        }
        self.db(k, m, h);
        for g in 0..self.groups.len() {
            self.groups[g].errors_and_retries(k, self.horizon_ticks, m, &h.checkouts[g]);
            self.respond(k, g, client, m, h);
        }
        let mix = client.replay_mix();
        let (dt, timeout_s, timeout_ticks) = (self.dt_s, self.timeout_s, self.timeout_ticks);
        for (g, grp) in self.groups.iter_mut().enumerate() {
            let hc = &h.checkouts[g];
            let mut answer = |try_ix: usize, mass: f64, early: f64, lat: f64| {
                if lat > timeout_s {
                    client.timeout(k, try_ix, mass, early, true, m, h);
                }
                for (o, &share) in OUTCOMES.iter().zip(&mix) {
                    if share > 0.0 {
                        let ix = outcome_ix(*o);
                        add_counter(m, hc.requests[ix], &mut grp.requests[ix], mass * share);
                        if lat <= timeout_s {
                            client.respond(k, try_ix, mass * share, early, *o, lat, m, h);
                        }
                    }
                }
            };
            for a in 1..MAX_TRIES {
                let r = sends.replay[a] * grp.share;
                if r > 0.0 {
                    answer(a, r, sends.early, grp.thread_wait);
                }
            }
            // with idempotency on, a double click replays its original's answer (F10): it
            // queues for a thread behind everything sent before it, then waits out what is
            // left of the original's hold. ponytail: the thread it holds meanwhile is not
            // counted.
            let dc = sends.double_click * grp.share;
            if grp.idempotency && dc > 0.0 {
                grp.dc_wait
                    .push_back((grp.arrived, dc, dc * sends.early, k));
            }
            let rest = (grp.hbar - self.dc_mean_s).max(0.0);
            while let Some(&(at, d, de, sent)) = grp.dc_wait.front() {
                let age = k - sent;
                // the positions are long running sums: allow their rounding
                if at - grp.begun <= 1e-9 * (1.0 + at) {
                    answer(MAX_TRIES, d, de / d, age as f64 * dt + rest);
                } else if age >= timeout_ticks {
                    answer(MAX_TRIES, d, de / d, f64::INFINITY);
                } else {
                    break;
                }
                grp.dc_wait.pop_front();
            }
        }
        self.lag(m, h);
    }

    /// The store: the row lock and its decisions on purchases and restores, then the CPU work
    /// of the txns it let through and of the confirms (F7, F9). The CPU wait feeds next tick's
    /// walks.
    fn db(&mut self, k: usize, m: &mut Metrics, h: &Handles) {
        let sh = &h.stores[self.store];
        let p = self.p_ok;
        let into_lock = |g: &Group| g.through * g.replicas;
        let restores_in = |g: &Group| g.rest_thr * g.replicas;
        let purchases: f64 = self.groups.iter().map(into_lock).sum();
        let arrivals: f64 = purchases + self.groups.iter().map(restores_in).sum::<f64>();
        let weight = |g: &Group| {
            if purchases > 0.0 {
                into_lock(g) / purchases
            } else {
                g.share
            }
        };
        let batch = self.group_commit.as_ref().map(|config| {
            let writer = writer_path(&self.cost);
            let queued = self.groups.iter().map(|g| g.lock_backlog).sum();
            let (members, window_s) = config.batch(queued, purchases / self.dt_s, writer.mean);
            let mean = (writer.mean + window_s) / members;
            let m2 = mean * mean + writer.hold_var / (members * members);
            (members, window_s, mean, m2)
        });
        // row lock: hold mix by success share, stale share, restores and checkout, patience
        // db_timeout − pool wait. The stale share lags one tick like `p`.
        let qs = self.q;
        let stale_h = stale_hold(self.race, &self.cost);
        let (mut mean, mut m2, mut patience) = (0.0, 0.0, 0.0);
        for g in &mut self.groups {
            let (wp, wr) = if arrivals > 0.0 {
                (into_lock(g) / arrivals, restores_in(g) / arrivals)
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
        let svc = Service {
            mean_s: mean,
            scv: if mean > 0.0 {
                m2 / (mean * mean) - 1.0
            } else {
                0.0
            },
        };
        let before = self.lock.backlog + arrivals;
        let mut r = self.lock.step(arrivals, svc, self.dt_s, Some(patience));
        let deadlocks = if self.deadlock_check_s.is_some() {
            sql::trim_deadlocks(&mut self.lock, &mut r.wait)
        } else {
            0.0
        };
        self.w_lock = r.wait;
        let (fs, fr, fd) = if before > 0.0 {
            (r.served / before, r.reneged / before, deadlocks / before)
        } else {
            (0.0, 0.0, 0.0)
        };
        // race window (F8): mass-weighted over the checkouts' purchases (ponytail: restores
        // share it); `λ_c` is this tick's commits, restores included
        let w: f64 = self
            .groups
            .iter()
            .map(|g| {
                weight(g)
                    * race::window_s(
                        self.race,
                        g.app.mean_s,
                        self.cost.cpu_wait_s,
                        r.wait.mean_s(),
                        g.ok.snap_to_lock,
                    )
            })
            .sum();
        let (mut out, mut out_r) = (0.0, 0.0);
        for g in &mut self.groups {
            let total = g.lock_backlog + g.through * g.replicas;
            g.lock_served = total * fs;
            g.lock_reneged = total * fr;
            g.lock_deadlock = total * fd;
            g.lock_backlog = total - g.lock_served - g.lock_reneged - g.lock_deadlock;
            let total = g.rest_backlog + g.rest_thr * g.replicas;
            g.rest_served = total * fs;
            let reneged = total * fr;
            g.comp_deadlock = total * fd;
            g.rest_backlog = total - g.rest_served - reneged - g.comp_deadlock;
            // Failed restores run again (P2a D7).
            g.comp_timeout += reneged;
            g.comp_retry[1] += (reneged + g.comp_deadlock) / g.replicas;
            out += g.lock_served;
            out_r += g.rest_served;
        }
        let a = w / self.dt_s;
        let q = match self.race {
            Race::Abort | Race::Rerun => race::stale_in_tick(out, self.facts.row, a, out_r),
            Race::None | Race::LostUpdate => 0.0,
        };
        self.q = q;
        self.lock_frac = fate(r.reneged + deadlocks, arrivals);
        if self.race == Race::Abort {
            // 40001 is a DB error like a lock timeout: it fails the DB try (F7)
            self.lock_frac += (1.0 - self.lock_frac) * q;
        }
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
            g.comp_retry[1] += stale_r / g.replicas;
        }
        // decisions at lock outflow: a fresh decrement succeeds while R > 0; a success a
        // per-user check refuses is rolled back (F10)
        let dt = self.dt_s;
        let f = &mut self.facts;
        let stale = out * q;
        let decided = out - stale;
        let restored = out_r * (1.0 - q);
        let kept = if out > 0.0 { 1.0 - limited / out } else { 1.0 };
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
                let s = decided.min(f.row.max(0.0));
                f.row += restored - s * kept;
                s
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
        self.p_ok = if decided > 0.0 {
            success / decided
        } else if f.row > 0.0 {
            1.0
        } else {
            0.0
        };
        // an order without a payment link confirms at commit (P2a D5); one with a link calls
        // the provider now (F9); a confirm commits when it gets its connection
        let mut confirmed = 0.0;
        for g in &mut self.groups {
            let mine = if out > 0.0 {
                orders * g.lock_served / out
            } else {
                0.0
            };
            match g.pay.as_mut() {
                Some(stage) => stage.start(k, mine, g.early),
                None => confirmed += mine,
            }
            confirmed += g.conf_thr * g.replicas;
        }
        f.confirmed += confirmed;
        add_counter(m, h.skus[0].confirmed, &mut self.confirmed, confirmed);
        let confirms: f64 = self.groups.iter().map(|g| g.conf_thr * g.replicas).sum();
        let purchase_commits = if let Some((members, ..)) = batch {
            let commits = decided / members;
            let samples = self.batches.add(commits);
            if samples > 0 {
                m.observe_ns_n(sh.batch_size, members.round() as u64, samples);
            }
            commits
        } else {
            decided
        };
        add_counter(
            m,
            sh.commit,
            &mut self.commits,
            purchase_commits + restored + confirms,
        );
        add_counter(
            m,
            sh.abort,
            &mut self.aborts,
            r.reneged + deadlocks + stale + out_r * q,
        );
        let through = out + out_r;
        add_counter(
            m,
            sh.lock_waits,
            &mut self.lock_waits,
            through * r.wait.survival(0.0),
        );
        observe_wait(
            m,
            sh.lock_wait[0],
            &mut self.lock_wait,
            through,
            &r.wait,
            LOCK,
        );
        // CPU: the statements of the txns through the lock and of the confirms (ponytail: the
        // few statements a reneged txn ran before its lock wait are not charged, and a stale
        // restore is charged in full)
        let p = self.p_ok;
        let (mut stmts, mut commits) = (0.0, 0.0);
        for g in &self.groups {
            let (st, co) = cpu_work(self.race, p, q, &g.ok, &g.so);
            let conf = g.conf_thr * g.replicas;
            stmts += g.lock_served * st + g.rest_served * g.rs.stmts + conf * g.cf.stmts;
            commits += g.lock_served * co + g.rest_served * g.rs.commits + conf * g.cf.commits;
        }
        if batch.is_some() {
            // Member walks exclude the shared write; charge it once per fluid batch.
            stmts += purchase_commits;
            commits += purchase_commits;
        }
        let (s, c) = (self.cost.stmt, self.cost.commit);
        let mut n = stmts + commits;
        let (mut work, mut m2) = (
            stmts * s.mean_s + commits * c.mean_s,
            stmts * (var(s) + s.mean_s * s.mean_s) + commits * (var(c) + c.mean_s * c.mean_s),
        );
        if let Some(check_s) = self.deadlock_check_s {
            let waiting = arrivals * r.wait.survival(0.0);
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
                scv: if mean > 0.0 {
                    m2 / (mean * mean) - 1.0
                } else {
                    0.0
                },
            }
        } else {
            s
        };
        let rc = self.cpu.step(n, cpu_svc, self.dt_s, None);
        self.cost.cpu_wait_s = rc.wait.mean_s();
        m.set_gauge(sh.cpu_busy, rc.busy);
        m.set_gauge(sh.queue_depth, self.cpu.backlog);
    }

    /// Client outcomes of the requests group `g`'s threads started this tick (F5, F6), with
    /// their payment (F9) and, for a resend whose original succeeded, the per-user check (F10).
    fn respond(&mut self, k: usize, g: usize, client: &mut Client, m: &mut Metrics, h: &Handles) {
        let (w_lock, timeout_s, p, q) = (self.w_lock, self.timeout_s, self.p_ok, self.q);
        let has_limit = self.facts.per_user_limit.is_some();
        let grp = &mut self.groups[g];
        let e = grp.pool_frac + (1.0 - grp.pool_frac) * self.lock_frac;
        let (rerun_extra, exhausted) = grp.rerun_times(q);
        // every DB try fails, or a try's optimistic re-runs run out (P2a D7)
        let fail = 1.0 - (1.0 - pow(e, grp.tries)) * (1.0 - exhausted);
        let (_, retry_extra, all_fail) = grp.retry_times(e);
        let extra = retry_extra + rerun_extra;
        let app_mean = grp.app.mean_s;
        let path_lat = |path: &Path, j: usize| {
            let lock = if path.locks {
                w_lock.quantile_s(probe_u(LOCK, j))
            } else {
                0.0
            };
            grp.wait_s
                + grp.w_pool.quantile_s(probe_u(POOL, j))
                + path.apps * grp.app_q[j]
                + (path.mean - path.apps * app_mean)
                + lock
                + extra
        };
        let lat_ok: [f64; PROBES] = std::array::from_fn(|j| path_lat(&grp.ok, j));
        let lat_so: [f64; PROBES] = std::array::from_fn(|j| path_lat(&grp.so, j));
        let lat_err = grp.wait_s + all_fail;
        let to_err = if lat_err > timeout_s { 1.0 } else { 0.0 };
        // an order's payment, then its confirm or restore (F9)
        let w_pool = grp.w_pool.mean_s();
        let t_confirm = w_pool + grp.cf.mean;
        let t_restore = w_pool + grp.rs.mean + if grp.rs.locks { w_lock.mean_s() } else { 0.0 };
        let mut ok_path = Answers::new();
        for (j, &l_ok) in lat_ok.iter().enumerate() {
            match &grp.pay {
                None => ok_path.push(Outcome::Ok, 1.0, l_ok),
                Some(s) if s.lat[j] <= s.deadline_s => {
                    let l = l_ok + s.lat[j];
                    ok_path.push(Outcome::Ok, 1.0 - s.fail, l + t_confirm);
                    ok_path.push(Outcome::PaymentFailed, s.fail, l + t_restore);
                }
                Some(s) => {
                    ok_path.push(Outcome::PaymentFailed, 1.0, l_ok + s.deadline_s + t_restore)
                }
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
        // per path, [mass, early] of answers: try 0, then the rest
        let mut acc = [[[0.0; 2]; 2]; 3];
        // the checkout answers every started request, orphans included
        let mut counts = [0.0; 5];
        let (mut duplicates, mut limited, mut succeeded) = (0.0, 0.0, 0.0);
        for class in 0..CLASSES {
            let (l, e_m) = (
                grp.started[2 * class] * reps,
                grp.started[2 * class + 1] * reps,
            );
            let mass = l + e_m;
            if mass <= 0.0 {
                continue;
            }
            let m_ok = mass * (1.0 - fail) * p;
            let (m_lim, m_dup) = if class == DC {
                (m_ok * refused, m_ok * dup)
            } else {
                (0.0, 0.0)
            };
            let masses = [m_ok - m_lim, mass * (1.0 - fail) * (1.0 - p), m_lim];
            let m_err = mass * fail;
            succeeded += m_ok;
            limited += m_lim;
            duplicates += m_dup;
            for o in OUTCOMES {
                counts[outcome_ix(o)] += masses
                    .iter()
                    .zip(&paths)
                    .map(|(x, a)| x * a.share(o))
                    .sum::<f64>();
            }
            counts[outcome_ix(Outcome::Error)] += m_err;
            if class == ORPHAN {
                continue;
            }
            let early = e_m / mass;
            let try_ix = if class == DC { MAX_TRIES } else { class };
            let timed_out =
                masses.iter().zip(late).map(|(x, t)| x * t).sum::<f64>() + m_err * to_err;
            if timed_out > 0.0 {
                client.timeout(k, try_ix, timed_out, early, grp.idempotency, m, h);
            }
            let m_err = m_err * (1.0 - to_err);
            if m_err > 0.0 {
                client.respond(k, try_ix, m_err, early, Outcome::Error, lat_err, m, h);
            }
            let row = usize::from(class != 0);
            for (acc, x) in acc.iter_mut().zip(masses) {
                acc[row][0] += x;
                acc[row][1] += x * early;
            }
        }
        for (answers, acc) in paths.iter().zip(acc) {
            for (row, [mass, early]) in acc.into_iter().enumerate() {
                if mass <= 0.0 {
                    continue;
                }
                let try_ix = if row == 0 { 0 } else { MAX_TRIES };
                let part = mass / PROBES as f64;
                for &(o, w, l) in answers.all() {
                    if l <= timeout_s && w > 0.0 {
                        client.respond(k, try_ix, part * w, early / mass, o, l, m, h);
                    }
                }
            }
        }
        let hc = &h.checkouts[g];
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
        // ponytail: only double clicks are resends here; a full retry after a client timeout
        // whose original also succeeded is not counted (track timeout resends in `Sends`)
        let f = &mut self.facts;
        f.duplicates += duplicates * confirm_share;
        if has_limit {
            // ponytail: a buyer with three or more orders counts once per extra order
            f.over_limit += duplicates * confirm_share;
        }
    }

    /// Next tick's lagged path times, and the gauges.
    fn lag(&mut self, m: &mut Metrics, h: &Handles) {
        let (p, w_lock) = (self.p_ok, self.w_lock.mean_s());
        let mut open = 0.0;
        for (g, grp) in self.groups.iter_mut().enumerate() {
            let conn = |path: &Path| path.mean + if path.locks { w_lock } else { 0.0 };
            grp.t_conn = p * conn(&grp.ok) + (1.0 - p) * conn(&grp.so);
            let (t_cf, t_rs) = (conn(&grp.cf), conn(&grp.rs));
            let e = grp.pool_frac + (1.0 - grp.pool_frac) * self.lock_frac;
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
                let t_pay = s.mean_held_s() + grp.w_pool.mean_s() + cs * t_cf + (1.0 - cs) * t_rs;
                let orders =
                    (1.0 - pow(e, grp.tries)) * (1.0 - exhausted) * p * (1.0 - grp.limited);
                hbar += orders * t_pay;
            }
            grp.hbar = hbar + rerun_extra;
            // the pool serves purchases, confirms and restores
            let held = grp.through * grp.t_conn + grp.conf_thr * t_cf + grp.rest_thr * t_rs;
            let thr = grp.through + grp.conf_thr + grp.rest_thr;
            grp.t_pool = if thr > 0.0 { held / thr } else { grp.t_conn };
            let busy = if grp.pool_bypass {
                grp.threads.servers.min(held / self.dt_s)
            } else {
                grp.pool.servers.min(held / self.dt_s)
            };
            open += busy * grp.replicas;
            m.set_gauge(
                h.checkouts[g].queue_depth,
                grp.threads.backlog * grp.replicas,
            );
        }
        // connections stay open once opened, as in the exact pool
        self.db_connections = self.db_connections.max(open.min(self.max_connections));
        m.set_gauge(h.stores[self.store].db_connections, self.db_connections);
    }
}

impl Group {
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
        dt_s: f64,
        client: &mut Client,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let x = self.share / self.replicas;
        let e = s.early;
        let mut chunk = [0.0; N];
        for a in 0..MAX_TRIES {
            chunk[2 * a] = s.full[a] * x * (1.0 - e);
            chunk[2 * a + 1] = s.full[a] * x * e;
        }
        if !self.idempotency {
            chunk[2 * DC] = s.double_click * x * (1.0 - e);
            chunk[2 * DC + 1] = s.double_click * x * e;
        }
        let inflow: f64 = chunk.iter().sum();
        self.arrived += inflow;
        if inflow > 0.0 {
            self.queue.push(((k / quantum) * quantum) as u32, chunk);
        }
        if k >= timeout_ticks {
            let (reps, replay) = (self.replicas, self.idempotency);
            self.queue.age_out((k - timeout_ticks) as u32, |c| {
                for class in 0..ORPHAN {
                    let (l, e) = (c.mass[2 * class], c.mass[2 * class + 1]);
                    let mass = l + e;
                    if mass > 0.0 {
                        let try_ix = if class == DC { MAX_TRIES } else { class };
                        client.timeout(k, try_ix, mass * reps, e / mass, replay, m, h);
                        c.mass[2 * ORPHAN] += mass;
                        c.mass[2 * class] = 0.0;
                        c.mass[2 * class + 1] = 0.0;
                    }
                }
            });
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
        let (mut mass, mut waited) = (0.0, 0.0);
        // a chunk's sends spread over its quantum: take the middle
        let centre = (quantum - 1) as f64 / 2.0;
        for c in &self.scratch {
            let cm: f64 = c.mass.iter().sum();
            mass += cm;
            waited += cm * (k as f64 - f64::from(c.tick) - centre).max(0.0) * dt_s;
            for (s, x) in self.started.iter_mut().zip(c.mass) {
                *s += x;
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
        // ponytail: a re-run counts as DB try 0 when DB errors split over the tries; track
        // (re-run, DB try) pairs if re-runs that also hit DB errors matter
        self.comp[0] += self.runs[1..].iter().sum::<f64>();
        let ins = [
            self.comp.iter().sum::<f64>(),
            self.comp_in[0],
            self.comp_in[1],
        ];
        let inflow: f64 = ins.iter().sum();
        let before = self.pool.backlog + inflow;
        let svc = Service {
            mean_s: self.t_pool,
            scv: 1.0,
        };
        let (through, timeout, refused, wait) = if self.pool_bypass {
            (inflow, 0.0, 0.0, Wait::default())
        } else if self.gated {
            let r = self.pool.step(inflow, svc, dt_s, None);
            let refused = self.pool.backlog + r.served * r.wait.p_wait;
            self.pool.backlog = 0.0;
            (
                r.served * (1.0 - r.wait.p_wait),
                0.0,
                refused,
                Wait::default(),
            )
        } else {
            let r = self.pool.step(inflow, svc, dt_s, Some(self.db_timeout_s));
            (r.served, r.reneged, 0.0, r.wait)
        };
        self.w_pool = wait;
        let frac = |x: f64| if before > 0.0 { x / before } else { 0.0 };
        let (ft, fo, fr) = (frac(through), frac(timeout), frac(refused));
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

    /// Counts this tick's DB errors and re-runs each failed DB try after the checkout backoff,
    /// split over the tries in proportion to the pool inflow (F7); re-runs optimistic conflicts
    /// the same way over the runs (F8). Compensations re-run next tick (ponytail: without the
    /// backoff).
    fn errors_and_retries(
        &mut self,
        k: usize,
        horizon: usize,
        m: &mut Metrics,
        hc: &CheckoutHandles,
    ) {
        let reps = self.replicas;
        let lock_err = self.lock_reneged / reps;
        let aborted = self.aborted();
        let timeouts = (self.pool_timeout + lock_err) * reps + self.comp_timeout;
        for (code, mass) in [
            (DB_TIMEOUT, timeouts),
            (TOO_MANY_CLIENTS, self.refused * reps + self.comp_refused),
            (SERIALIZATION, aborted * reps + self.comp_abort),
        ] {
            add_counter(m, hc.errors[code], &mut self.errors[code], mass);
        }
        add_counter(
            m,
            hc.errors[DEADLOCK],
            &mut self.deadlocks,
            self.lock_deadlock + self.comp_deadlock,
        );
        let errs = self.pool_timeout
            + self.refused
            + lock_err
            + aborted
            + self.lock_deadlock / self.replicas;
        let inflow: f64 = self.comp.iter().sum();
        let retried = schedule(
            errs,
            &self.comp[..self.tries - 1],
            inflow,
            &self.retry_delays,
            &mut self.retry,
            k,
            horizon,
        );
        let conflicts = match self.race {
            Race::Rerun => self.stale / reps,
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
    }

    /// 40001 aborts this tick, per replica.
    fn aborted(&self) -> f64 {
        match self.race {
            Race::Abort => self.stale / self.replicas,
            Race::None | Race::LostUpdate | Race::Rerun => 0.0,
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

    /// `(tf, extra, all_fail)`: the mean time of a failed DB try (a pool or lock timeout waits
    /// out `db_timeout_ms`, a refusal is immediate), the expected time failed tries and their
    /// backoffs add before the last try, and the time when every try fails.
    fn retry_times(&self, e: f64) -> (f64, f64, f64) {
        let lock_err = self.lock_reneged / self.replicas;
        let aborted = self.aborted();
        let errs = self.pool_timeout
            + self.refused
            + lock_err
            + aborted
            + self.lock_deadlock / self.replicas;
        let tf = if errs > 0.0 {
            let lock_s = self.db_timeout_s.max(self.w_pool.mean_s());
            // a 40001 abort comes at the lock grant: about one connection hold in
            (self.pool_timeout * self.db_timeout_s
                + lock_err * lock_s
                + (aborted + self.lock_deadlock / self.replicas) * self.t_conn)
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
        hold(program(&s, TxnKind::Purchase), &cost()).0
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
                program(&StockStrategy::SelectForUpdate {}, TxnKind::Purchase),
                &cost()
            )
            .1,
            0.0
        );
    }

    #[test]
    fn sold_out_walks_follow_the_exact_programs() {
        let c = cost();
        let so = |s: StockStrategy| walk(program(&s, TxnKind::Purchase), &c, false, true);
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
            program(&StockStrategy::ConditionalUpdate {}, TxnKind::Purchase),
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
            walk(program(&s, TxnKind::Purchase), &c, count_orders, false).snap_to_lock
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
        let naive = program(&StockStrategy::NaiveRmw {}, TxnKind::Purchase);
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
