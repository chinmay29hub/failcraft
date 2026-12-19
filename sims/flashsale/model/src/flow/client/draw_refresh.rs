//! Buyer refresh timers that retain the original request's identity.

use std::collections::BTreeMap;
use std::ops::Range;

use super::{DrawVisit, MAX_TRIES, Sends};

#[derive(Default)]
pub(super) struct DrawRefresh {
    pending: BTreeMap<usize, Vec<DrawVisit>>,
    cohorts: Option<BTreeMap<usize, Cohort>>,
}

#[derive(Default)]
struct Cohort {
    /// Each fired refresh adds one charge to its source range.
    charged: Vec<Range<f64>>,
    /// Disjoint notice ranges in source order, each with its expected winner share.
    notified: Vec<DrawVisit>,
}

impl DrawRefresh {
    pub(super) fn for_draw() -> Self {
        Self {
            cohorts: Some(BTreeMap::new()),
            ..Self::default()
        }
    }

    pub(super) fn notice(&mut self, sends: &mut Sends) {
        let Some(cohorts) = &mut self.cohorts else {
            return;
        };
        let mut spent = 0.0;
        for &visit in &sends.draw_visits {
            let cohort = cohorts.entry(visit.origin).or_default();
            let charges: f64 = cohort
                .charged
                .iter()
                .map(|range| overlap(visit, range.start, range.end))
                .sum();
            spent += charges * visit.issued_share.unwrap_or_default();
            let index = cohort.notified.partition_point(|v| v.from < visit.from);
            cohort.notified.insert(index, visit);
        }
        if sends.full[0] > 0.0 {
            sends.refresh_used[0] = spent / sends.full[0];
        }
    }

    /// Defer tracked resends so a winner notice can invalidate the old primary's timer.
    pub(super) fn schedule(
        &mut self,
        at: usize,
        try_ix: usize,
        visits: &[DrawVisit],
        share: f64,
        ordinary: &mut [f64; 6],
    ) {
        for visit in visits.iter().filter(|v| v.live_try(try_ix)) {
            if let Some(visit) = visit.slice(0.0, share) {
                add_mass(ordinary, visit, -visit.mass());
                self.pending.entry(at).or_default().push(DrawVisit {
                    try_ix: MAX_TRIES,
                    replay: false,
                    ..visit
                });
            }
        }
    }

    pub(super) fn take(&mut self, k: usize, mass: &mut [f64; 6]) -> Vec<DrawVisit> {
        let mut fired = Vec::new();
        for mut visit in self.pending.remove(&k).unwrap_or_default() {
            if visit.issued_share.is_some() || self.cohorts.is_none() {
                add_mass(mass, visit, visit.mass());
                fired.push(visit);
                continue;
            }
            let cohort = self
                .cohorts
                .as_mut()
                .expect("draw accounting enabled")
                .entry(visit.origin)
                .or_default();
            let start = cohort.notified.partition_point(|v| v.to <= visit.from);
            for notice in &cohort.notified[start..] {
                if notice.from >= visit.to {
                    break;
                }
                if visit.from < notice.from {
                    let part = DrawVisit {
                        to: notice.from,
                        ..visit
                    };
                    add_mass(mass, part, part.mass());
                    cohort.charged.push(part.from..part.to);
                    fired.push(part);
                }
                // The non-winners in this slice still use their old primary timer.
                let losers = overlap(visit, notice.from, notice.to)
                    * (1.0 - notice.issued_share.unwrap_or_default());
                add_mass(mass, visit, losers);
                visit.from = visit.from.max(notice.to);
            }
            if visit.to > visit.from {
                add_mass(mass, visit, visit.mass());
                cohort.charged.push(visit.from..visit.to);
                fired.push(visit);
            }
        }
        fired
    }
}

fn overlap(visit: DrawVisit, start: f64, end: f64) -> f64 {
    (visit.to.min(end) - visit.from.max(start)).max(0.0)
}

fn add_mass(sums: &mut [f64; 6], visit: DrawVisit, mass: f64) {
    sums[0] += mass;
    sums[1] += mass * visit.early;
    if visit.issued_share.is_some() {
        sums[4] += mass;
        sums[5] += mass * f64::from(visit.tarpitted);
    }
}
