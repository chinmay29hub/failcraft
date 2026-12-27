//! Primary attempt ownership for lottery winners whose attempts overlap the notice.

use std::collections::{BTreeMap, BTreeSet};

use super::{AttemptClock, DrawVisit, MAX_TRIES, Sends};

#[derive(Default)]
pub(super) struct DrawRetries {
    overlapping: BTreeSet<usize>,
    active: BTreeMap<usize, Vec<DrawVisit>>,
    replies: BTreeMap<usize, Vec<Retry>>,
    sends: BTreeMap<usize, Vec<Retry>>,
}

#[derive(Clone, Copy)]
pub(super) struct RetryTiming {
    pub(super) reply_at: usize,
    pub(super) send_at: usize,
    pub(super) age_s: f64,
    pub(super) abandoned: bool,
}

#[derive(Clone, Copy)]
struct Retry {
    visit: DrawVisit,
    clock: AttemptClock,
    timing: RetryTiming,
}

impl DrawRetries {
    pub(super) fn track(&mut self, visits: &[DrawVisit]) {
        self.overlapping.extend(
            visits
                .iter()
                .filter(|visit| visit.try_ix < MAX_TRIES && !visit.timed_out)
                .map(|visit| visit.origin),
        );
    }

    pub(super) fn tracks(&self, visit: &DrawVisit) -> bool {
        visit.issued_share.is_some() && self.overlapping.contains(&visit.origin)
    }

    pub(super) fn notice(&mut self, visits: &[DrawVisit]) {
        for &visit in visits {
            set_primary(self.active.entry(visit.origin).or_default(), visit);
        }
    }

    /// Checkout forecasts when the response arrives. The buyer may switch primaries
    /// before that tick, so only move the predicted retry to the send queue at reply time.
    pub(super) fn forecast(&mut self, visit: DrawVisit, clock: AttemptClock, timing: RetryTiming) {
        self.replies
            .entry(timing.reply_at)
            .or_default()
            .push(Retry {
                visit,
                clock,
                timing,
            });
    }

    pub(super) fn finish_replies(&mut self, k: usize, horizon: usize) -> [f64; 2] {
        let mut retry = 0.0;
        let mut abandoned = 0.0;
        for reply in self.replies.remove(&k).into_iter().flatten() {
            partition(
                reply.visit,
                self.active
                    .get(&reply.visit.origin)
                    .map_or(&[], Vec::as_slice),
                |part, active| {
                    if active.is_some_and(|active| attempt(active) > attempt(part)) {
                        return;
                    }
                    if reply.timing.abandoned {
                        abandoned += part.mass();
                        return;
                    }
                    retry += part.mass();
                    if reply.timing.send_at < horizon {
                        self.sends
                            .entry(reply.timing.send_at)
                            .or_default()
                            .push(Retry {
                                visit: part,
                                ..reply
                            });
                    }
                },
            );
        }
        [retry, abandoned]
    }

    pub(super) fn take_sends(&mut self, k: usize) -> Option<Sends> {
        let due = self.sends.remove(&k)?;
        let mut sends = Sends::default();
        for retry in due {
            let active = self.active.entry(retry.visit.origin).or_default();
            let mut sent = Vec::new();
            partition(retry.visit, active, |mut part, current| {
                // A retry already on the timer still sends after a notice, using the
                // current primary's try count. A simultaneous retry can advance it again.
                let previous = current
                    .filter(|current| attempt(*current) > attempt(part))
                    .unwrap_or(part);
                part.try_ix = (previous.try_ix + 1).min(MAX_TRIES - 1);
                part.sent_tick = k;
                sent.push(part);
            });
            for part in sent {
                set_primary(active, part);
                let mut next = Sends {
                    early: part.early,
                    draw_visits: vec![part],
                    ..Sends::default()
                };
                let a = part.try_ix;
                let mass = part.mass();
                if part.replay {
                    next.replay[a] = mass;
                } else {
                    next.full[a] = mass;
                }
                next.age_s[a] = retry.timing.age_s;
                next.refresh_used[a] = retry.clock.refresh_used;
                next.lottery_share[a] = 1.0;
                next.tarpit_share[a] = f64::from(part.tarpitted);
                sends.merge(next);
            }
        }
        Some(sends)
    }
}

fn attempt(visit: DrawVisit) -> (usize, usize) {
    (visit.sent_tick, visit.try_ix)
}

fn partition(
    mut visit: DrawVisit,
    ranges: &[DrawVisit],
    mut part: impl FnMut(DrawVisit, Option<DrawVisit>),
) {
    let start = ranges.partition_point(|range| range.to <= visit.from);
    for &range in &ranges[start..] {
        if range.from >= visit.to {
            break;
        }
        if visit.from < range.from {
            part(
                DrawVisit {
                    to: range.from,
                    ..visit
                },
                None,
            );
            visit.from = range.from;
        }
        part(
            DrawVisit {
                to: visit.to.min(range.to),
                ..visit
            },
            Some(range),
        );
        visit.from = range.to;
        if visit.from >= visit.to {
            return;
        }
    }
    part(visit, None);
}

fn set_primary(active: &mut Vec<DrawVisit>, visit: DrawVisit) {
    let start = active.partition_point(|range| range.to <= visit.from);
    let end = active.partition_point(|range| range.from < visit.to);
    let prefix = (start < end && active[start].from < visit.from).then(|| DrawVisit {
        to: visit.from,
        ..active[start]
    });
    let suffix = (start < end && active[end - 1].to > visit.to).then(|| DrawVisit {
        from: visit.to,
        ..active[end - 1]
    });
    active.splice(
        start..end,
        [prefix, Some(visit), suffix].into_iter().flatten(),
    );
}
