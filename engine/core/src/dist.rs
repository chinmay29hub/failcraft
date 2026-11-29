use crate::rng::unit_f64;
use failcraft_schema::Dist;
use rand_xoshiro::rand_core::Rng;

pub trait SampleNs {
    fn sample_ns(&self, rng: &mut impl Rng) -> u64;
}

/// Round to nearest; `as` saturates (>= 2^64 -> MAX, negative/NaN -> 0).
fn to_ns(x: f64) -> u64 {
    x.round() as u64
}

impl SampleNs for Dist {
    fn sample_ns(&self, rng: &mut impl Rng) -> u64 {
        match *self {
            Dist::Constant { ns } => ns,
            Dist::Uniform { min_ns, max_ns } => {
                if max_ns <= min_ns {
                    return min_ns;
                }
                match (max_ns - min_ns).checked_add(1) {
                    // ponytail: modulo bias accepted at simulation ranges
                    Some(span) => min_ns + rng.next_u64() % span,
                    None => rng.next_u64(), // full u64 range
                }
            }
            Dist::Exponential { mean_ns } => {
                let u = unit_f64(rng);
                to_ns(-(mean_ns as f64) * libm::log(1.0 - u))
            }
            Dist::LogNormal { median_ns, sigma } => {
                let (u1, u2) = (unit_f64(rng), unit_f64(rng));
                let z = libm::sqrt(-2.0 * libm::log(1.0 - u1))
                    * libm::cos(2.0 * core::f64::consts::PI * u2);
                to_ns(median_ns as f64 * libm::exp(sigma * z))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RngStreams;

    #[test]
    fn exponential_mean_within_1pct() {
        let mut r = RngStreams::new(7).stream("e");
        let d = Dist::Exponential { mean_ns: 1_000_000 };
        let mean = (0..1_000_000)
            .map(|_| d.sample_ns(&mut r) as f64)
            .sum::<f64>()
            / 1e6;
        assert!((mean - 1_000_000.0).abs() / 1_000_000.0 < 0.01, "{mean}");
    }

    #[test]
    fn lognormal_median_within_1pct() {
        let mut r = RngStreams::new(9).stream("l");
        let d = Dist::LogNormal {
            median_ns: 2_000_000,
            sigma: 0.5,
        };
        let mut v: Vec<u64> = (0..200_001).map(|_| d.sample_ns(&mut r)).collect();
        v.sort_unstable();
        assert!((v[100_000] as f64 - 2e6).abs() / 2e6 < 0.01);
    }

    #[test]
    fn uniform_and_constant() {
        let mut r = RngStreams::new(3).stream("x");
        assert_eq!(Dist::Constant { ns: 7 }.sample_ns(&mut r), 7);
        for _ in 0..10_000 {
            let x = Dist::Uniform {
                min_ns: 10,
                max_ns: 20,
            }
            .sample_ns(&mut r);
            assert!((10..=20).contains(&x));
        }
    }
}
