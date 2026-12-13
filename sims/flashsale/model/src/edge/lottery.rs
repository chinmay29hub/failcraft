use failcraft_engine_core::rand_core::Rng;

pub(crate) fn draw(entries: &mut [u32], winners: usize, rng: &mut impl Rng) -> usize {
    let n = entries.len();
    let k = winners.min(n);
    for i in 0..k {
        let j = i + (rng.next_u64() % (n - i) as u64) as usize;
        entries.swap(i, j);
    }
    k
}

pub(crate) struct Lottery {
    pub entries: Vec<u32>,
    pub entered: Vec<bool>,
    pub token_ns: Vec<u64>,
    pub drawn: bool,
}

impl Lottery {
    pub fn new(identities: usize) -> Self {
        Lottery {
            entries: Vec::new(),
            entered: vec![false; identities],
            token_ns: vec![u64::MAX; identities],
            drawn: false,
        }
    }

    pub fn has_valid_token(&self, id: u32, now_ns: u64, ttl_ns: u64) -> bool {
        let t = self.token_ns[id as usize];
        t != u64::MAX && now_ns < t.saturating_add(ttl_ns)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_engine_core::RngStreams;
    use failcraft_schema::Seed;
    use std::collections::BTreeSet;

    #[test]
    fn draw_picks_k_distinct_seeded() {
        let seed: Seed = "000000000000002a".parse().unwrap();
        let mut a: Vec<u32> = (0..10).collect();
        let mut b = a.clone();
        let mut r1 = RngStreams::new(seed.0).stream("test/lottery");
        let mut r2 = RngStreams::new(seed.0).stream("test/lottery");
        let k1 = draw(&mut a, 3, &mut r1);
        let k2 = draw(&mut b, 3, &mut r2);
        assert_eq!(k1, 3);
        assert_eq!(k2, 3);
        assert_eq!(a[..k1], b[..k2]);
        let set: BTreeSet<u32> = a[..k1].iter().copied().collect();
        assert_eq!(set.len(), 3);
    }
}
