//! K8: Kubernetes Deployment rolling-update controller maths, plus the Argo Rollouts canary and
//! blue-green traffic schedule.

use failcraft_schema::{CanaryStep, Rollout};

/// Argo Rollouts: `(share of traffic the new version serves, its error rate)` at `t_ms`, or
/// `None` for a plain Deployment rollout.
pub(crate) fn canary_state(r: &Rollout, t_ms: u64) -> Option<(f64, f64)> {
    let (weight, error_rate) = match r {
        Rollout::Canary {
            at_ms,
            steps,
            error_rate,
            abort_at_ms,
        } => {
            let at = u64::from(*at_ms);
            let aborted = abort_at_ms.is_some_and(|a| t_ms >= u64::from(a));
            let w = if t_ms < at || aborted {
                0.0
            } else {
                let (mut cursor, mut w) = (at, 0.0);
                let mut held = None;
                for step in steps {
                    match *step {
                        CanaryStep::SetWeight { weight_pct } => w = f64::from(weight_pct) / 100.0,
                        CanaryStep::Pause { duration_ms: None } => {
                            held = Some(w);
                            break;
                        }
                        CanaryStep::Pause {
                            duration_ms: Some(d),
                        } => {
                            cursor += u64::from(d);
                            if t_ms < cursor {
                                held = Some(w);
                                break;
                            }
                        }
                    }
                }
                // every step done: promoted, the new version is the only one
                held.unwrap_or(1.0)
            };
            (w, *error_rate)
        }
        Rollout::BlueGreen {
            at_ms,
            auto_promotion_ms,
            error_rate,
            abort_at_ms,
        } => {
            let promoted =
                auto_promotion_ms.is_some_and(|d| t_ms >= u64::from(*at_ms) + u64::from(d));
            let aborted = abort_at_ms.is_some_and(|a| t_ms >= u64::from(a));
            (f64::from(u8::from(promoted && !aborted)), *error_rate)
        }
        _ => return None,
    };
    Some((weight, error_rate))
}

/// Argo Rollouts capacity: pods the new version runs on top of the `base` stable ones at `t_ms`.
/// A canary scales its ReplicaSet to its traffic share (`ceil(weight * base)`, stable stays full);
/// a blue-green preview runs a full second set from `at_ms` until promotion or abort. The
/// preview set takes no traffic (see [`is_blue_green`]).
pub(crate) fn surge_pods(r: &Rollout, base: u32, t_ms: u64) -> u32 {
    match r {
        Rollout::Canary { .. } => {
            let w = canary_state(r, t_ms).map_or(0.0, |(w, _)| w);
            // a promoted canary (w = 1) has already replaced the stable set
            if w < 1.0 {
                (w * f64::from(base)).ceil() as u32
            } else {
                0
            }
        }
        Rollout::BlueGreen {
            at_ms,
            auto_promotion_ms,
            abort_at_ms,
            ..
        } => {
            let ended = [
                auto_promotion_ms.map(|d| at_ms.saturating_add(d)),
                *abort_at_ms,
            ]
            .into_iter()
            .flatten()
            .any(|e| t_ms >= u64::from(e));
            if t_ms < u64::from(*at_ms) || ended {
                0
            } else {
                base
            }
        }
        _ => 0,
    }
}

pub(crate) fn is_blue_green(r: &Rollout) -> bool {
    matches!(r, Rollout::BlueGreen { .. })
}

/// Times (ms) at which [`surge_pods`] can change.
pub(crate) fn surge_boundaries(r: &Rollout) -> Vec<u64> {
    let mut v = Vec::new();
    match r {
        Rollout::Canary {
            at_ms,
            steps,
            abort_at_ms,
            ..
        } => {
            let mut t = u64::from(*at_ms);
            v.push(t);
            for s in steps {
                if let CanaryStep::Pause {
                    duration_ms: Some(d),
                } = s
                {
                    t += u64::from(*d);
                    v.push(t);
                }
            }
            v.extend(abort_at_ms.map(u64::from));
        }
        Rollout::BlueGreen {
            at_ms,
            auto_promotion_ms,
            abort_at_ms,
            ..
        } => {
            let at = u64::from(*at_ms);
            v.push(at);
            v.extend(auto_promotion_ms.map(|d| at + u64::from(d)));
            v.extend(abort_at_ms.map(u64::from));
        }
        _ => {}
    }
    v.sort_unstable();
    v.dedup();
    v
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RsCounts {
    pub old: u32,
    pub old_ready: u32,
    pub new: u32,
    pub new_ready: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Step {
    pub create_new: u32,
    pub delete_old_unready: u32,
    pub delete_old_ready: u32,
    pub done: bool,
}

pub(crate) fn bounds(desired: u32, surge_pct: u32, unavail_pct: u32) -> (u32, u32) {
    let surge = (desired * surge_pct).div_ceil(100);
    let mut unavail = (desired * unavail_pct) / 100;
    if surge == 0 && unavail == 0 && desired > 0 {
        unavail = 1;
    }
    (desired + surge, desired.saturating_sub(unavail))
}

pub(crate) fn reconcile(desired: u32, surge_pct: u32, unavail_pct: u32, c: RsCounts) -> Step {
    if c.new_ready == desired && c.old == 0 {
        return Step {
            create_new: 0,
            delete_old_unready: 0,
            delete_old_ready: 0,
            done: true,
        };
    }
    let (max_total, min_avail) = bounds(desired, surge_pct, unavail_pct);
    let total = c.old + c.new;
    let create_new = max_total
        .saturating_sub(total)
        .min(desired.saturating_sub(c.new));
    let unavail_new = c.new.saturating_sub(c.new_ready);
    let max_down = total.saturating_sub(min_avail).saturating_sub(unavail_new);
    let old_unready = c.old.saturating_sub(c.old_ready);
    let delete_old_unready = max_down.min(old_unready);
    let rem_down = max_down - delete_old_unready;
    let ready_surplus = (c.old_ready + c.new_ready).saturating_sub(min_avail);
    let delete_old_ready = rem_down.min(c.old_ready).min(ready_surplus);
    Step {
        create_new,
        delete_old_unready,
        delete_old_ready,
        done: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canary_schedule() {
        use CanaryStep::{Pause, SetWeight};
        let c = Rollout::Canary {
            at_ms: 1000,
            steps: vec![
                SetWeight { weight_pct: 20 },
                Pause {
                    duration_ms: Some(1000),
                },
                SetWeight { weight_pct: 50 },
                Pause {
                    duration_ms: Some(1000),
                },
            ],
            error_rate: 0.5,
            abort_at_ms: Some(5000),
        };
        let w = |t| canary_state(&c, t).unwrap().0;
        assert_eq!((w(999), w(1000), w(1999)), (0.0, 0.2, 0.2));
        assert_eq!((w(2000), w(2999), w(3000), w(4999)), (0.5, 0.5, 1.0, 1.0));
        assert_eq!(w(5000), 0.0);
        let held = Rollout::Canary {
            at_ms: 0,
            steps: vec![SetWeight { weight_pct: 10 }, Pause { duration_ms: None }],
            error_rate: 0.0,
            abort_at_ms: None,
        };
        assert_eq!(canary_state(&held, 1_000_000).unwrap().0, 0.1);
        let bg = Rollout::BlueGreen {
            at_ms: 1000,
            auto_promotion_ms: Some(500),
            error_rate: 1.0,
            abort_at_ms: Some(3000),
        };
        let b = |t| canary_state(&bg, t).unwrap().0;
        assert_eq!((b(1499), b(1500), b(2999), b(3000)), (0.0, 1.0, 1.0, 0.0));
        assert!(canary_state(&Rollout::None {}, 0).is_none());
    }

    #[test]
    fn surge_capacity() {
        use CanaryStep::{Pause, SetWeight};
        let c = Rollout::Canary {
            at_ms: 1000,
            steps: vec![
                SetWeight { weight_pct: 25 },
                Pause {
                    duration_ms: Some(1000),
                },
            ],
            error_rate: 0.0,
            abort_at_ms: None,
        };
        let s = |t| surge_pods(&c, 10, t);
        assert_eq!((s(999), s(1000), s(1999), s(2000)), (0, 3, 3, 0));
        assert_eq!(surge_boundaries(&c), vec![1000, 2000]);
        let bg = Rollout::BlueGreen {
            at_ms: 1000,
            auto_promotion_ms: Some(500),
            error_rate: 0.0,
            abort_at_ms: None,
        };
        let b = |t| surge_pods(&bg, 4, t);
        assert_eq!((b(999), b(1000), b(1499), b(1500)), (0, 4, 4, 0));
        assert_eq!(surge_boundaries(&bg), vec![1000, 1500]);
        assert_eq!(surge_pods(&Rollout::None {}, 4, 0), 0);
    }

    #[test]
    fn surge_and_unavailable_rounding() {
        assert_eq!(bounds(4, 25, 25), (5, 3));
        assert_eq!(bounds(10, 25, 25), (13, 8));
        assert_eq!(bounds(1, 25, 25), (2, 1));
        assert_eq!(bounds(3, 0, 10), (3, 2));
    }

    #[test]
    fn rolling_update_walkthrough_d4() {
        let r = |c| reconcile(4, 25, 25, c);
        assert_eq!(
            r(RsCounts {
                old: 4,
                old_ready: 4,
                new: 0,
                new_ready: 0
            }),
            Step {
                create_new: 1,
                delete_old_unready: 0,
                delete_old_ready: 1,
                done: false
            }
        );
        assert_eq!(
            r(RsCounts {
                old: 3,
                old_ready: 3,
                new: 1,
                new_ready: 1
            }),
            Step {
                create_new: 1,
                delete_old_unready: 0,
                delete_old_ready: 1,
                done: false
            }
        );
        assert_eq!(
            r(RsCounts {
                old: 1,
                old_ready: 1,
                new: 3,
                new_ready: 3
            }),
            Step {
                create_new: 1,
                delete_old_unready: 0,
                delete_old_ready: 1,
                done: false
            }
        );
        assert!(
            r(RsCounts {
                old: 0,
                old_ready: 0,
                new: 4,
                new_ready: 4
            })
            .done
        );
    }

    #[test]
    fn shrinking_rollout_drops_to_min_available() {
        assert_eq!(
            reconcile(
                4,
                25,
                25,
                RsCounts {
                    old: 6,
                    old_ready: 6,
                    new: 0,
                    new_ready: 0
                }
            ),
            Step {
                create_new: 0,
                delete_old_unready: 0,
                delete_old_ready: 3,
                done: false
            }
        );
    }

    #[test]
    fn unready_old_pods_go_first() {
        assert_eq!(
            reconcile(
                4,
                25,
                25,
                RsCounts {
                    old: 4,
                    old_ready: 2,
                    new: 0,
                    new_ready: 0
                }
            ),
            Step {
                create_new: 1,
                delete_old_unready: 1,
                delete_old_ready: 0,
                done: false
            }
        );
    }
}
