//! Fluid FIFO station with a stationary (Sakasegawa) wait correction (F4).

/// Utilisation cap for the stationary term.
pub const RHO_MAX: f64 = 0.995;

/// Backlog below which the stationary term applies.
const EMPTY: f64 = 1e-9;

/// Service time: mean (s) and squared coefficient of variation.
#[derive(Clone, Copy, Debug)]
pub struct Service {
    pub mean_s: f64,
    pub scv: f64,
}

/// Wait distribution: a deterministic fluid delay, then with probability
/// `p_wait` an exponential wait of mean `cond_mean_s`.
#[derive(Clone, Copy, Debug, Default)]
pub struct Wait {
    pub fluid_s: f64,
    pub p_wait: f64,
    pub cond_mean_s: f64,
}

impl Wait {
    pub fn mean_s(&self) -> f64 {
        self.fluid_s + self.p_wait * self.cond_mean_s
    }

    /// `P(wait > t_s)`.
    pub fn survival(&self, t_s: f64) -> f64 {
        if t_s < self.fluid_s {
            1.0
        } else if self.cond_mean_s > 0.0 {
            self.p_wait * libm::exp(-(t_s - self.fluid_s) / self.cond_mean_s)
        } else {
            0.0
        }
    }

    pub fn quantile_s(&self, u: f64) -> f64 {
        if u > 1.0 - self.p_wait && self.cond_mean_s > 0.0 {
            self.fluid_s + self.cond_mean_s * libm::log(self.p_wait / (1.0 - u))
        } else {
            self.fluid_s
        }
    }
}

/// One tick's result. Masses are per tick; `busy` is servers in use.
#[derive(Clone, Copy, Debug)]
pub struct StationStep {
    pub served: f64,
    pub reneged: f64,
    pub rho: f64,
    pub busy: f64,
    pub wait: Wait,
}

/// `servers` parallel servers (may be fractional) with a FIFO fluid backlog.
#[derive(Clone, Debug)]
pub struct Station {
    pub servers: f64,
    pub backlog: f64,
}

impl Station {
    pub fn new(servers: f64) -> Station {
        Station {
            servers,
            backlog: 0.0,
        }
    }

    /// Integrates one tick of `dt_s` with `inflow` mass arriving (Poisson).
    /// With a patience, mass that would wait longer than it leaves (`reneged`).
    pub fn step(
        &mut self,
        inflow: f64,
        svc: Service,
        dt_s: f64,
        patience_s: Option<f64>,
    ) -> StationStep {
        let total = self.backlog + inflow;
        if svc.mean_s <= 0.0 {
            // Zero service time: everything passes through at once.
            self.backlog = 0.0;
            return StationStep {
                served: total,
                reneged: 0.0,
                rho: 0.0,
                busy: 0.0,
                wait: Wait::default(),
            };
        }
        let c = self.servers;
        let mu = c / svc.mean_s;
        let cap = mu * dt_s;
        let reneged = match patience_s {
            Some(p) => (total - cap - mu * p).max(0.0),
            None => 0.0,
        };
        let left = total - reneged;
        let served = left.min(cap);
        self.backlog = left - served;
        let rho = if cap > 0.0 && inflow > 0.0 {
            (inflow / cap).min(RHO_MAX)
        } else {
            0.0
        };
        let busy = if dt_s > 0.0 {
            served * svc.mean_s / dt_s
        } else {
            0.0
        };
        let fluid_s = if mu > 0.0 { self.backlog / mu } else { 0.0 };
        let wait = if self.backlog > EMPTY || c <= 0.0 {
            Wait {
                fluid_s,
                p_wait: 0.0,
                cond_mean_s: 0.0,
            }
        } else {
            Wait {
                fluid_s,
                p_wait: libm::pow(rho, libm::sqrt(2.0 * (c + 1.0)) - 1.0),
                cond_mean_s: svc.mean_s * (1.0 + svc.scv) / 2.0 / (c * (1.0 - rho)),
            }
        };
        StationStep {
            served,
            reneged,
            rho,
            busy,
            wait,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXP_1MS: Service = Service {
        mean_s: 0.001,
        scv: 1.0,
    };

    #[test]
    fn mm1_mean_wait_matches_theory() {
        let mut st = Station::new(1.0);
        let r = st.step(0.8, EXP_1MS, 0.001, None);
        assert!((r.wait.mean_s() - 0.004).abs() < 1e-12, "{r:?}");
    }

    #[test]
    fn mmc_close_to_erlang_c() {
        // Ruling P5-1: Erlang C mean wait for c 8, S 10 ms, rho 0.9.
        const ERLANG_C_W: f64 = 0.008769162376828215;
        let mut st = Station::new(8.0);
        let svc = Service {
            mean_s: 0.01,
            scv: 1.0,
        };
        let r = st.step(0.9 * 8.0 / 0.01 * 0.001, svc, 0.001, None);
        assert!(
            (r.wait.mean_s() - ERLANG_C_W).abs() < 0.1 * ERLANG_C_W,
            "{r:?}"
        );
    }

    #[test]
    fn overload_backlog_grows_linearly() {
        let mut st = Station::new(1.0);
        let mut last = None;
        for _ in 0..100 {
            last = Some(st.step(2.0, EXP_1MS, 0.001, None));
        }
        let r = last.unwrap();
        assert_eq!(st.backlog, 100.0);
        assert_eq!(r.wait.fluid_s, 0.1);
        assert_eq!(r.wait.p_wait, 0.0);
    }

    #[test]
    fn patience_caps_the_backlog() {
        let mut st = Station::new(1.0);
        let (mut served, mut reneged) = (0.0, 0.0);
        for _ in 0..100 {
            let r = st.step(2.0, EXP_1MS, 0.001, Some(0.01));
            assert!(st.backlog <= 10.0 + 1e-9, "{}", st.backlog);
            served += r.served;
            reneged += r.reneged;
        }
        assert!(reneged > 0.0);
        assert_eq!(reneged, 200.0 - served - st.backlog);
    }

    #[test]
    fn idle_station_has_no_wait() {
        let mut st = Station::new(4.0);
        let r = st.step(0.0, EXP_1MS, 0.001, None);
        assert_eq!(r.rho, 0.0);
        assert_eq!(r.wait.mean_s(), 0.0);
        for v in [
            r.served,
            r.reneged,
            r.busy,
            r.wait.fluid_s,
            r.wait.p_wait,
            r.wait.cond_mean_s,
        ] {
            assert!(!v.is_nan());
        }
    }

    #[test]
    fn wait_quantile_inverts_survival() {
        let w = Wait {
            fluid_s: 0.002,
            p_wait: 0.3,
            cond_mean_s: 0.01,
        };
        for u in [0.75, 0.9, 0.99] {
            assert!(
                (w.survival(w.quantile_s(u)) - (1.0 - u)).abs() < 1e-12,
                "u {u}"
            );
        }
        assert_eq!(w.quantile_s(0.5), 0.002);
    }
}
