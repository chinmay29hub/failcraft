//! Store-specific rules and P2b helpers for Flow SQL/NoSQL/pooler/replica stations.

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::{PROBES, probe_u, quantile_s};
use failcraft_engine_flow::series::{Carry, DelayLine};
use failcraft_engine_flow::station::{Service, Station, Wait};
use failcraft_schema::{Isolation, PoolMode, StockStrategy};

use super::client;
use super::race::{self, Race};
use crate::metrics::PoolerHandles;
use crate::sql::{LOCK_MAX_DEPTH, rules};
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
    } else if rules.rr_conflict_aborts {
        race::race(cfg.strategy(), cfg.isolation())
    } else {
        // InnoDB locking statements and NoSQL read the latest row cleanly.
        race::race(cfg.strategy(), Isolation::ReadCommitted)
    }
}

/// F15 removes the share above InnoDB's search depth after service and timeout.
pub(super) fn trim_deadlocks(lock: &mut Station, wait: &mut Wait) -> f64 {
    let limit = LOCK_MAX_DEPTH as f64;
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
    /// Probability all `probes` drawn buckets appear empty while `truth > 0` remains elsewhere.
    pub(super) fn miss_prob(self, initial: f64, truth: f64) -> f64 {
        if self.probes >= self.buckets || truth <= 0.5 {
            return 0.0;
        }
        let b = f64::from(self.buckets);
        let mean = truth / b;
        let sold = (initial - truth).max(0.0);
        let var = sold * (b - 1.0) / (b * b);
        let empty = if var > 0.5 {
            failcraft_engine_flow::dist::norm_cdf(-mean / var.sqrt())
        } else {
            libm::exp(-mean)
        }
        .clamp(0.0, 1.0);
        libm::pow(empty, f64::from(self.probes))
    }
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
}

impl Replica {
    pub(super) fn new(
        lag: &failcraft_schema::Dist,
        initial: u64,
        dt_s: f64,
        horizon_ticks: usize,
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
