//! Primary attempt ownership for lottery winners whose attempts overlap the notice.

use std::collections::{BTreeMap, BTreeSet};

use super::{AttemptClock, DrawVisit, MAX_TRIES, Sends};

/// A primary attempt over `from..to`; only the attempt order is ever read back.
#[derive(Clone, Copy)]
struct Primary {
    to: f64,
    attempt: (usize, usize),
}

/// Disjoint primaries keyed by `from` bits (buyer ranges are non-negative, so bit order is
/// numeric order); a map keeps a split O(log n) instead of shifting a long sorted Vec.
/// Touching primaries of one attempt are kept merged.
type Active = BTreeMap<u64, Primary>;

#[derive(Default)]
pub(super) struct DrawRetries {
    overlapping: BTreeSet<usize>,
    active: BTreeMap<usize, Active>,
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
                self.active.get(&reply.visit.origin),
                |part, active| {
                    if active.is_some_and(|active| active > attempt(part)) {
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
            partition(retry.visit, Some(&*active), |mut part, current| {
                // A retry already on the timer still sends after a notice, using the
                // current primary's try count. A simultaneous retry can advance it again.
                let previous_try = current
                    .filter(|current| *current > attempt(part))
                    .map_or(part.try_ix, |(_, try_ix)| try_ix);
                part.try_ix = (previous_try + 1).min(MAX_TRIES - 1);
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

/// Key of the first primary whose `to` is past `from`.
fn first_key(ranges: &Active, from: f64) -> u64 {
    match ranges.range(..=from.to_bits()).next_back() {
        Some((&key, primary)) if primary.to > from => key,
        _ => from.to_bits(),
    }
}

fn partition(
    mut visit: DrawVisit,
    ranges: Option<&Active>,
    mut part: impl FnMut(DrawVisit, Option<(usize, usize)>),
) {
    let from = visit.from;
    for (&key, &range) in ranges
        .into_iter()
        .flat_map(|r| r.range(first_key(r, from)..))
    {
        let range_from = f64::from_bits(key);
        if range_from >= visit.to {
            break;
        }
        if visit.from < range_from {
            part(
                DrawVisit {
                    to: range_from,
                    ..visit
                },
                None,
            );
            visit.from = range_from;
        }
        part(
            DrawVisit {
                to: visit.to.min(range.to),
                ..visit
            },
            Some(range.attempt),
        );
        visit.from = range.to;
        if visit.from >= visit.to {
            return;
        }
    }
    part(visit, None);
}

fn set_primary(active: &mut Active, visit: DrawVisit) {
    let keys: Vec<u64> = active
        .range(first_key(active, visit.from)..)
        .take_while(|(key, _)| f64::from_bits(**key) < visit.to)
        .map(|(&key, _)| key)
        .collect();
    let first = keys.first().map(|key| (f64::from_bits(*key), active[key]));
    let last = keys.last().map(|key| active[key]);
    for key in keys {
        active.remove(&key);
    }
    let (mut from, mut to) = (visit.from, visit.to);
    let new = attempt(visit);
    if let Some((first_from, first)) = first
        && first_from < visit.from
    {
        if first.attempt == new {
            from = first_from;
        } else {
            active.insert(
                first_from.to_bits(),
                Primary {
                    to: visit.from,
                    ..first
                },
            );
        }
    }
    if let Some(last) = last
        && last.to > visit.to
    {
        if last.attempt == new {
            to = last.to;
        } else {
            active.insert(visit.to.to_bits(), last);
        }
    }
    // Join a touching predecessor and successor of the same attempt.
    if let Some((&key, &prev)) = active.range(..from.to_bits()).next_back()
        && prev.to == from
        && prev.attempt == new
    {
        active.remove(&key);
        from = f64::from_bits(key);
    }
    if let Some(&next) = active.get(&to.to_bits())
        && next.attempt == new
    {
        active.remove(&to.to_bits());
        to = next.to;
    }
    active.insert(from.to_bits(), Primary { to, attempt: new });
}
