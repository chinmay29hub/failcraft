//! Mass series: delay lines, integer carries and the chunked FIFO (F2).

use std::collections::VecDeque;

use crate::dist::PROBES;

/// A ring of future per-tick masses, `W` components each, reaching
/// `horizon_ticks` ahead of `now`.
pub struct DelayLine<const W: usize> {
    slots: Vec<[f64; W]>,
}

impl<const W: usize> DelayLine<W> {
    pub fn new(horizon_ticks: usize) -> Self {
        DelayLine {
            slots: vec![[0.0; W]; horizon_ticks + 1],
        }
    }

    /// Adds `mass` to tick `at` (`now ≤ at ≤ now + horizon`; later ticks
    /// land in the last slot).
    pub fn add(&mut self, now: usize, at: usize, mass: [f64; W]) {
        let horizon = self.slots.len() - 1;
        let ahead = at.saturating_sub(now);
        debug_assert!(
            ahead <= horizon,
            "delay {ahead} ticks beyond horizon {horizon}"
        );
        let ix = (now + ahead.min(horizon)) % self.slots.len();
        for (s, m) in self.slots[ix].iter_mut().zip(mass) {
            *s += m;
        }
    }

    /// Removes and returns the mass due at `now`.
    pub fn take(&mut self, now: usize) -> [f64; W] {
        let ix = now % self.slots.len();
        std::mem::replace(&mut self.slots[ix], [0.0; W])
    }

    /// Spreads `mass` over the probe delays: 1/J per probe, at
    /// `now + max(1, ⌈delay/dt⌉)`.
    pub fn spread(&mut self, now: usize, mass: [f64; W], delays_s: &[f64; PROBES], dt_s: f64) {
        let part = mass.map(|m| m / PROBES as f64);
        for d in delays_s {
            let ticks = ((d / dt_s).ceil() as usize).max(1);
            self.add(now, now.saturating_add(ticks), part);
        }
    }
}

/// Turns fractional mass into integer counts: emits `⌊total⌋ − emitted`.
#[derive(Default)]
pub struct Carry {
    total: f64,
    emitted: u64,
}

impl Carry {
    pub fn add(&mut self, mass: f64) -> u64 {
        self.total += mass;
        let due = (self.total.floor().max(0.0) as u64).saturating_sub(self.emitted);
        self.emitted += due;
        due
    }

    pub fn total(&self) -> f64 {
        self.total
    }
}

/// Probe `j`'s share of `n`: `⌊(j+1)n/J⌋ − ⌊jn/J⌋`, summing to `n` over `j`.
pub fn split_count(n: u64, j: usize) -> u64 {
    let (n, j, p) = (u128::from(n), j as u128, PROBES as u128);
    ((j + 1) * n / p - j * n / p) as u64
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chunk<const N: usize> {
    pub tick: u32,
    pub mass: [f64; N],
}

/// FIFO of mass chunks tagged with their send tick (non-decreasing).
#[derive(Default)]
pub struct Fifo<const N: usize> {
    chunks: VecDeque<Chunk<N>>,
    /// Chunks at the front already passed to `age_out`.
    aged: usize,
}

impl<const N: usize> Fifo<N> {
    /// Appends mass; merges into the back chunk when it has the same tick and
    /// has not been aged out yet.
    pub fn push(&mut self, tick: u32, mass: [f64; N]) {
        if self.aged < self.chunks.len()
            && let Some(back) = self.chunks.back_mut()
            && back.tick == tick
        {
            for (b, m) in back.mass.iter_mut().zip(mass) {
                *b += m;
            }
            return;
        }
        self.chunks.push_back(Chunk { tick, mass });
    }

    /// Multiplies every chunk's mass by `factor` (per-replica state when the replica count changes).
    pub fn scale(&mut self, factor: f64) {
        for c in &mut self.chunks {
            c.mass = c.mass.map(|m| m * factor);
        }
    }

    pub fn total(&self) -> f64 {
        self.chunks.iter().map(|c| c.mass.iter().sum::<f64>()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty()
    }

    /// Finds a cohort in a FIFO whose tags are distinct ingress ticks.
    pub fn cohort_mut(&mut self, tick: u32) -> Option<&mut Chunk<N>> {
        let index = self
            .chunks
            .binary_search_by_key(&tick, |cohort| cohort.tick)
            .ok()?;
        self.chunks.get_mut(index)
    }

    /// Removes one cohort, preserving the age marker of the remaining queue.
    pub fn remove_cohort(&mut self, tick: u32) {
        if let Ok(index) = self
            .chunks
            .binary_search_by_key(&tick, |cohort| cohort.tick)
        {
            self.chunks.remove(index);
            self.aged -= usize::from(index < self.aged);
        }
    }

    /// Removes all cohorts at or before `cutoff`, summing each class independently.
    pub fn discard_through(&mut self, cutoff: u32) -> [f64; N] {
        let mut discarded = [0.0; N];
        while self.chunks.front().is_some_and(|c| c.tick <= cutoff) {
            let c = self.chunks.pop_front().expect("checked front");
            for (total, part) in discarded.iter_mut().zip(c.mass) {
                *total += part;
            }
            self.aged = self.aged.saturating_sub(1);
        }
        discarded
    }

    /// Pops `amount` of mass from the front into `out` (appended), splitting
    /// the last chunk proportionally across its components.
    pub fn pop_into(&mut self, amount: f64, out: &mut Vec<Chunk<N>>) {
        let mut left = amount;
        while left > 0.0 {
            let Some(front) = self.chunks.front_mut() else {
                break;
            };
            let sum: f64 = front.mass.iter().sum();
            if sum <= left {
                left -= sum;
                out.extend(self.chunks.pop_front());
                self.aged = self.aged.saturating_sub(1);
            } else {
                let frac = left / sum;
                let part = front.mass.map(|m| m * frac);
                for (f, p) in front.mass.iter_mut().zip(part) {
                    *f -= p;
                }
                out.push(Chunk {
                    tick: front.tick,
                    mass: part,
                });
                break;
            }
        }
    }

    /// Calls `f` once per chunk, the first time its `tick ≤ cutoff`.
    pub fn age_out(&mut self, cutoff: u32, mut f: impl FnMut(&mut Chunk<N>)) {
        while let Some(c) = self.chunks.get_mut(self.aged) {
            if c.tick > cutoff {
                break;
            }
            f(c);
            self.aged += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fifo_scale_keeps_total_mass_when_replicas_change() {
        for (from, to) in [(4.0, 3.0), (3.0, 12.0)] {
            let mut q = Fifo::<2>::default();
            q.push(1, [6.0, 2.0]);
            q.push(2, [4.0, 0.0]);
            let total = q.total() * from;
            q.scale(from / to);
            assert!((q.total() * to - total).abs() < 1e-9, "{from} -> {to}");
        }
    }

    #[test]
    fn carry_emits_rounded_cumulative() {
        let mut c = Carry::default();
        let out: Vec<u64> = (0..3).map(|_| c.add(0.4)).collect();
        assert_eq!(out, [0, 0, 1]);
        assert!((c.total() - 1.2).abs() < 1e-12);
    }

    #[test]
    fn split_count_sums_exactly() {
        for n in [0, 1, 31, 32, 33, 1_000_003] {
            let sum: u64 = (0..PROBES).map(|j| split_count(n, j)).sum();
            assert_eq!(sum, n);
        }
    }

    #[test]
    fn delay_line_spreads_over_probes() {
        let mut dl = DelayLine::<1>::new(16);
        dl.spread(0, [32.0], &[0.005; PROBES], 0.001);
        for t in 0..16 {
            let want = if t == 5 { [32.0] } else { [0.0] };
            assert_eq!(dl.take(t), want, "tick {t}");
        }
    }

    #[test]
    fn fifo_pops_proportionally() {
        // Ruling P5-2: (1, [1, 1]), (2, [6, 0]).
        let mut f = Fifo::<2>::default();
        f.push(1, [1.0, 1.0]);
        f.push(2, [6.0, 0.0]);
        let mut out = Vec::new();
        f.pop_into(5.0, &mut out);
        assert_eq!(
            out,
            [
                Chunk {
                    tick: 1,
                    mass: [1.0, 1.0]
                },
                Chunk {
                    tick: 2,
                    mass: [3.0, 0.0]
                }
            ]
        );
        assert_eq!(f.total(), 3.0);
    }

    #[test]
    fn fifo_push_merges_equal_ticks() {
        let mut f = Fifo::<1>::default();
        f.push(1, [1.0]);
        f.push(1, [2.0]);
        let mut out = Vec::new();
        f.pop_into(10.0, &mut out);
        assert_eq!(
            out,
            [Chunk {
                tick: 1,
                mass: [3.0]
            }]
        );
    }

    #[test]
    fn fifo_age_out_visits_each_chunk_once() {
        let mut f = Fifo::<1>::default();
        for t in 1..=3 {
            f.push(t, [1.0]);
        }
        let mut seen = Vec::new();
        f.age_out(2, |c| seen.push(c.tick));
        assert_eq!(seen, [1, 2]);
        seen.clear();
        f.age_out(3, |c| seen.push(c.tick));
        assert_eq!(seen, [3]);
    }
}
