use std::collections::VecDeque;

use failcraft_engine_core::rand_core::Rng;
use failcraft_schema::WaitingRoomConfig;

pub(crate) fn allowed(outflow_per_s: u32, open_ns: u64, now_ns: u64) -> u64 {
    if now_ns <= open_ns {
        return 0;
    }
    let elapsed = now_ns - open_ns;
    ((u128::from(outflow_per_s) * u128::from(elapsed)) / 1_000_000_000) as u64
}

pub(crate) struct DcView {
    synced: u64,
    local: Vec<u64>,
}

impl DcView {
    pub fn new(datacenters: usize) -> Self {
        DcView {
            synced: 0,
            local: vec![0; datacenters.max(1)],
        }
    }

    pub fn admits(&self, dc: usize, max_active: u64) -> bool {
        self.synced.saturating_add(self.local[dc]) < max_active
    }

    pub fn admitted(&mut self, dc: usize) {
        self.local[dc] += 1;
    }

    pub fn sync(&mut self, active: u64) {
        self.synced = active;
        self.local.fill(0);
    }
}

pub(crate) fn shuffle(xs: &mut [u32], rng: &mut impl Rng) {
    if xs.len() < 2 {
        return;
    }
    for i in (1..xs.len()).rev() {
        let j = (rng.next_u64() % (i as u64 + 1)) as usize;
        xs.swap(i, j);
    }
}

pub(crate) struct Room {
    pub queue: VecDeque<u32>,
    pub queued: Vec<bool>,
    pub held: Vec<Vec<u32>>,
    pub admitted_ns: Vec<u64>,
    pub wait_since: Vec<u64>,
    pub seq: Vec<u32>,
    pub session_gen: Vec<u32>,
    pub active: u64,
    pub admitted_total: u64,
    pub next_seq: u32,
    pub waiting_count: u64,
    pub dc: DcView,
    pub tick_armed: bool,
    pub sync_armed: bool,
    pub opened: bool,
    pub admissions: Vec<(u64, u32)>,
}

impl Room {
    pub fn new(cfg: &WaitingRoomConfig, identities: usize) -> Self {
        Room {
            queue: VecDeque::new(),
            queued: vec![false; identities],
            held: vec![Vec::new(); identities],
            admitted_ns: vec![u64::MAX; identities],
            wait_since: vec![u64::MAX; identities],
            seq: vec![u32::MAX; identities],
            session_gen: vec![0; identities],
            active: 0,
            admitted_total: 0,
            next_seq: 0,
            waiting_count: 0,
            dc: DcView::new(cfg.datacenters as usize),
            tick_armed: false,
            sync_armed: false,
            opened: false,
            admissions: Vec::new(),
        }
    }

    pub fn has_valid_session(&self, id: u32, now_ns: u64, session_ns: u64) -> bool {
        let a = self.admitted_ns[id as usize];
        a != u64::MAX && now_ns < a.saturating_add(session_ns)
    }

    pub fn dc_allows(&self, id: u32, cfg: &WaitingRoomConfig) -> bool {
        let Some(max) = cfg.max_active else {
            return true;
        };
        let dc = (id as usize) % (cfg.datacenters as usize).max(1);
        self.dc.admits(dc, u64::from(max))
    }

    pub fn overshoot(&self, cfg: &WaitingRoomConfig) -> f64 {
        cfg.max_active
            .map_or(0.0, |max| self.active.saturating_sub(u64::from(max)) as f64)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_engine_core::RngStreams;
    use failcraft_schema::Seed;

    #[test]
    fn outflow_budget_is_integer_exact() {
        assert_eq!(allowed(3, 0, 999_999_999), 2);
        assert_eq!(allowed(3, 0, 1_000_000_000), 3);
        assert_eq!(allowed(3, 5, 4), 0);
    }

    #[test]
    fn stale_global_state_overshoots() {
        let mut four = DcView::new(4);
        let mut admitted = 0;
        for dc in 0..4 {
            while four.admits(dc, 100) {
                four.admitted(dc);
                admitted += 1;
            }
        }
        assert_eq!(admitted, 400);

        let mut one = DcView::new(1);
        let mut admitted_one = 0;
        while one.admits(0, 100) {
            one.admitted(0);
            admitted_one += 1;
        }
        assert_eq!(admitted_one, 100);
    }

    #[test]
    fn shuffle_is_a_seeded_permutation() {
        let seed: Seed = "000000000000002a".parse().unwrap();
        let mut a: Vec<u32> = (0..32).collect();
        let mut b = a.clone();
        let mut r1 = RngStreams::new(seed.0).stream("test/room");
        let mut r2 = RngStreams::new(seed.0).stream("test/room");
        shuffle(&mut a, &mut r1);
        shuffle(&mut b, &mut r2);
        assert_eq!(a, b);
        assert_ne!(a, (0..32).collect::<Vec<_>>());
        a.sort_unstable();
        assert_eq!(a, (0..32).collect::<Vec<_>>());
    }
}
