//! Bot account sends on the real plan's fixed schedule, and their per-account retries.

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
    gap: Delays,
    pending: BTreeMap<usize, Pending>,
    waiting: BTreeMap<(usize, u32), Vec<WaitingRetry>>,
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
            gap: delays(gap, dt_s),
            pending: BTreeMap::new(),
            waiting: BTreeMap::new(),
            checkout: BTreeMap::new(),
            room_departures: None,
            horizon,
        }
    }

    pub(super) fn sends(&mut self, k: usize) -> Vec<BotVisit> {
        for (mut visit, outcome) in self.checkout.remove(&k).unwrap_or_default() {
            visit.reset_checkout |= matches!(outcome, Some(Outcome::Error | Outcome::NotStarted));
            self.after(k, outcome, [visit]);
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
            let visit = BotVisit {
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
            };
            // as real.rs `append_bot_plans`: the next account sends one gap after this send
            self.rotate(visit, k + gap);
            retries.push(visit);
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
        // as the exact model's `next_try`: an account re-sends only an error or a timeout; any
        // other reply (blocked, sold out, not selected too) ends it
        let advance = !matches!(
            outcome,
            Some(Outcome::Error | Outcome::NotStarted | Outcome::Throttled { .. }) | None
        );
        let floor = self.retry_floor(outcome);
        // as the exact model's bot notice: one shot that leaves its account's own sends alone
        // shortcut: a notice is never retried, where a real lottery poll that errors is; retry it
        // if notice errors matter
        for visit in visits
            .into_iter()
            .filter(|v| !v.timed_out && v.issued_share.is_none())
        {
            self.remove_waiter(visit);
            let attempt = visit.attempt + 1;
            let finished = advance || attempt >= self.max_tries;
            if finished && outcome != Some(Outcome::Entered) {
                self.finish_room_visit(visit);
            }
            if !finished {
                let at = k.saturating_add(retry_wait(visit.gap, floor));
                self.queue_retry(BotVisit { attempt, ..visit }, at);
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

    fn retry_floor(&self, outcome: Option<Outcome>) -> usize {
        match outcome {
            Some(Outcome::Throttled { retry_after_ms }) => {
                (u64::from(retry_after_ms) * 1_000_000).div_ceil(seconds_to_ns(self.dt_s)) as usize
            }
            _ => 0,
        }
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

/// A 429's Retry-After replaces the backoff, as the loadgen's buyer.
fn retry_wait(gap: usize, retry_after: usize) -> usize {
    if retry_after > 0 { retry_after } else { gap }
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
