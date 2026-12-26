//! Bot account sends driven by the attempt's outcome.

use std::collections::BTreeMap;
use std::ops::Range;

use failcraft_engine_flow::dist::{PROBES, probe_u, quantile_s};
use failcraft_schema::BotsSpec;

use super::{ArrivalLaw, BACKOFF, Delays, delays, seconds_to_ns};
use crate::entities::Outcome;

#[derive(Clone, Copy, Debug)]
pub(in crate::flow) struct BotVisit {
    pub origin: usize,
    pub from: f64,
    pub to: f64,
    /// Original range for this account and gap probe, before any edge splits.
    pub cohort_from: f64,
    pub cohort_to: f64,
    pub account: u32,
    pub attempt: u32,
    pub timed_out: bool,
    /// The last checkout response released this account's idempotency claim.
    pub reset_checkout: bool,
    pub tarpitted: bool,
    pub issued_share: Option<f64>,
    /// Keep a gap probe with its cohort as accounts rotate.
    pub gap: usize,
}

impl BotVisit {
    pub fn slice(self, start: f64, share: f64) -> Option<Self> {
        let width = self.to - self.from;
        let from = self.from + width * start;
        let to = (self.from + width * (start + share)).min(self.to);
        let piece = Self { from, to, ..self };
        (to > from && piece.mass() >= super::MIN_VISIT_MASS).then_some(piece)
    }

    /// Same cohort and state; only the buyer range may differ.
    fn key(&self) -> impl Ord + use<> {
        (
            self.origin,
            self.account,
            self.attempt,
            self.gap,
            self.timed_out,
            self.reset_checkout,
            self.tarpitted,
            self.cohort_from.to_bits(),
            self.cohort_to.to_bits(),
            self.issued_share.map(f64::to_bits),
        )
    }

    /// Joins touching ranges of one cohort, as `DrawVisit::coalesce`: proportional splits leave
    /// one fragment per slice, and without joining they multiply per retry. Mass is unchanged.
    pub(in crate::flow) fn coalesce_cohorts(visits: &mut Vec<Self>) {
        if visits.len() <= super::COALESCE_MIN {
            return;
        }
        visits.sort_by(|a, b| a.key().cmp(&b.key()).then(a.from.total_cmp(&b.from)));
        visits.dedup_by(|next, last| {
            let touches = last.key() == next.key()
                && (next.from - last.to).abs() <= 1e-12 * last.to.abs().max(1.0);
            if touches {
                last.to = last.to.max(next.to);
            }
            touches
        });
    }

    pub fn clip(self, start: f64, end: f64) -> Option<Self> {
        let from = self.from.max(start);
        let to = self.to.min(end);
        (to > from).then_some(Self { from, to, ..self })
    }

    pub fn mass(self) -> f64 {
        (self.to - self.from) * self.issued_share.unwrap_or(1.0)
    }
}

pub(super) struct BotDemand {
    law: ArrivalLaw,
    dt_s: f64,
    accounts: u32,
    max_tries: u32,
    adapt: bool,
    gap: Delays,
    pending: BTreeMap<usize, Pending>,
    waiting: BTreeMap<(usize, u32), Vec<WaitingRetry>>,
    resolved: BTreeMap<(usize, u32), Vec<Range<f64>>>,
    checkout: BTreeMap<usize, Vec<(BotVisit, Option<Outcome>)>>,
    pub(super) room_departures: Option<Vec<BotVisit>>,
    horizon: usize,
}

#[derive(Clone, Copy)]
struct WaitingRetry {
    visit: BotVisit,
    due: usize,
}

#[derive(Default)]
struct Pending {
    /// Fresh account mass, by account ordinal and gap probe.
    first: BTreeMap<(u32, usize), f64>,
    retries: Vec<BotVisit>,
}

impl BotDemand {
    pub(super) fn new(cfg: &BotsSpec, dt_s: f64, horizon: usize) -> Self {
        let gap: [f64; PROBES] = std::array::from_fn(|j| quantile_s(&cfg.gap, probe_u(BACKOFF, j)));
        Self {
            law: ArrivalLaw {
                arrival: cfg.arrival.clone(),
                n: u64::from(cfg.count),
            },
            dt_s,
            accounts: cfg.accounts_per_bot,
            max_tries: cfg.attempts_per_account,
            adapt: cfg.adapt,
            gap: delays(gap, dt_s),
            pending: BTreeMap::new(),
            waiting: BTreeMap::new(),
            resolved: BTreeMap::new(),
            checkout: BTreeMap::new(),
            room_departures: None,
            horizon,
        }
    }

    pub(super) fn sends(&mut self, k: usize) -> Vec<BotVisit> {
        for (mut visit, outcome) in self.checkout.remove(&k).unwrap_or_default() {
            if visit.issued_share.is_some() {
                self.resolve_checkout(k, visit, outcome);
            } else {
                visit.reset_checkout |=
                    matches!(outcome, Some(Outcome::Error | Outcome::NotStarted));
                self.after(k, outcome, [visit]);
            }
        }
        let now = k as f64 * self.dt_s;
        let arrivals = (self.law.cdf(now + self.dt_s) - self.law.cdf(now)) * self.law.n as f64;
        let Pending {
            mut first,
            mut retries,
        } = self.pending.remove(&k).unwrap_or_default();
        if arrivals > 0.0 {
            for &(gap, share) in &self.gap {
                *first.entry((0, gap)).or_default() += arrivals * share;
            }
        }
        retries = retries
            .into_iter()
            .flat_map(|visit| {
                self.waiting
                    .get(&account_key(visit))
                    .into_iter()
                    .flatten()
                    .filter(move |w| w.due == k && w.visit.attempt == visit.attempt)
                    .filter_map(move |w| overlap(visit, w.visit))
            })
            .collect();
        if retries.len() > 1 {
            coalesce(&mut retries);
        }
        let mut previous = None;
        let mut from = 0.0;
        for ((account, gap), mass) in first {
            if previous != Some(account) {
                from = 0.0;
                previous = Some(account);
            }
            let to = from + mass;
            retries.push(BotVisit {
                origin: k,
                from,
                to,
                cohort_from: from,
                cohort_to: to,
                account,
                attempt: 0,
                timed_out: false,
                reset_checkout: false,
                tarpitted: false,
                issued_share: None,
                gap,
            });
            from = to;
        }
        retries
    }

    pub(super) fn after(
        &mut self,
        k: usize,
        outcome: Option<Outcome>,
        visits: impl IntoIterator<Item = BotVisit>,
    ) {
        let advance = match outcome {
            Some(Outcome::NotSelected | Outcome::SoldOut) => {
                for visit in visits
                    .into_iter()
                    .filter(|v| !v.timed_out && v.issued_share.is_none())
                {
                    self.remove_waiter(visit);
                    self.finish_room_visit(visit);
                }
                return;
            }
            Some(Outcome::Error | Outcome::NotStarted | Outcome::Throttled { .. }) | None => false,
            Some(Outcome::Blocked) => self.adapt,
            Some(_) => true,
        };
        let floor = self.retry_floor(outcome);
        for visit in visits.into_iter().filter(|v| !v.timed_out) {
            if visit.issued_share.is_some() {
                self.schedule_checkout(k, 0.0, visit, outcome);
                continue;
            }
            for visit in self.unresolved(visit) {
                self.remove_waiter(visit);
                let attempt = visit.attempt + 1;
                let finished = advance || attempt >= self.max_tries;
                if finished && outcome != Some(Outcome::Entered) {
                    self.finish_room_visit(visit);
                }
                let at = k.saturating_add(visit.gap.max(floor));
                if at >= self.horizon {
                    continue;
                }
                if finished {
                    self.rotate(visit, at);
                } else {
                    self.queue_retry(BotVisit { attempt, ..visit }, at);
                }
            }
        }
    }

    fn finish_room_visit(&mut self, visit: BotVisit) {
        if let Some(closed) = &mut self.room_departures {
            closed.push(visit);
        }
    }

    pub(super) fn can_retry(&self, visit: BotVisit) -> bool {
        visit.attempt + 1 < self.max_tries
    }

    pub(super) fn awaiting_checkout(&self, visit: BotVisit) -> bool {
        self.waiting
            .get(&account_key(visit))
            .is_some_and(|waiters| waiters.iter().any(|w| overlap(w.visit, visit).is_some()))
    }

    pub(super) fn schedule_checkout(
        &mut self,
        k: usize,
        latency_s: f64,
        visit: BotVisit,
        outcome: Option<Outcome>,
    ) {
        let delay = seconds_to_ns(latency_s).div_ceil(seconds_to_ns(self.dt_s)) as usize;
        let at = k.saturating_add(delay.max(1));
        if at < self.horizon {
            self.checkout.entry(at).or_default().push((visit, outcome));
        }
    }

    fn resolve_checkout(&mut self, k: usize, visit: BotVisit, outcome: Option<Outcome>) {
        let stop = matches!(outcome, Some(Outcome::SoldOut | Outcome::NotSelected));
        let advance = (self.adapt && matches!(outcome, Some(Outcome::Blocked)))
            || matches!(
                outcome,
                Some(
                    Outcome::Ok
                        | Outcome::Pending
                        | Outcome::LimitExceeded
                        | Outcome::PaymentFailed
                )
            );
        let floor = self.retry_floor(outcome);
        let Some(waiters) = self.waiting.get(&account_key(visit)) else {
            return;
        };
        let overlaps: Vec<_> = waiters
            .iter()
            .filter_map(|w| Some((overlap(visit, w.visit)?, w.due, w.visit.attempt)))
            .collect();
        for (part, due, attempt) in overlaps {
            if !advance && !stop && due >= k {
                continue;
            }
            self.remove_waiter(part);
            if stop || advance || attempt + 1 >= self.max_tries {
                self.resolved
                    .entry(account_key(part))
                    .or_default()
                    .push(part.from..part.to);
            }
            let after_result = k.saturating_add(part.gap.max(floor));
            if !stop && (advance || attempt + 1 >= self.max_tries) {
                // A scheduled send wakes the current account, even if the notice has rotated it.
                let at = if due >= k {
                    due.min(after_result)
                } else {
                    after_result
                };
                self.rotate(part, at);
            } else if !stop {
                self.queue_retry(
                    BotVisit {
                        attempt: attempt + 1,
                        issued_share: None,
                        ..part
                    },
                    after_result,
                );
            }
        }
    }

    fn retry_floor(&self, outcome: Option<Outcome>) -> usize {
        match outcome {
            Some(Outcome::Throttled { retry_after_ms }) => {
                (u64::from(retry_after_ms) * 1_000_000).div_ceil(seconds_to_ns(self.dt_s)) as usize
            }
            _ => 0,
        }
    }

    fn unresolved(&self, visit: BotVisit) -> Vec<BotVisit> {
        let mut parts = vec![visit];
        if let Some(ranges) = self.resolved.get(&account_key(visit)) {
            for range in ranges {
                parts = parts
                    .into_iter()
                    .flat_map(|part| subtract(part, range))
                    .collect();
            }
        }
        parts
    }

    fn remove_waiter(&mut self, visit: BotVisit) {
        let key = account_key(visit);
        if let Some(waiters) = self.waiting.get_mut(&key) {
            *waiters = std::mem::take(waiters)
                .into_iter()
                .flat_map(|w| {
                    subtract(w.visit, &(visit.from..visit.to))
                        .map(move |visit| WaitingRetry { visit, ..w })
                })
                .collect();
            if waiters.is_empty() {
                self.waiting.remove(&key);
            }
        }
    }

    fn rotate(&mut self, visit: BotVisit, at: usize) {
        let account = visit.account + 1;
        if account < self.accounts && at < self.horizon {
            // Rotation starts a distinct identity. Combine accounts before assigning ranges.
            let first = &mut self.pending.entry(at).or_default().first;
            *first.entry((account, visit.gap)).or_default() += visit.mass();
        }
    }

    fn queue_retry(&mut self, visit: BotVisit, at: usize) {
        if at < self.horizon {
            self.pending.entry(at).or_default().retries.push(visit);
            self.waiting
                .entry(account_key(visit))
                .or_default()
                .push(WaitingRetry { visit, due: at });
        }
    }
}

fn account_key(visit: BotVisit) -> (usize, u32) {
    (visit.origin, visit.account)
}

fn overlap(a: BotVisit, b: BotVisit) -> Option<BotVisit> {
    let from = a.from.max(b.from);
    let to = a.to.min(b.to);
    (from < to).then_some(BotVisit { from, to, ..a })
}

fn subtract(visit: BotVisit, range: &Range<f64>) -> impl Iterator<Item = BotVisit> + use<> {
    [
        BotVisit {
            to: visit.to.min(range.start),
            ..visit
        },
        BotVisit {
            from: visit.from.max(range.end),
            ..visit
        },
    ]
    .into_iter()
    .filter(|v| v.from < v.to)
}

fn coalesce(visits: &mut Vec<BotVisit>) {
    let key = |v: &BotVisit| {
        (
            v.origin,
            v.account,
            v.attempt,
            v.gap,
            v.tarpitted,
            v.reset_checkout,
        )
    };
    visits.sort_unstable_by(|a, b| key(a).cmp(&key(b)).then(a.from.total_cmp(&b.from)));
    let mut end = 1;
    for i in 1..visits.len() {
        let visit = visits[i];
        let previous = &mut visits[end - 1];
        if key(previous) == key(&visit) && previous.to >= visit.from {
            previous.to = previous.to.max(visit.to);
        } else {
            visits[end] = visit;
            end += 1;
        }
    }
    visits.truncate(end);
}
