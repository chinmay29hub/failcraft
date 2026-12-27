//! 90% intervals and statuses for estimated checks (F11).

use failcraft_schema::CheckStatus;

/// Two-sided 90% normal quantile, `Φ⁻¹(0.95)`.
pub const Z90: f64 = 1.6448536269514722;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Estimate {
    pub mean: f64,
    pub lo: f64,
    pub hi: f64,
}

/// Count interval: `spread = Z90·√μ + rel·μ`; a structural zero gives `[0, 0]`.
pub fn count_estimate(mean: f64, rel: f64) -> Estimate {
    let mean = mean.max(0.0);
    let spread = Z90 * libm::sqrt(mean) + rel * mean;
    Estimate {
        mean,
        lo: (mean - spread).max(0.0),
        hi: mean + spread,
    }
}

/// Share interval over `n` trials, widened by `abs` and clipped to [0, 1].
/// With no trials (`n < 1e−9`) the interval is the point `p` (ruling P5-3).
pub fn share_estimate(p: f64, n: f64, abs: f64) -> Estimate {
    if n < 1e-9 {
        return Estimate {
            mean: p,
            lo: p,
            hi: p,
        };
    }
    let spread = Z90 * libm::sqrt((p * (1.0 - p)).max(0.0) / n) + abs;
    Estimate {
        mean: p,
        lo: (p - spread).max(0.0),
        hi: (p + spread).min(1.0),
    }
}

/// `fail` when `lo ≥ 1`, `warn` when `hi ≥ 1`, else `pass`.
pub fn count_status(e: &Estimate) -> CheckStatus {
    if e.lo >= 1.0 {
        CheckStatus::Fail
    } else if e.hi >= 1.0 {
        CheckStatus::Warn
    } else {
        CheckStatus::Pass
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn est(mean: f64, lo: f64, hi: f64) -> Estimate {
        Estimate { mean, lo, hi }
    }

    #[test]
    fn count_interval() {
        let e = count_estimate(100.0, 0.3);
        assert_eq!(e.mean, 100.0);
        assert!((e.lo - 53.551463730485).abs() < 1e-9, "{e:?}");
        assert!((e.hi - 146.448536269515).abs() < 1e-9, "{e:?}");
        assert_eq!(count_estimate(0.0, 0.3), est(0.0, 0.0, 0.0));
    }

    #[test]
    fn count_status_rule() {
        assert_eq!(count_status(&est(2.0, 1.0, 3.0)), CheckStatus::Fail);
        assert_eq!(count_status(&est(0.5, 0.0, 1.0)), CheckStatus::Warn);
        assert_eq!(count_status(&est(0.5, 0.0, 0.99)), CheckStatus::Pass);
    }

    #[test]
    fn share_interval_clips() {
        assert_eq!(share_estimate(0.99, 10.0, 0.05).hi, 1.0);
        assert_eq!(share_estimate(1.0, 0.0, 0.05), est(1.0, 1.0, 1.0));
    }
}
