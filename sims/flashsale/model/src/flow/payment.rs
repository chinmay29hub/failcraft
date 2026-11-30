//! The payment call and what it settles into (F9). Each success with a payment link spreads
//! over the latency probes `L_j`: within the deadline `min(timeout_ms, payment_window_ms)` the
//! share `fail_prob` fails and the rest captures; past it the order times out at the deadline
//! and the non-failed share captures late at `L_j`.

use failcraft_engine_flow::dist::{PROBES, probe_u, quantile_s};
use failcraft_engine_flow::series::DelayLine;
use failcraft_schema::PaymentConfig;

/// Probe stage (F3) of the payment latency; the client uses 0–2, the server 3–5.
pub(crate) const PAY: usize = 6;

/// The payment outcomes due in one tick (masses).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct PaymentDue {
    /// Answered in time and not failed: the order confirms.
    pub captured: f64,
    /// Answered in time and failed: the order is restored.
    pub failed: f64,
    /// The deadline passed first: the order is restored.
    pub timed_out: f64,
    /// A capture after the deadline, on an order already being restored.
    pub late_captured: f64,
    /// The early share (F5) of `captured`.
    pub early_captured: f64,
}

pub(crate) struct PaymentStage {
    pub fail: f64,
    pub deadline_s: f64,
    /// The latency probes `L_j` (s).
    pub lat: [f64; PROBES],
    dt_s: f64,
    horizon: usize,
    /// `[captured, early captured, failed, timed out, late captured]`
    line: DelayLine<5>,
}

fn ticks(d_s: f64, dt_s: f64) -> usize {
    ((d_s / dt_s).ceil() as usize).max(1)
}

impl PaymentStage {
    /// Mass due at or after `horizon_ticks` (the run's tick count) is dropped.
    pub(crate) fn new(
        cfg: &PaymentConfig,
        payment_window_ms: u32,
        dt_s: f64,
        horizon_ticks: usize,
    ) -> PaymentStage {
        let deadline_s = f64::from(cfg.timeout_ms.min(payment_window_ms)) / 1e3;
        let lat: [f64; PROBES] = std::array::from_fn(|j| quantile_s(&cfg.latency, probe_u(PAY, j)));
        let reach = ticks(lat.iter().fold(deadline_s, |a, &l| a.max(l)), dt_s);
        PaymentStage {
            fail: cfg.fail_prob,
            deadline_s,
            lat,
            dt_s,
            horizon: horizon_ticks,
            line: DelayLine::new(reach.min(horizon_ticks)),
        }
    }

    /// `mass` orders (early share `early`) call the provider in tick `k`.
    pub(crate) fn start(&mut self, k: usize, mass: f64, early: f64) {
        if mass <= 0.0 {
            return;
        }
        let w = mass / PROBES as f64;
        let ok = (1.0 - self.fail) * w;
        for j in 0..PROBES {
            let l = self.lat[j];
            if l <= self.deadline_s {
                self.add(k, l, [ok, ok * early, self.fail * w, 0.0, 0.0]);
            } else {
                self.add(k, self.deadline_s, [0.0, 0.0, 0.0, w, 0.0]);
                self.add(k, l, [0.0, 0.0, 0.0, 0.0, ok]);
            }
        }
    }

    fn add(&mut self, k: usize, d_s: f64, mass: [f64; 5]) {
        let at = k.saturating_add(ticks(d_s, self.dt_s));
        if at < self.horizon {
            self.line.add(k, at, mass);
        }
    }

    /// The outcomes due in tick `k`. Call once per tick, in order.
    pub(crate) fn due(&mut self, k: usize) -> PaymentDue {
        let [captured, early_captured, failed, timed_out, late_captured] = self.line.take(k);
        PaymentDue {
            captured,
            failed,
            timed_out,
            late_captured,
            early_captured,
        }
    }

    /// `E[min(L, deadline)]`: how long the call holds the checkout thread.
    pub(crate) fn mean_held_s(&self) -> f64 {
        self.lat
            .iter()
            .map(|&l| l.min(self.deadline_s))
            .sum::<f64>()
            / PROBES as f64
    }

    /// The share of calls that confirm: answered in time and not failed.
    pub(crate) fn confirm_share(&self) -> f64 {
        let in_time = self.lat.iter().filter(|&&l| l <= self.deadline_s).count();
        (1.0 - self.fail) * in_time as f64 / PROBES as f64
    }
}

/// The share of resend-delay probes shorter than the purchase transaction `txn_s`: the two
/// purchases overlap, so a naive per-user count misses the first order (F10).
pub(crate) fn overlap(delays_s: &[f64; PROBES], txn_s: f64) -> f64 {
    delays_s.iter().filter(|&&d| d < txn_s).count() as f64 / PROBES as f64
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::Dist;

    fn cfg(latency_ns: u64, fail_prob: f64, timeout_ms: u32) -> PaymentConfig {
        serde_json::from_value(serde_json::json!({
            "latency": {"kind": "constant", "ns": latency_ns},
            "fail_prob": fail_prob,
            "timeout_ms": timeout_ms
        }))
        .unwrap()
    }

    fn sum(due: &[PaymentDue]) -> PaymentDue {
        due.iter().fold(PaymentDue::default(), |a, d| PaymentDue {
            captured: a.captured + d.captured,
            failed: a.failed + d.failed,
            timed_out: a.timed_out + d.timed_out,
            late_captured: a.late_captured + d.late_captured,
            early_captured: a.early_captured + d.early_captured,
        })
    }

    #[test]
    fn in_time_calls_fail_or_capture_after_the_latency() {
        // 10 ms at 1 ms ticks: everything is due at tick 10
        let mut s = PaymentStage::new(&cfg(10_000_000, 0.2, 2_000), 900_000, 0.001, 100);
        s.start(0, 10.0, 0.5);
        let due: Vec<PaymentDue> = (0..100).map(|k| s.due(k)).collect();
        assert!(
            due.iter()
                .enumerate()
                .all(|(k, d)| k == 10 || *d == PaymentDue::default())
        );
        let d = due[10];
        let close = |a: f64, b: f64| assert!((a - b).abs() <= 1e-12, "{a} vs {b}");
        close(d.captured, 8.0);
        close(d.early_captured, 4.0);
        close(d.failed, 2.0);
        assert_eq!((d.timed_out, d.late_captured), (0.0, 0.0));
        close(s.mean_held_s(), 0.01);
        close(s.confirm_share(), 0.8);
    }

    #[test]
    fn late_answers_time_out_then_capture_late() {
        // answers at 100 ms, gives up at 50 ms
        let mut s = PaymentStage::new(&cfg(100_000_000, 0.25, 50), 900_000, 0.001, 1_000);
        // a tick takes what is due before it starts new calls
        let mut due: Vec<PaymentDue> = (0..=3).map(|k| s.due(k)).collect();
        s.start(3, 4.0, 1.0);
        due.extend((4..1_000).map(|k| s.due(k)));
        assert_eq!(due[53].timed_out, 4.0);
        assert_eq!(due[103].late_captured, 3.0);
        let t = sum(&due);
        assert_eq!(
            (t.captured, t.failed, t.timed_out, t.late_captured),
            (0.0, 0.0, 4.0, 3.0)
        );
        assert_eq!(s.confirm_share(), 0.0);
        assert!((s.mean_held_s() - 0.05).abs() <= 1e-15);
    }

    #[test]
    fn the_payment_window_caps_the_deadline() {
        let mut s = PaymentStage::new(&cfg(100_000_000, 0.0, 5_000), 20, 0.001, 1_000);
        assert_eq!(s.deadline_s, 0.02);
        s.start(0, 1.0, 0.0);
        assert_eq!(s.due(20).timed_out, 1.0);
    }

    #[test]
    fn mass_past_the_horizon_is_dropped() {
        let mut s = PaymentStage::new(&cfg(100_000_000, 0.0, 50), 900_000, 0.001, 80);
        s.start(0, 1.0, 0.0);
        let t = sum(&(0..80).map(|k| s.due(k)).collect::<Vec<_>>());
        assert_eq!((t.timed_out, t.late_captured), (1.0, 0.0));
    }

    #[test]
    fn spread_latency_splits_at_the_deadline() {
        let c = PaymentConfig {
            latency: Dist::Uniform {
                min_ns: 0,
                max_ns: 100_000_000,
            },
            ..cfg(0, 0.0, 50)
        };
        let s = PaymentStage::new(&c, 900_000, 0.001, 1_000);
        // probes (j + 0.5)/32 of 100 ms: 16 of 32 are within 50 ms
        assert_eq!(s.confirm_share(), 0.5);
    }

    #[test]
    fn overlap_counts_shorter_delays() {
        let d: [f64; PROBES] = std::array::from_fn(|j| j as f64 * 0.001);
        assert_eq!(overlap(&d, 0.0), 0.0);
        assert_eq!(overlap(&d, 0.0045), 5.0 / 32.0);
        assert_eq!(overlap(&[0.001; PROBES], 0.0039), 1.0);
        assert_eq!(overlap(&[5.0; PROBES], 0.0039), 0.0);
    }
}
