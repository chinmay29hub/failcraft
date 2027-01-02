/// Virtual time in integer nanoseconds.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct SimTime(pub u64);

impl SimTime {
    pub const ZERO: SimTime = SimTime(0);

    pub fn from_millis(ms: u64) -> SimTime {
        SimTime(ms.saturating_mul(1_000_000))
    }

    pub fn add_ns(self, ns: u64) -> SimTime {
        SimTime(self.0.saturating_add(ns))
    }

    pub fn as_ns(self) -> u64 {
        self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sim_time_saturates() {
        assert_eq!(SimTime(u64::MAX - 1).add_ns(10), SimTime(u64::MAX));
    }

    #[test]
    fn from_millis_saturates_at_and_above_u64_max() {
        let max_exact_ms = u64::MAX / 1_000_000;
        let just_below = SimTime::from_millis(max_exact_ms);
        assert_eq!(just_below.as_ns(), max_exact_ms * 1_000_000);
        assert!(just_below.as_ns() < u64::MAX);
        assert_eq!(SimTime::from_millis(max_exact_ms + 1), SimTime(u64::MAX));
        assert_eq!(SimTime::from_millis(u64::MAX), SimTime(u64::MAX));
    }
}
