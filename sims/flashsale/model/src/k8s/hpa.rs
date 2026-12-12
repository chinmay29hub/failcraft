//! K9/K15: Kubernetes HorizontalPodAutoscaler pure maths (replica_calculator + stabilizer).

use std::collections::VecDeque;

pub(crate) const SYNC_NS: u64 = 15_000_000_000;
pub(crate) const TOLERANCE: f64 = 0.1;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum PodSample {
    Metric { usage: u64, request: u64 },
    Missing { request: u64 },
    Unready { request: u64 },
}

pub(crate) fn recommend(current: u32, target_pct: u32, pods: &[PodSample]) -> u32 {
    if current == 0 || target_pct == 0 {
        return current;
    }
    let mut m_count = 0usize;
    let mut sum_u = 0u64;
    let mut sum_r = 0u64;
    let mut missing = Vec::new();
    let mut unready = Vec::new();
    for &p in pods {
        match p {
            PodSample::Metric { usage, request } => {
                m_count += 1;
                sum_u = sum_u.saturating_add(usage);
                sum_r = sum_r.saturating_add(request);
            }
            PodSample::Missing { request } => missing.push(request),
            PodSample::Unready { request } => unready.push(request),
        }
    }
    if m_count == 0 || sum_r == 0 {
        return current;
    }
    let ratio = (sum_u as f64 * 100.0) / (sum_r as f64 * f64::from(target_pct));
    if missing.is_empty() && unready.is_empty() {
        if (ratio - 1.0).abs() <= TOLERANCE {
            return current;
        }
        return libm::ceil(ratio * m_count as f64) as u32;
    }
    let mut tot_u100 = sum_u as f64 * 100.0;
    let mut tot_r = sum_r as f64;
    let mut count = m_count;
    for r in missing {
        tot_r += r as f64;
        if ratio < 1.0 {
            tot_u100 += r as f64 * f64::from(target_pct);
        }
        count += 1;
    }
    if ratio > 1.0 {
        for r in unready {
            tot_r += r as f64;
            count += 1;
        }
    }
    if tot_r == 0.0 {
        return current;
    }
    let new = tot_u100 / (tot_r * f64::from(target_pct));
    if (new - 1.0).abs() <= TOLERANCE || (ratio < 1.0 && new > 1.0) || (ratio > 1.0 && new < 1.0) {
        return current;
    }
    let r = libm::ceil(new * count as f64) as u32;
    if (new < 1.0 && r > current) || (new > 1.0 && r < current) {
        return current;
    }
    r
}

#[allow(dead_code)] // Used by the queue-lag controller in Task 11.
pub(crate) fn recommend_average(current: u32, total: u64, target_avg: u64) -> u32 {
    if current == 0 || target_avg == 0 {
        return current;
    }
    let ratio = (total as f64 / f64::from(current)) / target_avg as f64;
    if (ratio - 1.0).abs() <= TOLERANCE {
        return current;
    }
    libm::ceil(total as f64 / target_avg as f64) as u32
}

pub(crate) struct Stabilizer {
    recs: VecDeque<(u64, u32)>,
}

impl Stabilizer {
    pub fn new() -> Self {
        Stabilizer {
            recs: VecDeque::new(),
        }
    }

    pub fn push_and_stabilize(
        &mut self,
        now: u64,
        rec: u32,
        current: u32,
        down_window_ns: u64,
    ) -> u32 {
        let cutoff = now.saturating_sub(down_window_ns);
        while self.recs.front().is_some_and(|&(t, _)| t <= cutoff) {
            self.recs.pop_front();
        }
        self.recs.push_back((now, rec));
        if rec >= current {
            rec
        } else {
            self.recs
                .iter()
                .map(|&(_, r)| r)
                .max()
                .unwrap_or(rec)
                .min(current)
        }
    }
}

pub(crate) fn rate_limit(current: u32, desired: u32) -> u32 {
    if desired <= current {
        desired
    } else {
        let cap = (u64::from(current) * 2).max(u64::from(current) + 4);
        u64::from(desired).min(cap) as u32
    }
}

pub(crate) fn decide(
    current: u32,
    rec: u32,
    stab: &mut Stabilizer,
    now: u64,
    window_ns: u64,
    min: u32,
    max: u32,
) -> u32 {
    let stabilized = stab.push_and_stabilize(now, rec, current, window_ns);
    let limited = rate_limit(current, stabilized);
    limited.clamp(min, max)
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: u64 = 1_000_000_000;

    fn m(u: u64, r: u64) -> PodSample {
        PodSample::Metric {
            usage: u,
            request: r,
        }
    }

    #[test]
    fn within_tolerance_keeps_current() {
        assert_eq!(recommend(10, 100, &[m(109, 100); 10]), 10);
        assert_eq!(recommend(10, 100, &[m(91, 100); 10]), 10);
    }

    #[test]
    fn outside_tolerance_scales() {
        assert_eq!(recommend(10, 100, &[m(111, 100); 10]), 12);
        assert_eq!(recommend(4, 70, &[m(210, 100); 4]), 12);
    }

    #[test]
    fn unready_pods_count_zero_on_scale_up() {
        assert_eq!(
            recommend(
                4,
                100,
                &[
                    m(200, 100),
                    m(200, 100),
                    PodSample::Unready { request: 100 },
                    PodSample::Unready { request: 100 }
                ]
            ),
            4
        );
        assert_eq!(
            recommend(
                4,
                100,
                &[
                    m(300, 100),
                    m(300, 100),
                    PodSample::Unready { request: 100 },
                    PodSample::Unready { request: 100 }
                ]
            ),
            6
        );
    }

    #[test]
    fn missing_metrics_count_full_on_scale_down() {
        assert_eq!(
            recommend(
                3,
                100,
                &[m(20, 100), m(20, 100), PodSample::Missing { request: 100 }]
            ),
            2
        );
    }

    #[test]
    fn direction_reversal_keeps_current() {
        assert_eq!(
            recommend(2, 100, &[m(105, 100), PodSample::Missing { request: 100 }]),
            2
        );
    }

    #[test]
    fn scale_up_rate_limit() {
        assert_eq!(rate_limit(4, 12), 8);
        assert_eq!(rate_limit(10, 30), 20);
        assert_eq!(rate_limit(2, 10), 6);
        assert_eq!(rate_limit(10, 3), 3);
    }

    #[test]
    fn scale_down_waits_full_window() {
        let (mut st, w) = (Stabilizer::new(), 300 * S);
        assert_eq!(decide(10, 10, &mut st, 15 * S, w, 1, 20), 10);
        let mut t = 30 * S;
        while t < 315 * S {
            assert_eq!(decide(10, 3, &mut st, t, w, 1, 20), 10, "t={t}");
            t += 15 * S;
        }
        assert_eq!(decide(10, 3, &mut st, 315 * S, w, 1, 20), 3);
    }

    #[test]
    fn old_scale_up_recommendation_only_blocks_scale_down() {
        let mut st = Stabilizer::new();
        let w = 300 * S;
        assert_eq!(decide(2, 20, &mut st, 15 * S, w, 1, 20), 6);
        assert_eq!(decide(6, 1, &mut st, 30 * S, w, 1, 20), 6);
    }

    #[test]
    fn clamps_to_bounds() {
        let mut st = Stabilizer::new();
        assert_eq!(decide(4, 100, &mut st, S, 0, 2, 9), 8);
        assert_eq!(decide(4, 0, &mut st, 2 * S, 0, 2, 9), 2);
    }

    #[test]
    fn average_value_target() {
        assert_eq!(recommend_average(1, 95, 10), 10);
        assert_eq!(recommend_average(10, 105, 10), 10);
        assert_eq!(recommend_average(10, 300, 10), 30);
    }
}
