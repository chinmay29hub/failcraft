//! Load-balancer algorithm state: EWMA latency scores and the consistent-hash ring.

use failcraft_engine_core::splitmix64;

/// EWMA decay time constant (planner choice, not a setting).
const EWMA_DECAY_NS: f64 = 10_000_000_000.0;
/// Virtual nodes per target on the ring.
const VNODES: u32 = 100;

/// Per-replica smoothed response time, `(ewma_ns, last_update_ns)`; 0 means unseen.
#[derive(Default)]
pub(crate) struct Ewma(Vec<(f64, u64)>);

impl Ewma {
    pub(crate) fn new(replicas: usize) -> Self {
        Self(vec![(0.0, 0); replicas])
    }

    pub(crate) fn enabled(&self) -> bool {
        !self.0.is_empty()
    }

    pub(crate) fn score(&self, replica: usize) -> f64 {
        self.0.get(replica).map_or(0.0, |e| e.0)
    }

    /// `ewma += (sample - ewma) * (1 - exp(-dt / tau))`; `peak` jumps up to a bigger sample.
    pub(crate) fn observe(&mut self, replica: usize, sample_ns: u64, now: u64, peak: bool) {
        let Some(e) = self.0.get_mut(replica) else {
            return;
        };
        let sample = sample_ns as f64;
        if e.1 == 0 || (peak && sample > e.0) {
            e.0 = sample;
        } else {
            let w = 1.0 - libm::exp(-((now - e.1) as f64) / EWMA_DECAY_NS);
            e.0 += (sample - e.0) * w;
        }
        e.1 = now.max(1);
    }
}

/// `VNODES` points per target, sorted by position.
pub(crate) fn build_ring(targets: usize) -> Vec<(u64, u32)> {
    let mut ring: Vec<(u64, u32)> = (0..targets as u32)
        .flat_map(|t| {
            (0..VNODES).map(move |v| (splitmix64((u64::from(t) << 32) | u64::from(v)), t))
        })
        .collect();
    ring.sort_unstable();
    ring
}

/// The target indices in ring order from `buyer`'s key: the first point at or after it,
/// wrapping around. Each call yields up to `ring.len()` entries (repeats included).
pub(crate) fn ring_walk(ring: &[(u64, u32)], buyer: u32) -> impl Iterator<Item = u32> + '_ {
    let key = splitmix64(u64::from(buyer));
    let start = ring.partition_point(|&(p, _)| p < key);
    (0..ring.len()).map(move |i| ring[(start + i) % ring.len()].1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ring_is_sticky_and_spreads() {
        let ring = build_ring(4);
        let mut hits = [0u32; 4];
        for b in 0..4000 {
            let t = ring_walk(&ring, b).next().unwrap();
            assert_eq!(t, ring_walk(&ring, b).next().unwrap());
            hits[t as usize] += 1;
        }
        assert!(hits.iter().all(|&h| h > 600), "{hits:?}");
    }

    #[test]
    fn peak_jumps_ewma_decays() {
        let mut e = Ewma::new(1);
        e.observe(0, 1_000, 1, false);
        e.observe(0, 9_000, 2, true);
        assert_eq!(e.score(0), 9_000.0);
        e.observe(0, 1_000, 5_000_000_000, false);
        assert!(e.score(0) < 9_000.0 && e.score(0) > 1_000.0);
    }
}
