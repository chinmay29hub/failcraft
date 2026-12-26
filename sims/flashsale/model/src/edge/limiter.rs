use failcraft_schema::{RateAlgorithm, RateLimiterConfig, RateScope};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Decision {
    Allow,
    Delay(u64),
    Reject,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Slot {
    bucket: TokenBucket,
    tat: u64,
    cur_win: u64,
    prev_count: u64,
    cur_count: u64,
}

enum Keying {
    Global,
    PerInstance { rr: usize },
    PerClient,
}

pub(crate) struct Limiter {
    policy: Policy,
    keying: Keying,
    slots: Vec<Slot>,
}

/// The decision rules shared by Exact identities and Flow's identity ranges.
pub(crate) struct Policy {
    algo: RateAlgorithm,
    rate_per_s: u32,
    burst: u32,
    interval_ns: u64,
    max_delay_ns: u64,
    window_ns: u64,
    window_limit: u64,
}

const ONE_TOKEN: u128 = 1_000_000_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TokenBucket {
    tokens: u128,
    last_ns: u64,
}

impl TokenBucket {
    fn full(burst: u32) -> Self {
        Self {
            tokens: u128::from(burst.max(1)) * ONE_TOKEN,
            last_ns: 0,
        }
    }

    fn take(&mut self, now_ns: u64, rate_per_s: u32, burst: u32) -> bool {
        let elapsed = now_ns.saturating_sub(self.last_ns);
        let refill = u128::from(elapsed).saturating_mul(u128::from(rate_per_s));
        let capacity = u128::from(burst.max(1)) * ONE_TOKEN;
        self.tokens = self.tokens.saturating_add(refill).min(capacity);
        self.last_ns = self.last_ns.max(now_ns);
        if self.tokens < ONE_TOKEN {
            return false;
        }
        self.tokens -= ONE_TOKEN;
        true
    }
}

impl Limiter {
    pub fn new(cfg: &RateLimiterConfig, identities: usize) -> Limiter {
        let (keying, count) = match cfg.scope {
            RateScope::Global {} => (Keying::Global, 1),
            RateScope::PerInstance { instances } => {
                (Keying::PerInstance { rr: 0 }, instances as usize)
            }
            RateScope::PerClient {} => (Keying::PerClient, identities.max(1)),
        };
        let policy = Policy::new(cfg);
        let slots = vec![policy.new_slot(); count];
        Limiter {
            policy,
            keying,
            slots,
        }
    }

    pub fn decide(&mut self, now_ns: u64, identity: u32) -> Decision {
        let ix = match &mut self.keying {
            Keying::Global => 0,
            Keying::PerInstance { rr } => {
                let cur = *rr;
                *rr = (*rr + 1) % self.slots.len();
                cur
            }
            Keying::PerClient => identity as usize,
        };
        self.policy.decide(now_ns, &mut self.slots[ix])
    }
}

impl Policy {
    pub(crate) fn new(cfg: &RateLimiterConfig) -> Self {
        let rate = u128::from(cfg.rate_per_s);
        let interval_ns = 1_000_000_000u64.div_ceil(u64::from(cfg.rate_per_s).max(1));
        let max_delay_ns =
            (u128::from(cfg.burst) * u128::from(interval_ns)).min(u128::from(u64::MAX)) as u64;
        let window_ns = u64::from(cfg.window_ms).max(1) * 1_000_000;
        let window_limit =
            ((rate * u128::from(cfg.window_ms)) / 1000).min(u128::from(u64::MAX)) as u64;
        Self {
            algo: cfg.algorithm,
            rate_per_s: cfg.rate_per_s,
            burst: cfg.burst,
            interval_ns,
            max_delay_ns,
            window_ns,
            window_limit,
        }
    }

    pub(crate) fn new_slot(&self) -> Slot {
        Slot {
            bucket: TokenBucket::full(self.burst),
            tat: 0,
            cur_win: 0,
            prev_count: 0,
            cur_count: 0,
        }
    }

    pub(crate) fn leaky_timing_ns(&self) -> (u64, u64) {
        (self.interval_ns, self.max_delay_ns)
    }

    pub(crate) fn decide(&self, now_ns: u64, slot: &mut Slot) -> Decision {
        match self.algo {
            RateAlgorithm::TokenBucket => {
                if slot.bucket.take(now_ns, self.rate_per_s, self.burst) {
                    Decision::Allow
                } else {
                    Decision::Reject
                }
            }
            RateAlgorithm::LeakyBucket => {
                let delay = slot.tat.saturating_sub(now_ns);
                if delay > self.max_delay_ns {
                    Decision::Reject
                } else {
                    slot.tat = now_ns.max(slot.tat).saturating_add(self.interval_ns);
                    if delay == 0 {
                        Decision::Allow
                    } else {
                        Decision::Delay(delay)
                    }
                }
            }
            RateAlgorithm::FixedWindow => {
                let win = now_ns / self.window_ns;
                if slot.cur_win != win {
                    slot.cur_win = win;
                    slot.cur_count = 0;
                }
                if slot.cur_count < self.window_limit {
                    slot.cur_count += 1;
                    Decision::Allow
                } else {
                    Decision::Reject
                }
            }
            RateAlgorithm::SlidingWindow => {
                let win = now_ns / self.window_ns;
                let e = now_ns % self.window_ns;
                if win > slot.cur_win {
                    slot.prev_count = if win == slot.cur_win + 1 {
                        slot.cur_count
                    } else {
                        0
                    };
                    slot.cur_count = 0;
                    slot.cur_win = win;
                }
                let est = u128::from(slot.prev_count) * u128::from(self.window_ns - e)
                    / u128::from(self.window_ns)
                    + u128::from(slot.cur_count);
                if est < u128::from(self.window_limit) {
                    slot.cur_count += 1;
                    Decision::Allow
                } else {
                    Decision::Reject
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::{BackendDown, Dist};

    const MS: u64 = 1_000_000;

    fn cfg(
        algo: RateAlgorithm,
        rate_per_s: u32,
        burst: u32,
        window_ms: u32,
        scope: RateScope,
    ) -> RateLimiterConfig {
        RateLimiterConfig {
            algorithm: algo,
            rate_per_s,
            burst,
            window_ms,
            scope,
            on_backend_down: BackendDown::FailOpen,
            backend_rtt: Dist::Constant { ns: 0 },
            retry_after_ms: None,
            tech: Default::default(),
        }
    }

    #[test]
    fn token_bucket_allows_burst_then_rate() {
        let mut l = Limiter::new(
            &cfg(
                RateAlgorithm::TokenBucket,
                10,
                5,
                1000,
                RateScope::Global {},
            ),
            1,
        );
        let at_zero: Vec<_> = (0..6).map(|_| l.decide(0, 0)).collect();
        assert_eq!(
            at_zero,
            vec![
                Decision::Allow,
                Decision::Allow,
                Decision::Allow,
                Decision::Allow,
                Decision::Allow,
                Decision::Reject,
            ]
        );
        assert_eq!(l.decide(100 * MS, 0), Decision::Allow);
    }

    #[test]
    fn leaky_bucket_delays_up_to_burst() {
        let mut l = Limiter::new(
            &cfg(
                RateAlgorithm::LeakyBucket,
                10,
                2,
                1000,
                RateScope::Global {},
            ),
            1,
        );
        let out: Vec<_> = (0..4).map(|_| l.decide(0, 0)).collect();
        assert_eq!(
            out,
            vec![
                Decision::Allow,
                Decision::Delay(100 * MS),
                Decision::Delay(200 * MS),
                Decision::Reject,
            ]
        );
    }

    #[test]
    fn fixed_window_double_burst_at_boundary() {
        let mut l = Limiter::new(
            &cfg(
                RateAlgorithm::FixedWindow,
                10,
                1,
                1000,
                RateScope::Global {},
            ),
            1,
        );
        for _ in 0..10 {
            assert_eq!(l.decide(999 * MS, 0), Decision::Allow);
        }
        assert_eq!(l.decide(999 * MS, 0), Decision::Reject);
        for _ in 0..10 {
            assert_eq!(l.decide(1000 * MS, 0), Decision::Allow);
        }
        assert_eq!(l.decide(1000 * MS, 0), Decision::Reject);
    }

    #[test]
    fn sliding_window_caps_the_boundary_burst() {
        let mut l = Limiter::new(
            &cfg(
                RateAlgorithm::SlidingWindow,
                10,
                1,
                1000,
                RateScope::Global {},
            ),
            1,
        );
        for _ in 0..10 {
            assert_eq!(l.decide(999 * MS, 0), Decision::Allow);
        }
        assert_eq!(l.decide(1000 * MS, 0), Decision::Reject);
        for _ in 0..5 {
            assert_eq!(l.decide(1500 * MS, 0), Decision::Allow);
        }
        assert_eq!(l.decide(1500 * MS, 0), Decision::Reject);
    }

    #[test]
    fn per_instance_limits_multiply() {
        let mut l = Limiter::new(
            &cfg(
                RateAlgorithm::TokenBucket,
                10,
                5,
                1000,
                RateScope::PerInstance { instances: 3 },
            ),
            1,
        );
        let allowed = (0..100)
            .filter(|_| l.decide(0, 0) == Decision::Allow)
            .count();
        assert_eq!(allowed, 15);
    }

    #[test]
    fn per_client_keys_are_independent() {
        let mut l = Limiter::new(
            &cfg(
                RateAlgorithm::TokenBucket,
                1,
                1,
                1000,
                RateScope::PerClient {},
            ),
            2,
        );
        assert_eq!(l.decide(0, 0), Decision::Allow);
        assert_eq!(l.decide(0, 0), Decision::Reject);
        assert_eq!(l.decide(0, 1), Decision::Allow);
        assert_eq!(l.decide(0, 1), Decision::Reject);
    }

    #[test]
    fn huge_elapsed_does_not_overflow() {
        let mut l = Limiter::new(
            &cfg(
                RateAlgorithm::TokenBucket,
                1_000_000,
                10,
                1000,
                RateScope::Global {},
            ),
            1,
        );
        assert_eq!(l.decide(0, 0), Decision::Allow);
        assert_eq!(l.decide(u64::MAX / 2, 0), Decision::Allow);
    }
}
