//! K8: Kubernetes Deployment rolling-update controller maths.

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
