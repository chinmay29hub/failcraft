//! Distributions in `f64` seconds and stratified probes (F3).

use failcraft_schema::Dist;

/// Stratified probe points per distribution.
pub const PROBES: usize = 32;

/// Odd multipliers, so `j -> (j·M + s) mod 32` is a bijection.
const M: [usize; 8] = [1, 5, 9, 13, 17, 21, 25, 29];

/// The `j`-th probe of stage `stage`: a stage-specific permutation of the
/// midpoints `(k + 0.5) / 32`, so summed stage quantiles form a Latin hypercube.
pub fn probe_u(stage: usize, j: usize) -> f64 {
    let k = ((j % PROBES) * M[stage % 8] + stage % PROBES) % PROBES;
    (k as f64 + 0.5) / PROBES as f64
}

fn s(ns: u64) -> f64 {
    ns as f64 / 1e9
}

pub fn mean_s(d: &Dist) -> f64 {
    match *d {
        Dist::Constant { ns } => s(ns),
        Dist::Uniform { min_ns, max_ns } => (s(min_ns) + s(max_ns)) / 2.0,
        Dist::Exponential { mean_ns } => s(mean_ns),
        Dist::LogNormal { median_ns, sigma } => s(median_ns) * libm::exp(sigma * sigma / 2.0),
    }
}

/// Squared coefficient of variation (variance / mean²); 0 for a zero mean.
pub fn scv(d: &Dist) -> f64 {
    match *d {
        Dist::Constant { .. } => 0.0,
        Dist::Uniform { min_ns, max_ns } => {
            let (a, b) = (s(min_ns), s(max_ns));
            let m = (a + b) / 2.0;
            if m > 0.0 {
                (b - a) * (b - a) / 12.0 / (m * m)
            } else {
                0.0
            }
        }
        Dist::Exponential { mean_ns } => {
            if mean_ns > 0 {
                1.0
            } else {
                0.0
            }
        }
        Dist::LogNormal { median_ns, sigma } => {
            if median_ns > 0 {
                libm::expm1(sigma * sigma)
            } else {
                0.0
            }
        }
    }
}

pub fn quantile_s(d: &Dist, u: f64) -> f64 {
    match *d {
        Dist::Constant { ns } => s(ns),
        Dist::Uniform { min_ns, max_ns } => {
            let (a, b) = (s(min_ns), s(max_ns));
            a + u * (b - a)
        }
        Dist::Exponential { mean_ns } => {
            if mean_ns == 0 {
                0.0
            } else {
                -s(mean_ns) * libm::log1p(-u)
            }
        }
        Dist::LogNormal { median_ns, sigma } => {
            if median_ns == 0 {
                0.0
            } else {
                s(median_ns) * libm::exp(sigma * norm_inv(u))
            }
        }
    }
}

pub fn cdf_s(d: &Dist, t_s: f64) -> f64 {
    let step = |at: f64| if t_s >= at { 1.0 } else { 0.0 };
    match *d {
        Dist::Constant { ns } => step(s(ns)),
        Dist::Uniform { min_ns, max_ns } => {
            let (a, b) = (s(min_ns), s(max_ns));
            if b > a {
                ((t_s - a) / (b - a)).clamp(0.0, 1.0)
            } else {
                step(a)
            }
        }
        Dist::Exponential { mean_ns } => {
            if mean_ns == 0 {
                step(0.0)
            } else if t_s <= 0.0 {
                0.0
            } else {
                -libm::expm1(-t_s / s(mean_ns))
            }
        }
        Dist::LogNormal { median_ns, sigma } => {
            let m = s(median_ns);
            if t_s <= 0.0 {
                0.0
            } else if m == 0.0 || sigma <= 0.0 {
                step(m)
            } else {
                norm_cdf(libm::log(t_s / m) / sigma)
            }
        }
    }
}

/// Standard normal CDF, `Φ(x) = 0.5·erfc(−x/√2)`.
pub fn norm_cdf(x: f64) -> f64 {
    0.5 * libm::erfc(-x / core::f64::consts::SQRT_2)
}

const A: [f64; 6] = [
    -3.969683028665376e+01,
    2.209460984245205e+02,
    -2.759285104469687e+02,
    1.38357751867269e+02,
    -3.066479806614716e+01,
    2.506628277459239e+00,
];
const B: [f64; 5] = [
    -5.447609879822406e+01,
    1.615858368580409e+02,
    -1.556989798598866e+02,
    6.680131188771972e+01,
    -1.328068155288572e+01,
];
const C: [f64; 6] = [
    -7.784894002430293e-03,
    -3.223964580411365e-01,
    -2.400758277161838e+00,
    -2.549732539343734e+00,
    4.374664141464968e+00,
    2.938163982698783e+00,
];
const D: [f64; 4] = [
    7.784695709041462e-03,
    3.224671290700398e-01,
    2.445134137142996e+00,
    3.754408661907416e+00,
];
const P_LOW: f64 = 0.02425;

/// Tail branch of Acklam's approximation, for `q = √(−2 ln p)`.
fn acklam_tail(q: f64) -> f64 {
    (((((C[0] * q + C[1]) * q + C[2]) * q + C[3]) * q + C[4]) * q + C[5])
        / ((((D[0] * q + D[1]) * q + D[2]) * q + D[3]) * q + 1.0)
}

/// Inverse standard normal CDF: Acklam's rational approximation plus one
/// Halley step. Returns ±∞ outside (0, 1).
pub fn norm_inv(p: f64) -> f64 {
    if p <= 0.0 {
        return f64::NEG_INFINITY;
    }
    if p >= 1.0 {
        return f64::INFINITY;
    }
    let x = if p < P_LOW {
        acklam_tail(libm::sqrt(-2.0 * libm::log(p)))
    } else if p <= 1.0 - P_LOW {
        let q = p - 0.5;
        let r = q * q;
        (((((A[0] * r + A[1]) * r + A[2]) * r + A[3]) * r + A[4]) * r + A[5]) * q
            / (((((B[0] * r + B[1]) * r + B[2]) * r + B[3]) * r + B[4]) * r + 1.0)
    } else {
        -acklam_tail(libm::sqrt(-2.0 * libm::log1p(-p)))
    };
    let e = norm_cdf(x) - p;
    let u = e * libm::sqrt(2.0 * core::f64::consts::PI) * libm::exp(x * x / 2.0);
    x - u / (1.0 + x * u / 2.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::Dist;

    const EXP_1MS: Dist = Dist::Exponential { mean_ns: 1_000_000 };

    #[test]
    fn exponential_quantile_and_mean() {
        assert_eq!(mean_s(&EXP_1MS), 0.001);
        assert!((quantile_s(&EXP_1MS, 0.5) - 0.001 * core::f64::consts::LN_2).abs() < 1e-15);
        assert!((cdf_s(&EXP_1MS, 0.001) - (1.0 - libm::exp(-1.0))).abs() < 1e-15);
        assert_eq!(cdf_s(&EXP_1MS, 0.0), 0.0);
        assert_eq!(cdf_s(&Dist::Exponential { mean_ns: 0 }, 0.0), 1.0);
    }

    #[test]
    fn lognormal_median_and_scv() {
        let d = Dist::LogNormal {
            median_ns: 2_000_000,
            sigma: 0.5,
        };
        assert!((quantile_s(&d, 0.5) - 0.002).abs() < 1e-12);
        assert!((scv(&d) - (libm::exp(0.25) - 1.0)).abs() < 1e-12);
        assert!((cdf_s(&d, 0.002) - 0.5).abs() < 1e-12);
    }

    #[test]
    fn norm_inv_matches_known_points() {
        assert!((norm_inv(0.975) - 1.959963984540054).abs() < 1e-12);
        assert_eq!(norm_inv(0.5), 0.0);
        for p in [1e-9, 0.01, 0.3, 0.9, 1.0 - 1e-9] {
            assert!((norm_cdf(norm_inv(p)) - p).abs() < 1e-12, "p {p}");
        }
    }

    #[test]
    fn uniform_and_constant() {
        let u = Dist::Uniform {
            min_ns: 0,
            max_ns: 2_000_000,
        };
        assert!((scv(&u) - 1.0 / 3.0).abs() < 1e-12);
        assert_eq!(quantile_s(&Dist::Constant { ns: 5 }, 0.9), 5e-9);
    }

    #[test]
    fn probes_are_a_permutation() {
        for s in 0..8 {
            let mut us: Vec<f64> = (0..PROBES).map(|j| probe_u(s, j)).collect();
            us.sort_by(f64::total_cmp);
            for (j, u) in us.iter().enumerate() {
                assert_eq!(*u, (j as f64 + 0.5) / 32.0, "stage {s}");
            }
        }
    }
}
