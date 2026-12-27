use crate::hash::{fnv1a64, splitmix64};
use rand_xoshiro::Xoshiro256PlusPlus;
use rand_xoshiro::rand_core::{Rng, SeedableRng};

#[derive(Clone, Debug)]
/// Derives independent, named RNG streams from one master seed.
pub struct RngStreams {
    seed: u64,
}

impl RngStreams {
    pub fn new(seed: u64) -> Self {
        Self { seed }
    }

    pub fn stream(&self, key: &str) -> Xoshiro256PlusPlus {
        let k = fnv1a64(key.as_bytes());
        let mut bytes = [0u8; 32];
        for i in 0..4u64 {
            let w = splitmix64(self.seed ^ k.rotate_left((i * 16) as u32) ^ i);
            bytes[(i * 8) as usize..][..8].copy_from_slice(&w.to_le_bytes());
        }
        Xoshiro256PlusPlus::from_seed(bytes)
    }
}

/// Uniform f64 in [0, 1) with 53 bits of precision.
pub fn unit_f64(rng: &mut impl Rng) -> f64 {
    (rng.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand_xoshiro::rand_core::Rng;

    #[test]
    fn same_seed_same_stream() {
        let (mut a, mut b) = (
            RngStreams::new(42).stream("buyers"),
            RngStreams::new(42).stream("buyers"),
        );
        for _ in 0..1000 {
            assert_eq!(a.next_u64(), b.next_u64());
        }
    }

    #[test]
    fn streams_are_independent() {
        let s = RngStreams::new(42);
        let first: Vec<u64> = {
            let mut r = s.stream("a");
            (0..10).map(|_| r.next_u64()).collect()
        };
        let mut other = s.stream("b");
        for _ in 0..500 {
            other.next_u64();
        }
        let again: Vec<u64> = {
            let mut r = s.stream("a");
            (0..10).map(|_| r.next_u64()).collect()
        };
        assert_eq!(first, again);
        assert_ne!(first[0], s.stream("b").next_u64());
    }

    #[test]
    fn unit_f64_in_range() {
        let mut r = RngStreams::new(1).stream("u");
        for _ in 0..100_000 {
            let u = unit_f64(&mut r);
            assert!((0.0..1.0).contains(&u));
        }
    }
}
