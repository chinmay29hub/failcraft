//! Cache-KV and Redis-lock flow models (P5 T8b):
//! - `KvStock`: single-threaded KV stock store (`LuaReservation`, `KvDecr` with Memcached clamp vs
//!   Valkey/Redis negative values + compensating `INCR`, async replication + `Failover` lost writes).
//! - `KvLock`: `RedisLock` distributed lock backend (`SetNx` + `CompareDel`, TTL expiry under
//!   `GcPause`, lost-update overlap vs `fencing` aborts).

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::{PROBES, cdf_s, probe_u, quantile_s};
use failcraft_engine_flow::series::{Carry, DelayLine};
use failcraft_engine_flow::station::{Service, Station, Wait};
use failcraft_schema::{Dist, FaultKind, GcPause, KvFlavor, OnZero, Replication, StockStrategy};

use super::payment::PAY;
use super::server::{add_counter, service, var};
use crate::metrics::Handles;
use crate::validate::{StoreCfg, Topology};

/// Number of thread classes per checkout (`N` in `server.rs`).
pub(crate) const KV_CLASSES: usize = super::server::N;

/// Single-core `cache_kv` server acting as `topo.stock_store` (`LuaReservation` / `KvDecr`).
pub(crate) struct KvStock {
    pub(crate) kv: usize,
    pub(crate) decr: bool,
    pub(crate) memcached: bool,
    /// Memcached `on_zero: sold_out`: the buyer of the last unit is refused, once.
    sold_out_on_zero: bool,
    last_unit_lost: bool,
    pub(crate) cmd: Service,
    pub(crate) script: Service,
    pub(crate) station: Station,
    pub(crate) stock: f64,
    /// Per-checkout queued reservation mass by thread class (total across replicas).
    res_q: Vec<[f64; KV_CLASSES]>,
    incr_q: f64,
    /// Stock delta + write count delayed to replica 0.
    rep_line: Option<DelayLine<2>>,
    rep_q: [f64; PROBES],
    rep_horizon: usize,
    dt_s: f64,
    pub(crate) lag_ns: f64,
    rep_stock: f64,
    writes_total: f64,
    rep_writes: f64,
    failover_ticks: Vec<(usize, bool)>,
    reserved: Carry,
    sold_out: Carry,
    lost_writes: Carry,
    /// `kv_ops_total` carries: reserved, sold_out, incr, set_stock.
    ops: [Carry; 4],
    /// `SET stock` commands (reconciler) since the last tick.
    set_stocks: f64,
}

/// Output of one tick of `KvStock`: completed reservations per checkout (split into `won` and
/// `sold_out` per thread class), plus queueing wait in KV.
pub(crate) struct KvTickOut {
    pub(crate) won: Vec<[f64; KV_CLASSES]>,
    pub(crate) sold_out: Vec<[f64; KV_CLASSES]>,
    pub(crate) wait: Wait,
}

impl KvStock {
    pub(crate) fn new(
        topo: &Topology,
        initial_stock: u64,
        dt_s: f64,
        groups: usize,
    ) -> Option<KvStock> {
        let kv = topo.stock_store;
        let StoreCfg::CacheKv(cfg) = &topo.stores[kv].cfg else {
            return None;
        };
        let decr = matches!(cfg.strategy, StockStrategy::KvDecr { .. });
        let sold_out_on_zero = matches!(
            cfg.strategy,
            StockStrategy::KvDecr {
                on_zero: OnZero::SoldOut
            }
        );
        let memcached = cfg.flavor == KvFlavor::Memcached;
        let (rep_line, rep_q, rep_horizon, lag_ns) = match &cfg.replication {
            Replication::Async { lag, .. } => {
                let svc = service(lag);
                let q = std::array::from_fn(|j| quantile_s(lag, probe_u(PAY, j)));
                let max_s = q.iter().copied().fold(0.0_f64, f64::max);
                let h_t = ((max_s / dt_s).ceil() as usize).max(1);
                (Some(DelayLine::new(h_t)), q, h_t, svc.mean_s * 1e9)
            }
            // sync: replicas hold every acked write, so nothing lags and a failover loses none
            Replication::None {} | Replication::Sync { .. } => (None, [0.0; PROBES], 1, 0.0),
        };
        let mut failover_ticks = Vec::new();
        for f in &topo.faults {
            if matches!(f.kind, FaultKind::Failover {}) && f.stores.contains(&kv) {
                let tick = ((f.at_ns as f64 / 1e9) / dt_s).floor() as usize;
                failover_ticks.push((tick, false));
            }
        }
        let s0 = initial_stock as f64;
        Some(KvStock {
            kv,
            decr,
            memcached,
            sold_out_on_zero,
            last_unit_lost: false,
            cmd: service(&cfg.cmd_time),
            script: service(&cfg.script_time),
            station: Station::new(1.0),
            stock: s0,
            res_q: vec![[0.0; KV_CLASSES]; groups],
            incr_q: 0.0,
            rep_line,
            rep_q,
            rep_horizon,
            dt_s,
            lag_ns,
            rep_stock: s0,
            writes_total: 0.0,
            rep_writes: 0.0,
            failover_ticks,
            reserved: Carry::default(),
            sold_out: Carry::default(),
            lost_writes: Carry::default(),
            ops: Default::default(),
            set_stocks: 0.0,
        })
    }

    pub(crate) fn apply_failover_and_lag(&mut self, k: usize, m: &mut Metrics, h: &Handles) {
        if let Some(line) = &mut self.rep_line {
            let [d, w] = line.take(k);
            self.rep_stock += d;
            self.rep_writes += w;
        }
        let sh = &h.stores[self.kv];
        if let Some(lag_g) = sh.replica_lag {
            m.set_gauge(lag_g, self.lag_ns);
        }
        for (tick, fired) in &mut self.failover_ticks {
            if !*fired && k >= *tick {
                *fired = true;
                let lost = (self.writes_total - self.rep_writes).max(0.0);
                self.stock = self.rep_stock;
                self.writes_total = self.rep_writes;
                if let Some(line) = &mut self.rep_line {
                    *line = DelayLine::new(self.rep_horizon);
                }
                if let Some(kh) = &sh.kv {
                    add_counter(m, kh.lost_writes, &mut self.lost_writes, lost);
                }
            }
        }
    }

    /// Runs `Reserve`/`Decr` for `new_res` and queued compensating `INCR`s on the 1-core KV.
    pub(crate) fn step(
        &mut self,
        k: usize,
        new_res: &[[f64; KV_CLASSES]],
        new_incr: f64,
        dt_s: f64,
        m: &mut Metrics,
        h: &Handles,
    ) -> KvTickOut {
        let mut res_in = 0.0;
        for (dst, src) in self.res_q.iter_mut().zip(new_res) {
            for (d, &s) in dst.iter_mut().zip(src) {
                *d += s;
                res_in += s;
            }
        }
        self.incr_q += new_incr;
        let q_res: f64 = self
            .res_q
            .iter()
            .flat_map(|c| c.iter())
            .copied()
            .sum::<f64>();
        let q_tot = q_res + self.incr_q;
        let res_frac = if q_tot > 0.0 { q_res / q_tot } else { 1.0 };
        let res_svc = if self.decr { self.cmd } else { self.script };
        let mean = res_frac * res_svc.mean_s + (1.0 - res_frac) * self.script.mean_s;
        let m2 = res_frac * (var(res_svc) + res_svc.mean_s * res_svc.mean_s)
            + (1.0 - res_frac) * (var(self.script) + self.script.mean_s * self.script.mean_s);
        let svc = Service {
            mean_s: mean,
            scv: if mean * mean > 0.0 {
                (m2 / (mean * mean) - 1.0).max(0.0)
            } else {
                0.0
            },
        };
        let inflow = res_in + new_incr;
        let r = self.station.step(inflow, svc, dt_s, None);
        let serve_frac = if q_tot > 0.0 {
            (r.served / q_tot).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let done_incr = self.incr_q * serve_frac;
        self.incr_q = (self.incr_q - done_incr).max(0.0);

        let before = self.stock;
        let mut done_res = 0.0;
        let mut out_raw = Vec::with_capacity(self.res_q.len());
        for q in &mut self.res_q {
            let mut row = [0.0; KV_CLASSES];
            for (dst, slot) in row.iter_mut().zip(q.iter_mut()) {
                let d = *slot * serve_frac;
                *slot = (*slot - d).max(0.0);
                *dst = d;
                done_res += d;
            }
            out_raw.push(row);
        }

        // First apply compensating INCR completions, then reservation decrements.
        let mut cur = self.stock + done_incr;
        let (won_total, so_total, extra_incr, delta, writes) = if self.decr && self.memcached {
            let new_val = (cur - done_res).max(0.0);
            let decr_writes = (cur - new_val).min(done_res).max(0.0);
            let took = cur - new_val;
            cur = new_val;
            // sold_out: the decr that returned 0 on the last unit is refused (it stays consumed)
            let lost = if self.sold_out_on_zero && !self.last_unit_lost && cur <= 0.0 && took > 0.0
            {
                self.last_unit_lost = true;
                1.0_f64.min(took)
            } else {
                0.0
            };
            let won = if self.sold_out_on_zero {
                took - lost
            } else {
                done_res
            };
            (
                won,
                done_res - won,
                0.0,
                cur - before,
                done_incr + decr_writes,
            )
        } else if self.decr {
            let won = done_res.min(cur.max(0.0));
            let so = done_res - won;
            cur -= done_res;
            // Valkey/Redis DECR <= 0 schedules a compensating script INCR back onto the KV core.
            (won, so, so, cur - before, done_incr + done_res)
        } else {
            let won = done_res.min(cur.max(0.0));
            let so = done_res - won;
            cur -= won;
            (won, so, 0.0, cur - before, done_incr + won)
        };
        self.stock = cur;
        self.incr_q += extra_incr;

        if let Some(line) = &mut self.rep_line
            && (delta.abs() > 1e-12 || writes > 0.0)
        {
            self.writes_total += writes;
            line.spread(k, [delta, writes], &self.rep_q, self.dt_s);
        }

        let won_frac = if done_res > 0.0 {
            (won_total / done_res).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let mut won_vecs = Vec::with_capacity(out_raw.len());
        let mut so_vecs = Vec::with_capacity(out_raw.len());
        for row in out_raw {
            let mut w = [0.0; KV_CLASSES];
            let mut s = [0.0; KV_CLASSES];
            for c in 0..KV_CLASSES {
                w[c] = row[c] * won_frac;
                s[c] = row[c] * (1.0 - won_frac);
            }
            won_vecs.push(w);
            so_vecs.push(s);
        }

        let sh = &h.stores[self.kv];
        m.set_gauge(sh.queue_depth, self.station.backlog);
        if let Some(kh) = &sh.kv {
            add_counter(m, kh.reserved, &mut self.reserved, won_total);
            add_counter(m, kh.sold_out, &mut self.sold_out, so_total);
            if let Some(ops) = &kh.ops {
                let set_stocks = std::mem::take(&mut self.set_stocks);
                for ((id, carry), n) in [ops.reserved, ops.sold_out, ops.incr, ops.set_stock]
                    .into_iter()
                    .zip(&mut self.ops)
                    .zip([won_total, so_total, done_incr, set_stocks])
                {
                    add_counter(m, id, carry, n);
                }
            }
        }

        KvTickOut {
            won: won_vecs,
            sold_out: so_vecs,
            wait: r.wait,
        }
    }

    pub(crate) fn set_stock(&mut self, k: usize, target: f64) {
        self.set_stocks += 1.0;
        let before = self.stock;
        self.stock = target;
        let delta = target - before;
        if let Some(line) = &mut self.rep_line
            && delta.abs() > 1e-12
        {
            self.writes_total += 1.0;
            line.spread(k, [delta, 1.0], &self.rep_q, self.dt_s);
        }
    }

    pub(crate) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        for v in [
            self.stock,
            self.station.backlog,
            self.incr_q,
            self.rep_stock,
        ] {
            push(v);
        }
    }
}

/// Distributed Redis/Valkey lock (`StockStrategy::RedisLock`) guarding a SQL store.
pub(crate) struct KvLock {
    pub(crate) kv: usize,
    pub(crate) ttl_s: f64,
    pub(crate) fencing: bool,
    pub(crate) cmd: Service,
    pub(crate) script: Service,
    /// Single-core KV command server serving `SET NX` + `CompareDel`.
    pub(crate) cmd_station: Station,
    /// Virtual single-server lock representing mutual exclusion on SKU 0 up to `ttl_s`.
    pub(crate) lock_station: Station,
    pub(crate) lock_wait: Wait,
}

impl KvLock {
    pub(crate) fn new(topo: &Topology, kv: usize, ttl_ms: u32, fencing: bool) -> Option<KvLock> {
        let StoreCfg::CacheKv(cfg) = &topo.stores[kv].cfg else {
            return None;
        };
        Some(KvLock {
            kv,
            ttl_s: f64::from(ttl_ms) / 1e3,
            fencing,
            cmd: service(&cfg.cmd_time),
            script: service(&cfg.script_time),
            cmd_station: Station::new(1.0),
            lock_station: Station::new(1.0),
            lock_wait: Wait::default(),
        })
    }

    /// `(mean_s, var_s)` of one checkout `App` step including `GcPause`.
    pub(crate) fn app_moments(base: &Dist, pause: &GcPause) -> (Service, [f64; 2]) {
        let b = service(base);
        match pause {
            GcPause::None {} => (b, [b.mean_s, var(b)]),
            GcPause::Pauses { prob, duration } => {
                let d = service(duration);
                let mean = b.mean_s + prob * d.mean_s;
                let tot_var = var(b) + prob * var(d) + prob * (1.0 - prob) * d.mean_s * d.mean_s;
                let scv = if mean * mean > 0.0 {
                    tot_var / (mean * mean)
                } else {
                    0.0
                };
                (Service { mean_s: mean, scv }, [mean, tot_var])
            }
        }
    }

    /// `(p_expire, eff_hold_s, excess_s)` for one lock holder with base SQL/app duration `base_cs`.
    pub(crate) fn expiry_profile(&self, base_cs: f64, pause: &GcPause) -> (f64, f64, f64) {
        let ttl = self.ttl_s;
        let base_exp = if base_cs > ttl { 1.0 } else { 0.0 };
        match pause {
            GcPause::None {} => {
                let eff = base_cs.min(ttl);
                let exc = (base_cs - ttl).max(0.0);
                (base_exp, eff, exc)
            }
            GcPause::Pauses { prob, duration } => {
                let p_pause = 1.0 - cdf_s(duration, (ttl - base_cs).max(0.0));
                let p_exp = (1.0 - prob) * base_exp + prob * p_pause;
                let d = service(duration);
                let paused_hold = base_cs + d.mean_s;
                let eff = (1.0 - p_exp) * base_cs.min(ttl) + p_exp * ttl;
                let exc = if p_exp > 0.0 {
                    (prob * p_pause * (paused_hold - ttl).max(0.0)
                        + (1.0 - prob) * base_exp * (base_cs - ttl).max(0.0))
                        / p_exp
                } else {
                    0.0
                };
                (p_exp, eff, exc)
            }
        }
    }

    pub(crate) fn step_cmds(
        &mut self,
        acquires: f64,
        releases: f64,
        dt_s: f64,
        m: &mut Metrics,
        h: &Handles,
    ) -> Wait {
        let tot = acquires + releases;
        let (mean, m2) = if tot > 0.0 {
            let wa = acquires / tot;
            let wr = releases / tot;
            (
                wa * self.cmd.mean_s + wr * self.script.mean_s,
                wa * (var(self.cmd) + self.cmd.mean_s * self.cmd.mean_s)
                    + wr * (var(self.script) + self.script.mean_s * self.script.mean_s),
            )
        } else {
            (
                self.cmd.mean_s,
                var(self.cmd) + self.cmd.mean_s * self.cmd.mean_s,
            )
        };
        let svc = Service {
            mean_s: mean,
            scv: if mean * mean > 0.0 {
                (m2 / (mean * mean) - 1.0).max(0.0)
            } else {
                0.0
            },
        };
        let r = self.cmd_station.step(tot, svc, dt_s, None);
        m.set_gauge(h.stores[self.kv].queue_depth, self.cmd_station.backlog);
        r.wait
    }
}
