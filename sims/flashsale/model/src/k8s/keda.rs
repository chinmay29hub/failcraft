//! K15: queue-driven activation and the external-metric replica cap.

pub(crate) fn activation(
    replicas: u32,
    lag: u64,
    threshold: u64,
    idle_since_ns: Option<u64>,
    now: u64,
    cooldown_ns: u64,
    min: u32,
) -> Option<u32> {
    if replicas == 0 && lag > threshold {
        Some(1)
    } else if replicas > 0
        && min == 0
        && lag == 0
        && idle_since_ns.is_some_and(|since| now.saturating_sub(since) >= cooldown_ns)
    {
        Some(0)
    } else {
        None
    }
}

pub(crate) fn cap(max: u32, partitions: u32, allow_idle: bool) -> u32 {
    if allow_idle { max } else { max.min(partitions) }
}

#[cfg(test)]
mod tests {
    use super::{activation, cap};

    #[test]
    fn kafka_partition_cap_can_be_disabled() {
        assert_eq!(cap(40, 12, false), 12);
        assert_eq!(cap(40, 12, true), 40);
    }

    #[test]
    fn wakes_above_threshold_and_waits_for_full_cooldown() {
        assert_eq!(activation(0, 1, 0, None, 10, 300, 0), Some(1));
        assert_eq!(activation(0, 1, 1, None, 10, 300, 0), None);
        assert_eq!(activation(3, 0, 0, Some(10), 310, 300, 0), Some(0));
        assert_eq!(activation(3, 0, 0, Some(10), 309, 300, 0), None);
        assert_eq!(activation(3, 0, 0, Some(10), 310, 300, 1), None);
    }
}
