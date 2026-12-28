//! Store-specific rules and P2b helpers for Flow SQL/NoSQL/pooler/replica stations.

use failcraft_engine_core::{CounterId, Metrics};
use failcraft_engine_flow::dist::{PROBES, probe_u, quantile_s};
use failcraft_engine_flow::series::{Carry, DelayLine};
use failcraft_engine_flow::station::{Service, Station, Wait};
use failcraft_schema::{Isolation, PoolMode, StockStrategy};

use super::client;
use super::race::{self, Race};
use crate::metrics::PoolerHandles;
use crate::sql::{LOCK_MAX_DEPTH, VITESS_HOT_ROW_LIMIT, rules};
use crate::validate::{PoolerTopo, StoreCfg};

pub(super) fn race_for(cfg: &StoreCfg) -> Race {
    let rules = rules(cfg);
    if matches!(
        cfg.strategy(),
        StockStrategy::GroupCommit { .. } | StockStrategy::AdvisoryLock { .. }
    ) {
        // GroupCommit writer and SKU advisory locks serialize accesses around the row read.
        Race::None
    } else if rules.shared_plain_reads {
        // The single row station holds serializable MySQL reads through commit.
        Race::None
    } else if rules.rr_conflict_aborts || rules.occ {
        // Aurora DSQL's commit-time conflicts abort with 40001 like an RR lock grant on a changed row
        race::race(cfg.strategy(), cfg.isolation())
    } else {
        // InnoDB locking statements and NoSQL read the latest row cleanly.
        race::race(cfg.strategy(), Isolation::ReadCommitted)
    }
}

/// F15 removes the share above InnoDB's search depth after service and timeout.
pub(super) fn trim_deadlocks(lock: &mut Station, wait: &mut Wait) -> f64 {
    trim_over(lock, wait, LOCK_MAX_DEPTH as f64)
}

/// Vitess hot-row protection: a row holds at most 25 transactions (5 running + 20 queued); the
/// share above that is refused at once with `hot_row_protection`. Truncating the single row
/// station at K = 25 stands for the M/M/5/25 blocking of the exact model.
pub(super) fn trim_hot_row(lock: &mut Station, wait: &mut Wait) -> f64 {
    trim_over(lock, wait, VITESS_HOT_ROW_LIMIT as f64)
}

fn trim_over(lock: &mut Station, wait: &mut Wait, limit: f64) -> f64 {
    let deadlocks = (lock.backlog - limit).max(0.0);
    if deadlocks > 0.0 {
        wait.fluid_s *= limit / lock.backlog;
        lock.backlog = limit;
    }
    deadlocks
}

pub(super) struct GroupCommit {
    pub max_batch: f64,
    pub max_wait_s: f64,
}

impl GroupCommit {
    /// Approximate the next batch from waiting members plus arrivals during the
    /// collection window. While underloaded, only the open window gathers
    /// concurrent arrivals; once saturated, waiting queue members fill the batch.
    pub(super) fn batch(&self, queued: f64, rate: f64, writer_s: f64) -> (f64, f64) {
        let overload = (rate * writer_s - 1.0).max(0.0);
        let ready = (1.0 + queued + overload).min(self.max_batch);
        let window_s = if ready >= self.max_batch {
            0.0
        } else if rate > 0.0 {
            self.max_wait_s.min((self.max_batch - ready) / rate)
        } else {
            self.max_wait_s
        };
        ((ready + rate * window_s).min(self.max_batch), window_s)
    }
}

/// D6: bucketed stock (`buckets` rows, up to `probes` probes).
#[derive(Clone, Copy)]
pub(super) struct Bucketed {
    pub buckets: u32,
    pub probes: u32,
}

impl Bucketed {
    /// Probability a purchase attempt finds its `probes` start buckets empty while stock remains
    /// elsewhere (a false sold-out). Each attempt picks a uniform start bucket, so after `n`
    /// attempts a bucket has seen Binomial(n, 1/b) of them and is empty once that reaches its
    /// share of the stock; an empty bucket stays empty. `n` is the one for which the buckets hold
    /// `truth` units in all, so restores and refused attempts need no bookkeeping of their own.
    /// With `e` the empty share, an attempt is refused with `e^probes`, falsely unless every
    /// bucket is empty (`e^b`: the stock is gone). Returns `(refused, false)` shares.
    pub(super) fn refusal(self, initial: f64, truth: f64) -> (f64, f64) {
        if self.probes >= self.buckets || truth <= 0.01 || truth >= initial {
            return (0.0, 0.0);
        }
        let b = f64::from(self.buckets);
        let share = initial / b;
        // units left over all buckets after `n` attempts and the empty share
        let state = |n: f64| {
            let sd = (n * (b - 1.0)).sqrt() / b;
            let z = (share - n / b) / sd;
            (b * sd * (norm_pdf(z) + z * norm_cdf(z)), norm_cdf(-z))
        };
        let (mut lo, mut hi) = (1.0, 64.0 * initial);
        for _ in 0..48 {
            let mid = 0.5 * (lo + hi);
            if state(mid).0 > truth {
                lo = mid;
            } else {
                hi = mid;
            }
        }
        let empty = state(0.5 * (lo + hi)).1.clamp(0.0, 1.0);
        let refused = libm::pow(empty, f64::from(self.probes));
        (refused, (refused - libm::pow(empty, b)).max(0.0))
    }
}

fn norm_cdf(x: f64) -> f64 {
    failcraft_engine_flow::dist::norm_cdf(x)
}

fn norm_pdf(x: f64) -> f64 {
    libm::exp(-0.5 * x * x) / (2.0 * std::f64::consts::PI).sqrt()
}

/// D8: TiDB single-threaded PD timestamp oracle before each transaction's first statement.
pub(super) struct Tso {
    pub station: Station,
    pub svc: Service,
    pub wait_s: f64,
}

impl Tso {
    pub(super) fn new(svc: Service) -> Self {
        Self {
            station: Station::new(1.0),
            svc,
            wait_s: 0.0,
        }
    }

    pub(super) fn step(&mut self, arrivals: f64, dt_s: f64) {
        let r = self.station.step(arrivals, self.svc, dt_s, None);
        self.wait_s = r.wait.mean_s();
    }

    pub(super) fn total_s(&self) -> f64 {
        self.svc.mean_s + self.wait_s
    }
}

/// D9: NoSQL item write rate limiter (DynamoDB WCU) or CAS contention/orphans (Cassandra LWT).
pub(super) enum NoSql {
    Dynamodb {
        item_wcu: f64,
    },
    CassandraLwt {
        rounds: f64,
        rtt: Service,
        cas_timeout_s: f64,
    },
}

impl NoSql {
    /// Excess DynamoDB writes beyond `item_wcu * buckets * dt_s` fail immediately (`Throttled`).
    pub(super) fn throttle(&self, arrivals: f64, items: u32, dt_s: f64) -> f64 {
        match *self {
            NoSql::Dynamodb { item_wcu } => {
                let cap = item_wcu * f64::from(items) * dt_s;
                (arrivals - cap).max(0.0)
            }
            NoSql::CassandraLwt { .. } => 0.0,
        }
    }

    /// Cassandra LWT service time grows linearly with concurrent row contenders (`rounds + backlog`).
    pub(super) fn service(&self, backlog: f64, default_svc: Service) -> Service {
        match *self {
            NoSql::Dynamodb { .. } => default_svc,
            NoSql::CassandraLwt { rounds, rtt, .. } => {
                let mult = (rounds + backlog).max(1.0);
                Service {
                    mean_s: rtt.mean_s * mult,
                    scv: rtt.scv,
                }
            }
        }
    }
}

/// D11: async replica lag line preserving committed stock drops and payment restores in order.
pub(super) struct Replica {
    pub lag_ns: f64,
    pub stock: f64,
    last_row: f64,
    line: DelayLine<1>,
    delays: Vec<(usize, f64)>,
    /// Ticks of the store's `failover` faults, `true` once fired.
    failovers: Vec<(usize, bool)>,
    lost: Carry,
}

impl Replica {
    pub(super) fn new(
        lag: &failcraft_schema::Dist,
        initial: u64,
        dt_s: f64,
        horizon_ticks: usize,
        failover_ticks: Vec<usize>,
    ) -> Self {
        let qs: [f64; PROBES] = std::array::from_fn(|j| quantile_s(lag, probe_u(0, j)));
        let delays = client::delays(qs, dt_s);
        let reach = delays.last().map_or(1, |d| d.0);
        Self {
            lag_ns: failcraft_engine_flow::dist::mean_s(lag) * 1e9,
            stock: initial as f64,
            last_row: initial as f64,
            line: DelayLine::new(reach.min(horizon_ticks)),
            delays,
            failovers: failover_ticks.into_iter().map(|t| (t, false)).collect(),
            lost: Carry::default(),
        }
    }

    /// A Postgres failover promotes this replica: the stock change it had not applied (`row`
    /// against its copy, net of restores) is lost, counted in `failover_lost_writes_total`.
    /// shortcut: the flow row keeps its value (the failover is an outage here) and the checks
    /// do not see the lost updates; the exact engine reverts the row.
    pub(super) fn failover(&mut self, k: usize, row: f64, m: &mut Metrics, id: Option<CounterId>) {
        for (tick, fired) in &mut self.failovers {
            if !*fired && k >= *tick {
                *fired = true;
                if let Some(id) = id {
                    super::server::add_counter(m, id, &mut self.lost, (self.stock - row).abs());
                }
            }
        }
    }

    pub(super) fn step(&mut self, k: usize, horizon: usize, row: f64) -> f64 {
        let delta = row - self.last_row;
        self.last_row = row;
        if delta != 0.0 {
            for &(d, w) in &self.delays {
                let at = k.saturating_add(d);
                if at < horizon {
                    self.line.add(k, at, [delta * w]);
                }
            }
        }
        self.stock += self.line.take(k)[0];
        self.stock
    }

    pub(super) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(self.stock);
        push(self.last_row);
    }
}

/// Aerospike AP `partition` fault: two sides take a fair half of the demand each against their
/// own copy of the stock row; on heal the side with more writes wins and the other side's writes
/// are lost updates (as `ApCopies` in the exact engine).
pub(super) struct Split {
    pub fault: usize,
    from: usize,
    to: usize,
    /// Side 1's copy of the row while split.
    shadow: Option<f64>,
    real_writes: f64,
    shadow_writes: f64,
    /// Lost updates of every heal so far.
    pub lost: f64,
}

impl Split {
    pub(super) fn new(fault: usize, at_ns: u64, duration_ms: u32, dt_s: f64) -> Self {
        let tick = |s: f64| (s / dt_s).floor() as usize;
        let from = tick(at_ns as f64 / 1e9);
        Self {
            fault,
            from,
            to: tick(at_ns as f64 / 1e9 + f64::from(duration_ms) / 1e3).max(from + 1),
            shadow: None,
            real_writes: 0.0,
            shadow_writes: 0.0,
            lost: 0.0,
        }
    }

    pub(super) fn active(&self) -> bool {
        self.shadow.is_some()
    }

    /// Opens or heals the split at tick `k`; `Some(started)` when its state changed.
    pub(super) fn step(&mut self, k: usize, row: &mut f64) -> Option<bool> {
        match self.shadow {
            None if k >= self.from && k < self.to => {
                self.shadow = Some(*row);
                (self.real_writes, self.shadow_writes) = (0.0, 0.0);
                Some(true)
            }
            Some(shadow) if k >= self.to => {
                self.lost += self.real_writes.min(self.shadow_writes);
                if self.shadow_writes > self.real_writes {
                    *row = shadow;
                }
                self.shadow = None;
                Some(false)
            }
            _ => None,
        }
    }

    /// `decided` decrements split over the two copies, each selling while its copy has stock;
    /// `restored` splits too. Returns the decrements that succeed.
    pub(super) fn sell(&mut self, decided: f64, row: &mut f64, restored: f64, kept: f64) -> f64 {
        let shadow = self.shadow.as_mut().expect("sell while split");
        let (a, b) = (
            (decided / 2.0).min(row.max(0.0)),
            (decided / 2.0).min(shadow.max(0.0)),
        );
        *row += restored / 2.0 - a * kept;
        *shadow += restored / 2.0 - b * kept;
        self.real_writes += a;
        self.shadow_writes += b;
        a + b
    }

    pub(super) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(self.shadow.unwrap_or(f64::NAN));
        push(self.real_writes);
        push(self.shadow_writes);
        push(self.lost);
    }
}

/// D10: connection pooler between checkouts and upstream store `max_connections`.
pub(super) struct Pooler {
    pub box_ix: usize,
    pub servers: Station,
    pub pool_size: f64,
    pub max_client_conn: f64,
    pub max_connections: f64,
    pub total_clients: f64,
    pub pin_eff: f64,
    pub pinned: f64,
    pub busy: f64,
    pub opened_clients: f64,
    pub wait: Wait,
    pub carry: Carry,
}

pub(super) struct PoolerStep {
    pub through_frac: f64,
    pub timeout_frac: f64,
    pub refused_frac: f64,
    pub waiting_frac: f64,
    pub wait: Wait,
}

impl Pooler {
    pub(super) fn new(topo: &PoolerTopo, max_connections: f64, total_clients: f64) -> Self {
        let pool_size = f64::from(topo.cfg.pool_size);
        let pin_eff = match topo.cfg.mode {
            PoolMode::Session => 1.0,
            PoolMode::Transaction => topo.cfg.pin_prob,
        };
        Self {
            box_ix: topo.box_ix,
            servers: Station::new(pool_size.min(max_connections)),
            pool_size,
            max_client_conn: f64::from(topo.cfg.max_client_conn),
            max_connections,
            total_clients,
            pin_eff,
            pinned: 0.0,
            busy: 0.0,
            opened_clients: 0.0,
            wait: Wait::default(),
            carry: Carry::default(),
        }
    }

    pub(super) fn step(
        &mut self,
        inflow: f64,
        svc: Service,
        dt_s: f64,
        patience_s: f64,
        m: &mut Metrics,
        ph: &PoolerHandles,
    ) -> PoolerStep {
        let active_clients = self.total_clients.min(self.max_client_conn);
        if inflow > 0.0 {
            self.opened_clients = active_clients;
        }
        let cap = self.pool_size.min(self.max_connections);
        let pin_frac = if active_clients > 0.0 {
            (self.pinned / active_clients).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let pinned_in = inflow * pin_frac;
        let unpinned_in = inflow - pinned_in;
        let gated = self.pool_size > self.max_connections;
        let unpinned_servers = (cap - self.pinned).max(0.0);
        self.servers.servers = unpinned_servers;

        let before = self.servers.backlog + unpinned_in;
        let (u_served, u_timeout, u_refused, wait, u_busy) = if gated {
            let r = self.servers.step(unpinned_in, svc, dt_s, None);
            let refused = self.servers.backlog + r.served * r.wait.p_wait;
            self.servers.backlog = 0.0;
            (
                r.served * (1.0 - r.wait.p_wait),
                0.0,
                refused,
                Wait::default(),
                r.busy,
            )
        } else {
            let r = self.servers.step(unpinned_in, svc, dt_s, Some(patience_s));
            (r.served, r.reneged, 0.0, r.wait, r.busy)
        };

        if self.pin_eff > 0.0 && u_served > 0.0 {
            let target = active_clients.min(cap) * self.pin_eff;
            self.pinned = (self.pinned + u_served * self.pin_eff).min(target);
        }

        let total_before = before + pinned_in;
        let frac = |x: f64| {
            if total_before > 0.0 {
                x / total_before
            } else {
                0.0
            }
        };
        self.wait = wait;
        self.busy = (self.pinned + u_busy).min(cap);

        let served = pinned_in + u_served;
        let samples = self.carry.add(served);
        if samples > 0 {
            for (u, weight) in [(0.1, 0.2), (0.3, 0.2), (0.5, 0.2), (0.7, 0.2), (0.9, 0.2)] {
                let w_s = self.wait.quantile_s(u);
                let n = ((samples as f64) * weight).round() as u64;
                if n > 0 {
                    m.observe_ns_n(ph.pool_wait, (w_s * 1e9).round() as u64, n);
                }
            }
        }
        m.set_gauge(ph.server_connections, self.busy);
        m.set_gauge(ph.client_connections, self.opened_clients);

        PoolerStep {
            through_frac: frac(served),
            timeout_frac: frac(u_timeout),
            refused_frac: frac(u_refused),
            waiting_frac: frac(self.servers.backlog),
            wait,
        }
    }

    pub(super) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(self.servers.backlog);
        push(self.pinned);
        push(self.busy);
        push(self.opened_clients);
        push(self.carry.total());
    }
}
