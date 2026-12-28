//! The buyers box as flows (F5): first sends from the arrival law, double clicks, retries
//! after errors and client timeouts, and the early/late fairness class. Every mass carries
//! its early share.

use std::collections::BTreeMap;

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::{PROBES, probe_u, quantile_s};
use failcraft_engine_flow::series::{Carry, DelayLine};
use failcraft_schema::{Arrival, Backoff, Scenario};
use hdrhistogram::Histogram;

use crate::entities::Outcome;
use crate::metrics::{Handles, TIMEOUT, outcome_ix};

mod bot_demand;
mod draw_refresh;
mod draw_retries;

use bot_demand::BotDemand;
pub(super) use bot_demand::BotVisit;
use draw_refresh::DrawRefresh;
use draw_retries::{DrawRetries, RetryTiming};

/// Tries per buyer (the P2a-29 cap, `MAX_CLIENT_ATTEMPTS`).
pub(crate) const MAX_TRIES: usize = 10;

/// Probe stages (F3): think time is stage 0 by F5.
const THINK: usize = 0;
const DOUBLE_CLICK: usize = 1;
const BACKOFF: usize = 2;

/// What the buyers send in one tick. `full[0]` is the first sends; `full[a]` / `replay[a]` are
/// try `a`. `early` is the mass-weighted early share of all of it, in [0, 1].
#[derive(Clone, Debug, Default)]
pub(crate) struct Sends {
    pub full: [f64; MAX_TRIES],
    pub replay: [f64; MAX_TRIES],
    pub double_click: f64,
    pub bot: f64,
    /// Time spent in edge transit by the live bot requests.
    pub bot_edge_s: f64,
    pub orphan_bots: f64,
    pub early: f64,
    /// Mean age since the first send, by primary attempt index.
    pub age_s: [f64; MAX_TRIES],
    /// Edge time since the attempt timer was started or last rearmed.
    pub edge_s: [f64; MAX_TRIES + 1],
    /// Time included in response latency from before the attempt timer was rearmed.
    pub held_s: [f64; MAX_TRIES],
    /// Mean refreshes already sent by this buyer cohort.
    pub refresh_used: [f64; MAX_TRIES],
    /// Share whose chained refresh is due when the current edge transit ends.
    pub edge_refresh_due: [f64; MAX_TRIES],
    /// Fraction whose refresh timer was invalidated by an edge hold on this attempt.
    pub refresh_suppressed: [f64; MAX_TRIES],
    /// Refreshes spent by the suppressed share, averaged over the whole cohort.
    pub suppressed_refresh_used: [f64; MAX_TRIES],
    /// Fraction holding a room session and its mean expiry time, by primary attempt.
    pub room_share: [f64; MAX_TRIES + 1],
    pub room_until_s: [f64; MAX_TRIES + 1],
    /// Fraction of each human request class issued a lottery token, including expired tokens.
    pub lottery_share: [f64; MAX_TRIES + 1],
    /// Bot mass already issued a lottery token.
    pub lottery_bots: f64,
    pub orphan_lottery_bots: f64,
    /// Tarpit share of each request class, conditional on holding a token when holders are present.
    pub tarpit_share: [f64; MAX_TRIES + 1],
    /// Double clicks arriving before their winner notification.
    pub first_lottery_click: f64,
    /// Primary requests from buyers whose earlier request already reached checkout.
    pub prior_checkout: [f64; MAX_TRIES],
    /// Bot revisits whose account already reached checkout, live then timed out.
    pub prior_bot_checkout: [f64; 2],
    /// Time since the owning request reached checkout, weighted by replay mass.
    pub bot_checkout_age_s: [f64; 2],
    /// Full, replay, and double-click requests whose buyers have already timed out.
    pub orphaned: [f64; 3],
    /// Session mass and weighted expiry for the same orphan classes.
    pub orphan_rooms: [f64; 3],
    pub orphan_expiry: [f64; 3],
    /// Issued and tarpitted mass among physical requests that outlived their client.
    pub orphan_lottery: [f64; 3],
    pub orphan_tarpit: [f64; 3],
    /// Human challenge mass by solve-time probe.
    pub challenge: [f64; PROBES],
    /// Identity ranges in the original first-send tick.
    pub draw_visits: Vec<DrawVisit>,
    pub(super) bot_visits: Vec<BotVisit>,
    /// Token holders whose checkout can resolve an account retry, fresh then replayed.
    pub(super) bot_checkout_visits: [Vec<BotVisit>; 2],
}

/// A slice of a visit below this many buyers is dropped: splitting multiplies fragments per
/// probe and per try while their mass vanishes, and carrying them makes a run superlinear
/// (the lost mass is ~1e-7 buyers per fragment).
const MIN_VISIT_MASS: f64 = 1e-7;

/// Visit lists at most this long are kept as they are.
const COALESCE_MIN: usize = 64;

#[derive(Clone, Copy, Debug)]
pub(super) struct DrawVisit {
    pub origin: usize,
    pub from: f64,
    pub to: f64,
    pub early: f64,
    pub try_ix: usize,
    /// Tick at which this attempt became the buyer's current send.
    pub sent_tick: usize,
    /// Checkout owns an outstanding attempt for these buyers.
    pub replay: bool,
    /// Earliest checkout arrival for a previously forwarded draw winner.
    pub first_checkout_s: Option<f64>,
    pub room_until_s: f64,
    pub timed_out: bool,
    pub tarpitted: bool,
    /// Fraction of the range represented by an issued notification.
    pub issued_share: Option<f64>,
}

impl DrawVisit {
    pub(super) fn slice(self, start: f64, share: f64) -> Option<Self> {
        let width = self.to - self.from;
        let from = self.from + width * start;
        let to = (self.from + width * (start + share)).min(self.to);
        let piece = Self { from, to, ..self };
        (to > from && piece.mass() >= MIN_VISIT_MASS).then_some(piece)
    }

    /// Same cohort and state; only the buyer range may differ.
    fn key(&self) -> impl Ord + use<> {
        (
            self.origin,
            self.try_ix,
            self.sent_tick,
            self.replay,
            self.timed_out,
            self.tarpitted,
            self.early.to_bits(),
            self.room_until_s.to_bits(),
            self.first_checkout_s.map(f64::to_bits),
            self.issued_share.map(f64::to_bits),
        )
    }

    /// Joins touching ranges of one cohort. A proportional split (e.g. a challenge's 32 probe
    /// slices) arrives as one fragment per slice; without joining, fragments multiply per
    /// retry and a run turns superlinear. Mass is unchanged.
    pub(super) fn coalesce(visits: &mut Vec<Self>) {
        if visits.len() <= COALESCE_MIN {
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

    pub(super) fn mass(self) -> f64 {
        (self.to - self.from) * self.issued_share.unwrap_or(1.0)
    }

    pub(super) fn live_try(&self, try_ix: usize) -> bool {
        self.try_ix == try_ix && !self.timed_out
    }

    /// Follow a proportional FIFO split without losing or duplicating buyer ranges.
    pub(super) fn take_share(waiting: &mut Vec<Self>, share: f64, ready: &mut Vec<Self>) {
        if share >= 1.0 {
            ready.append(waiting);
            return;
        }
        ready.extend(waiting.iter().filter_map(|visit| visit.slice(0.0, share)));
        waiting.retain_mut(|visit| {
            if let Some(rest) = visit.slice(share, 1.0 - share) {
                *visit = rest;
                true
            } else {
                false
            }
        });
    }
}

impl Sends {
    pub(super) fn scaled(&self, human: f64, bot: f64) -> Self {
        self.scaled_from(0.0, human, 0.0, bot)
    }

    pub(super) fn scaled_from(&self, start: f64, human: f64, bot_start: f64, bot: f64) -> Self {
        let mut scaled = self.clone();
        scaled.draw_visits.retain_mut(|visit| {
            if let Some(part) = visit.slice(start, human) {
                *visit = part;
                true
            } else {
                false
            }
        });
        scaled.bot_visits.retain_mut(|visit| {
            if let Some(part) = visit.slice(bot_start, bot) {
                *visit = part;
                true
            } else {
                false
            }
        });
        scaled.scale_masses(human, bot);
        scaled
    }

    fn scale_masses(&mut self, human: f64, bot: f64) {
        for x in self.full.iter_mut().chain(&mut self.replay) {
            *x *= human;
        }
        self.double_click *= human;
        self.first_lottery_click *= human;
        self.prior_checkout = self.prior_checkout.map(|mass| mass * human);
        self.bot *= bot;
        self.prior_bot_checkout = self.prior_bot_checkout.map(|mass| mass * bot);
        self.bot_checkout_age_s = self.bot_checkout_age_s.map(|age| age * bot);
        self.lottery_bots *= bot;
        self.orphan_bots *= bot;
        self.orphan_lottery_bots *= bot;
        self.orphaned = self.orphaned.map(|mass| mass * human);
        self.orphan_rooms = self.orphan_rooms.map(|mass| mass * human);
        self.orphan_expiry = self.orphan_expiry.map(|age| age * human);
        self.orphan_lottery = self.orphan_lottery.map(|mass| mass * human);
        self.orphan_tarpit = self.orphan_tarpit.map(|mass| mass * human);
        self.challenge = self.challenge.map(|x| x * human);
    }

    pub(super) fn total(&self) -> f64 {
        self.full.iter().chain(&self.replay).sum::<f64>()
            + self.double_click
            + self.bot
            + self.orphaned.iter().sum::<f64>()
    }

    /// `total` without the bot mass.
    pub(super) fn human_total(&self) -> f64 {
        self.full.iter().chain(&self.replay).sum::<f64>()
            + self.double_click
            + self.orphaned.iter().sum::<f64>()
    }

    pub(super) fn live_bots(&self) -> f64 {
        (self.bot - self.orphan_bots).max(0.0)
    }

    pub(super) fn add_bot(&mut self, visit: BotVisit) {
        let mass = visit.mass();
        self.bot += mass;
        if visit.issued_share.is_some() {
            self.lottery_bots += mass;
        }
        if visit.timed_out {
            self.orphan_bots += mass;
            if visit.issued_share.is_some() {
                self.orphan_lottery_bots += mass;
            }
        }
        self.bot_visits.push(visit);
    }

    pub(super) fn take_bots(&mut self) -> Self {
        Self {
            bot: std::mem::take(&mut self.bot),
            bot_edge_s: std::mem::take(&mut self.bot_edge_s),
            orphan_bots: std::mem::take(&mut self.orphan_bots),
            lottery_bots: std::mem::take(&mut self.lottery_bots),
            orphan_lottery_bots: std::mem::take(&mut self.orphan_lottery_bots),
            prior_bot_checkout: std::mem::take(&mut self.prior_bot_checkout),
            bot_checkout_age_s: std::mem::take(&mut self.bot_checkout_age_s),
            bot_visits: std::mem::take(&mut self.bot_visits),
            bot_checkout_visits: std::mem::take(&mut self.bot_checkout_visits),
            ..Self::default()
        }
    }

    pub(super) fn merge(&mut self, other: Self) {
        let own = self.total();
        let incoming = other.total();
        let total = own + incoming;
        if total > 0.0 {
            let human = total - self.bot - other.bot;
            if human > 0.0 {
                self.early =
                    ((own - self.bot) * self.early + (incoming - other.bot) * other.early) / human;
            }
        }
        for a in 0..MAX_TRIES {
            let here = self.full[a] + self.replay[a];
            let there = other.full[a] + other.replay[a];
            if there > 0.0 {
                self.age_s[a] = (self.age_s[a] * here + other.age_s[a] * there) / (here + there);
                self.edge_s[a] = (self.edge_s[a] * here + other.edge_s[a] * there) / (here + there);
                self.held_s[a] = (self.held_s[a] * here + other.held_s[a] * there) / (here + there);
                self.refresh_used[a] =
                    (self.refresh_used[a] * here + other.refresh_used[a] * there) / (here + there);
                self.edge_refresh_due[a] = (self.edge_refresh_due[a] * here
                    + other.edge_refresh_due[a] * there)
                    / (here + there);
                self.refresh_suppressed[a] = (self.refresh_suppressed[a] * here
                    + other.refresh_suppressed[a] * there)
                    / (here + there);
                self.suppressed_refresh_used[a] = (self.suppressed_refresh_used[a] * here
                    + other.suppressed_refresh_used[a] * there)
                    / (here + there);
                let have = self.room_share[a] * here;
                let joining = other.room_share[a] * there;
                if have + joining > 0.0 {
                    self.room_until_s[a] = (self.room_until_s[a] * have
                        + other.room_until_s[a] * joining)
                        / (have + joining);
                }
                self.room_share[a] = (have + joining) / (here + there);
                let own_tokens = self.lottery_share[a] * here;
                let joining_tokens = other.lottery_share[a] * there;
                self.tarpit_share[a] = merge_tarpit(
                    self.tarpit_share[a],
                    other.tarpit_share[a],
                    here,
                    there,
                    own_tokens,
                    joining_tokens,
                );
                self.lottery_share[a] = (own_tokens + joining_tokens) / (here + there);
            }
            self.full[a] += other.full[a];
            self.replay[a] += other.replay[a];
            self.prior_checkout[a] += other.prior_checkout[a];
        }
        if other.double_click > 0.0 {
            let combined = self.double_click + other.double_click;
            self.edge_s[MAX_TRIES] = (self.edge_s[MAX_TRIES] * self.double_click
                + other.edge_s[MAX_TRIES] * other.double_click)
                / combined;
            let have = self.room_share[MAX_TRIES] * self.double_click;
            let joining = other.room_share[MAX_TRIES] * other.double_click;
            if have + joining > 0.0 {
                self.room_until_s[MAX_TRIES] = (self.room_until_s[MAX_TRIES] * have
                    + other.room_until_s[MAX_TRIES] * joining)
                    / (have + joining);
            }
            self.room_share[MAX_TRIES] = (have + joining) / combined;
            let own_tokens = self.lottery_share[MAX_TRIES] * self.double_click;
            let joining_tokens = other.lottery_share[MAX_TRIES] * other.double_click;
            self.tarpit_share[MAX_TRIES] = merge_tarpit(
                self.tarpit_share[MAX_TRIES],
                other.tarpit_share[MAX_TRIES],
                self.double_click,
                other.double_click,
                own_tokens,
                joining_tokens,
            );
            self.lottery_share[MAX_TRIES] = (own_tokens + joining_tokens) / combined;
            self.double_click = combined;
        }
        for (own, incoming) in self.orphaned.iter_mut().zip(other.orphaned) {
            *own += incoming;
        }
        for a in 0..self.orphan_rooms.len() {
            self.orphan_rooms[a] += other.orphan_rooms[a];
            self.orphan_expiry[a] += other.orphan_expiry[a];
            self.orphan_lottery[a] += other.orphan_lottery[a];
            self.orphan_tarpit[a] += other.orphan_tarpit[a];
        }
        if other.bot > 0.0 {
            let here = self.live_bots();
            let there = other.live_bots();
            if there > 0.0 {
                self.bot_edge_s =
                    (self.bot_edge_s * here + other.bot_edge_s * there) / (here + there);
            }
        }
        self.bot += other.bot;
        for (prior, mass) in self
            .prior_bot_checkout
            .iter_mut()
            .zip(other.prior_bot_checkout)
        {
            *prior += mass;
        }
        for (age, incoming) in self
            .bot_checkout_age_s
            .iter_mut()
            .zip(other.bot_checkout_age_s)
        {
            *age += incoming;
        }
        self.lottery_bots += other.lottery_bots;
        self.orphan_bots += other.orphan_bots;
        self.orphan_lottery_bots += other.orphan_lottery_bots;
        self.first_lottery_click += other.first_lottery_click;
        for (x, y) in self.challenge.iter_mut().zip(other.challenge) {
            *x += y;
        }
        self.draw_visits.extend(other.draw_visits);
        DrawVisit::coalesce(&mut self.draw_visits);
        self.bot_visits.extend(other.bot_visits);
        BotVisit::coalesce_cohorts(&mut self.bot_visits);
        for (visits, incoming) in self
            .bot_checkout_visits
            .iter_mut()
            .zip(other.bot_checkout_visits)
        {
            visits.extend(incoming);
        }
    }

    /// Winners on a linear draw route have already passed its filter.
    pub(super) fn take_lottery_holders(&mut self) -> Self {
        let mut winners = Self {
            early: self.early,
            ..Self::default()
        };
        for a in 0..MAX_TRIES {
            let share = self.lottery_share[a].clamp(0.0, 1.0);
            winners.full[a] = self.full[a] * share;
            winners.replay[a] = self.replay[a] * share;
            winners.age_s[a] = self.age_s[a];
            winners.edge_s[a] = self.edge_s[a];
            winners.refresh_used[a] = self.refresh_used[a];
            self.full[a] -= winners.full[a];
            self.replay[a] -= winners.replay[a];
        }
        winners.double_click = self.double_click * self.lottery_share[MAX_TRIES].clamp(0.0, 1.0);
        winners.edge_s[MAX_TRIES] = self.edge_s[MAX_TRIES];
        self.double_click -= winners.double_click;
        winners.tarpit_share = self.tarpit_share;
        winners.lottery_share.fill(1.0);
        self.lottery_share.fill(0.0);
        self.draw_visits.retain(|visit| {
            if visit.issued_share.is_some() {
                winners.draw_visits.push(*visit);
                false
            } else {
                true
            }
        });
        winners.orphaned = std::mem::take(&mut self.orphan_lottery);
        winners.orphan_lottery = winners.orphaned;
        for (a, issued) in winners.orphaned.into_iter().enumerate() {
            let tarpitted = self.orphan_tarpit[a].min(issued);
            winners.orphan_tarpit[a] = tarpitted;
            self.orphan_tarpit[a] -= tarpitted;
            self.orphaned[a] = (self.orphaned[a] - issued).max(0.0);
        }
        winners
    }

    /// Split already screened holders by the decision made on their first filter visit.
    pub(super) fn take_tarpitted(&mut self) -> Self {
        let mut delayed = self.clone();
        delayed.draw_visits.retain(|visit| visit.tarpitted);
        self.draw_visits.retain(|visit| !visit.tarpitted);
        for a in 0..MAX_TRIES {
            delayed.full[a] *= self.tarpit_share[a];
            delayed.replay[a] *= self.tarpit_share[a];
            self.full[a] -= delayed.full[a];
            self.replay[a] -= delayed.replay[a];
        }
        delayed.double_click *= self.tarpit_share[MAX_TRIES];
        self.double_click -= delayed.double_click;
        delayed.orphaned = std::mem::take(&mut self.orphan_tarpit);
        delayed.orphan_lottery = delayed.orphaned;
        for a in 0..self.orphaned.len() {
            self.orphaned[a] = (self.orphaned[a] - delayed.orphaned[a]).max(0.0);
            self.orphan_lottery[a] = self.orphaned[a];
        }
        delayed.tarpit_share.fill(1.0);
        self.tarpit_share.fill(0.0);
        delayed
    }
}

fn merge_tarpit(left: f64, right: f64, here: f64, there: f64, holders: f64, joining: f64) -> f64 {
    let (here, there) = if holders + joining > 0.0 {
        (holders, joining)
    } else {
        (here, there)
    };
    (left * here + right * there) / (here + there)
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct AttemptClock {
    /// Age when this attempt entered checkout or received an edge response.
    pub prior_s: f64,
    /// Time already spent in the checkout thread queue at the current tick.
    pub queued_s: f64,
    pub edge_s: f64,
    pub held_s: f64,
    pub refresh_used: f64,
    pub refresh_suppressed: f64,
    pub suppressed_refresh_used: f64,
    pub room_share: f64,
    pub room_until_s: f64,
    pub lottery_share: f64,
    pub tarpit_share: f64,
    /// For secondary requests, first visits. For primary requests, repeat visits.
    pub lottery_click_share: f64,
}

impl AttemptClock {
    fn until_reply(self, latency_s: f64) -> f64 {
        (latency_s - self.queued_s).max(0.0)
    }

    pub(super) fn checkout_budget(self, timeout_s: f64) -> f64 {
        (timeout_s - self.edge_s).max(0.0)
    }

    pub(super) fn valid_room(self, now_s: f64) -> f64 {
        if now_s < self.room_until_s {
            self.room_share.clamp(0.0, 1.0)
        } else {
            0.0
        }
    }
}

impl Sends {
    pub(super) fn clock(&self, attempt: usize) -> AttemptClock {
        let lottery_click_share = match attempt {
            a if a < MAX_TRIES && self.full[a] > 0.0 => self.prior_checkout[a] / self.full[a],
            MAX_TRIES if self.double_click > 0.0 => self.first_lottery_click / self.double_click,
            _ => 0.0,
        };
        AttemptClock {
            prior_s: self.age_s.get(attempt).copied().unwrap_or_default(),
            edge_s: self.edge_s.get(attempt).copied().unwrap_or_default(),
            held_s: self.held_s.get(attempt).copied().unwrap_or_default(),
            refresh_used: self.refresh_used.get(attempt).copied().unwrap_or_default(),
            refresh_suppressed: self
                .refresh_suppressed
                .get(attempt)
                .copied()
                .unwrap_or_default(),
            suppressed_refresh_used: self
                .suppressed_refresh_used
                .get(attempt)
                .copied()
                .unwrap_or_default(),
            room_share: self.room_share.get(attempt).copied().unwrap_or_default(),
            room_until_s: self.room_until_s.get(attempt).copied().unwrap_or_default(),
            lottery_share: self.lottery_share.get(attempt).copied().unwrap_or_default(),
            tarpit_share: self.tarpit_share.get(attempt).copied().unwrap_or_default(),
            lottery_click_share: lottery_click_share.clamp(0.0, 1.0),
            ..AttemptClock::default()
        }
    }

    pub(super) fn orphan(&mut self, class: usize, mass: f64, share: f64, expiry_s: f64) {
        self.orphaned[class] += mass;
        self.orphan_rooms[class] += mass * share;
        self.orphan_expiry[class] += mass * share * expiry_s;
    }

    pub(super) fn seated_orphans(&self, class: usize, now_s: f64) -> f64 {
        let sessions = self.orphan_rooms[class];
        if sessions > 0.0 && now_s * sessions < self.orphan_expiry[class] {
            sessions.min(self.orphaned[class])
        } else {
            0.0
        }
    }
}

/// `(ticks ahead, weight)` per distinct probe delay: `max(1, ⌈d/dt⌉)`, weight = probes / J.
pub(super) type Delays = Vec<(usize, f64)>;

pub(super) fn delays(delays_s: [f64; PROBES], dt_s: f64) -> Delays {
    let mut ticks = delays_s.map(|d| ((d / dt_s).ceil() as usize).max(1));
    ticks.sort_unstable();
    let mut out: Delays = Vec::new();
    for t in ticks {
        match out.last_mut() {
            Some((at, w)) if *at == t => *w += 1.0 / PROBES as f64,
            _ => out.push((t, 1.0 / PROBES as f64)),
        }
    }
    out
}

/// The backoff bound before retry number `r` (1-based), as in the exact `backoff_ns`.
pub(super) fn backoff_bound_s(b: &Backoff, r: usize) -> f64 {
    let bound_ms = |base: u32, cap: u32| {
        let factor = 1u64.checked_shl(r as u32 - 1).unwrap_or(u64::MAX);
        u64::from(base).saturating_mul(factor).min(u64::from(cap))
    };
    let ms = match *b {
        Backoff::None {} => 0,
        Backoff::Fixed { ms } => u64::from(ms),
        Backoff::Exponential { base_ms, cap_ms } | Backoff::FullJitter { base_ms, cap_ms } => {
            bound_ms(base_ms, cap_ms)
        }
        Backoff::DecorrelatedJitter { base_ms, cap_ms } => u64::from(base_ms)
            .saturating_mul(3_u64.saturating_pow(r as u32))
            .min(u64::from(cap_ms)),
    };
    ms as f64 / 1e3
}

/// The probe delays before retry number `r`: full jitter spreads uniformly on [0, bound].
pub(super) fn backoff_s(b: &Backoff, r: usize) -> [f64; PROBES] {
    let bound = backoff_bound_s(b, r);
    match b {
        Backoff::FullJitter { .. } => std::array::from_fn(|j| bound * probe_u(BACKOFF, j)),
        Backoff::DecorrelatedJitter { base_ms, cap_ms } => {
            let base = f64::from(*base_ms) / 1e3;
            let cap = f64::from(*cap_ms) / 1e3;
            std::array::from_fn(|j| {
                let mut previous = base;
                for step in 0..r {
                    let hi = (3.0 * previous).max(base).min(cap);
                    previous = if hi <= base {
                        hi
                    } else {
                        base + (hi - base) * probe_u(BACKOFF + step, j)
                    };
                }
                previous
            })
        }
        Backoff::None {} | Backoff::Fixed { .. } | Backoff::Exponential { .. } => [bound; PROBES],
    }
}

pub(super) fn double_click_s(s: &Scenario) -> [f64; PROBES] {
    std::array::from_fn(|j| quantile_s(&s.buyers.double_click_delay, probe_u(DOUBLE_CLICK, j)))
}

/// Ticks the client's delay lines reach ahead: `timeout_ms + max backoff bound + max
/// double-click probe delay + 1 s`.
pub(crate) fn horizon_ticks(s: &Scenario, dt_s: f64) -> usize {
    let b = &s.buyers;
    let backoff = (1..b.retry.max_attempts as usize)
        .map(|r| backoff_bound_s(&b.retry.backoff, r))
        .fold(0.0, f64::max);
    let dc = double_click_s(s).into_iter().fold(0.0, f64::max);
    let secs = f64::from(b.timeout_ms) / 1e3 + backoff + dc + 1.0;
    (secs / dt_s).ceil() as usize
}

/// The arrival CDF `F(t)` (D1 laws), `t` in seconds from the start.
struct ArrivalLaw {
    arrival: Arrival,
    n: u64,
}

impl ArrivalLaw {
    fn spike(t: f64, w: f64) -> f64 {
        if t <= 0.0 {
            0.0
        } else if t >= w {
            1.0
        } else {
            let x = 1.0 - t / w;
            1.0 - x * x
        }
    }

    fn cdf(&self, t: f64) -> f64 {
        let secs = |ms: u32| f64::from(ms) / 1e3;
        match self.arrival {
            Arrival::Spike { window_ms } => Self::spike(t, secs(window_ms)),
            Arrival::Uniform { window_ms } => (t / secs(window_ms)).clamp(0.0, 1.0),
            Arrival::Waves {
                count,
                window_ms,
                gap_ms,
            } => {
                if t <= 0.0 {
                    return 0.0;
                }
                // wave k holds the buyers i with i mod count = k
                let (c, n) = (u64::from(count), self.n);
                let (q, r) = (n / c, n % c);
                let prefix = |k: u64| (k * q + k.min(r)) as f64 / n as f64;
                let (w, period) = (secs(window_ms), secs(window_ms) + secs(gap_ms));
                let k = (t / period).floor();
                if k >= c as f64 {
                    return 1.0;
                }
                let k = k as u64;
                let tau = t - k as f64 * period;
                if tau < w {
                    let share = (q + u64::from(k < r)) as f64 / n as f64;
                    prefix(k) + share * Self::spike(tau, w)
                } else {
                    prefix(k + 1)
                }
            }
        }
    }
}

pub(crate) struct Client {
    n: f64,
    law: ArrivalLaw,
    think_s: [f64; PROBES],
    dt_s: f64,
    total_ticks: usize,
    max_attempts: usize,
    timeout_ms: u32,
    dc_prob: f64,
    dc_delays: Delays,
    draw_schedules_clicks: bool,
    draw_visits: Option<DrawVisits>,
    draw_retries: Option<DrawRetries>,
    /// Index `r − 1`: the delays before retry number `r`.
    backoff: Vec<Delays>,
    /// Early cut `t_cut` (infinite when the stock outlasts every send) and `G(t_cut)`.
    t_cut: f64,
    g_cut: f64,
    /// First-send mass so far and `G` at the start of the next tick.
    sent: f64,
    g_prev: f64,
    sale_clock: Option<(f64, f64)>,
    early_sent: f64,
    /// Index `r − 1`: full and replay masses, their early shares, then weighted age,
    /// live session mass and its weighted expiry, refresh usage and lottery winner mass.
    retry_lines: Vec<DelayLine<10>>,
    /// Mass, early mass, session mass and weighted session expiry of double clicks.
    dc_line: DelayLine<4>,
    refresh: Option<RefreshFlow>,
    timed: Option<TimedRetries>,
    timed_edge: bool,
    room_departures: Option<DelayLine<1>>,
    room_visit_departures: Option<BTreeMap<usize, Vec<DrawVisit>>>,
    outcomes: [Carry; 12],
    bot_outcomes: [Carry; 12],
    bot_demand: Option<BotDemand>,
    bot_timeouts: Option<DelayLine<1>>,
    retries: Carry,
    latency: Carry,
    /// Every recorded attempt latency, for the run summary (as the exact engine's).
    hist: Histogram<u64>,
    ok: f64,
    ok_early: f64,
    /// This tick's first-try outcome mass, and the last tick's shares that had any.
    mix_acc: [f64; 5],
    mix: [f64; 5],
    /// The first-try mix with errors kept, for [`Client::double_click_mix`].
    dc_acc: [f64; 5],
    dc_mix: [f64; 5],
}

struct RefreshFlow {
    interval_ns: u64,
    max: u32,
    /// Mass, early mass, session mass and weighted session expiry, and lottery winner mass.
    line: DelayLine<6>,
    draw: Option<DrawRefresh>,
    counted: Carry,
}

impl RefreshFlow {
    #[allow(clippy::too_many_arguments)]
    fn schedule(
        &mut self,
        k: usize,
        at: usize,
        try_ix: usize,
        resend: f64,
        early: f64,
        sessions: f64,
        clock: AttemptClock,
        visits: &[DrawVisit],
        share: f64,
    ) {
        let mut ordinary = [
            resend,
            resend * early,
            sessions,
            sessions * clock.room_until_s,
            resend * clock.lottery_share,
            resend * clock.lottery_share * clock.tarpit_share,
        ];
        if let Some(draw) = &mut self.draw {
            draw.schedule(at, try_ix, visits, share, &mut ordinary);
        }
        self.line.add(k, at, ordinary.map(|mass| mass.max(0.0)));
    }
}

struct DrawVisits {
    deadline: usize,
    pending: BTreeMap<usize, Vec<DrawVisit>>,
}

struct TimedRetries {
    deadline_ns: Option<u64>,
    backoff: Vec<Vec<(f64, f64)>>,
    /// `[eligible to retry, abandoned, timed out]` when the attempt ends.
    decisions: DelayLine<3>,
    abandoned: Carry,
}

impl Client {
    /// `horizon_ticks` must be at least [`horizon_ticks`]`(s, dt_s)`; mass due at or after
    /// `total_ticks` is dropped (it is never sent).
    pub(crate) fn new(
        s: &Scenario,
        dt_s: f64,
        horizon_ticks: usize,
        total_ticks: usize,
        timed_edge: bool,
    ) -> Client {
        let b = &s.buyers;
        let law = ArrivalLaw {
            arrival: b.arrival.clone(),
            n: u64::from(b.count),
        };
        let think_s = std::array::from_fn(|j| quantile_s(&b.think_time, probe_u(THINK, j)));
        let max_attempts = (b.retry.max_attempts as usize).min(MAX_TRIES);
        let horizon = horizon_ticks.min(total_ticks);
        // a client never waits longer than its timeout, as in the exact engine
        let timeout_ns = u64::from(b.timeout_ms) * 1_000_000;
        let hist = Histogram::new_with_bounds(1, timeout_ns.max(2), 3).expect("bounds are valid");
        let mut c = Client {
            n: f64::from(b.count),
            law,
            think_s,
            dt_s,
            total_ticks,
            max_attempts,
            timeout_ms: b.timeout_ms,
            dc_prob: b.double_click_prob,
            dc_delays: delays(double_click_s(s), dt_s),
            draw_schedules_clicks: false,
            draw_visits: None,
            draw_retries: None,
            backoff: (1..max_attempts)
                .map(|r| delays(backoff_s(&b.retry.backoff, r), dt_s))
                .collect(),
            t_cut: f64::INFINITY,
            g_cut: 1.0,
            sent: 0.0,
            g_prev: 0.0,
            sale_clock: s.sale.as_ref().map(|sale| {
                (
                    f64::from(sale.start_ms) / 1e3,
                    f64::from(sale.clock_skew_max_ms) / 1e3,
                )
            }),
            early_sent: 0.0,
            retry_lines: (1..max_attempts).map(|_| DelayLine::new(horizon)).collect(),
            dc_line: DelayLine::new(horizon),
            refresh: b.refresh.as_ref().map(|r| RefreshFlow {
                interval_ns: u64::from(r.after_ms) * 1_000_000,
                max: r.max,
                line: DelayLine::new(horizon),
                draw: None,
                counted: Carry::default(),
            }),
            bot_timeouts: s.bots.as_ref().map(|_| DelayLine::new(horizon)),
            bot_demand: s
                .bots
                .as_ref()
                .map(|b| BotDemand::new(b, dt_s, total_ticks)),
            timed_edge,
            timed: (timed_edge
                || (max_attempts > 1 && (b.patience_ms.is_some() || b.refresh.is_some())))
            .then(|| TimedRetries {
                deadline_ns: b.patience_ms.map(|ms| u64::from(ms) * 1_000_000),
                backoff: (1..max_attempts)
                    .map(|r| {
                        let probes = backoff_s(&b.retry.backoff, r);
                        if probes.iter().all(|&s| s == probes[0]) {
                            vec![(probes[0], 1.0)]
                        } else {
                            probes
                                .into_iter()
                                .map(|s| (s, 1.0 / PROBES as f64))
                                .collect()
                        }
                    })
                    .collect(),
                decisions: DelayLine::new(horizon),
                abandoned: Carry::default(),
            }),
            room_departures: None,
            room_visit_departures: None,
            outcomes: Default::default(),
            bot_outcomes: Default::default(),
            retries: Carry::default(),
            latency: Carry::default(),
            hist,
            ok: 0.0,
            ok_early: 0.0,
            mix_acc: [0.0; 5],
            mix: [0.0, 1.0, 0.0, 0.0, 0.0],
            dc_acc: [0.0; 5],
            dc_mix: [0.0, 1.0, 0.0, 0.0, 0.0],
        };
        // N·G(t_cut) = stock₀ by 64 bisection steps on [0, run end]
        let stock = s.skus[0].stock as f64;
        let end = total_ticks as f64 * dt_s;
        if c.n * c.g(end) > stock {
            let (mut lo, mut hi) = (0.0, end);
            for _ in 0..64 {
                let mid = (lo + hi) / 2.0;
                if c.n * c.g(mid) <= stock {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            c.t_cut = lo;
            c.g_cut = c.g(lo);
        }
        c
    }

    pub(super) fn enable_room(&mut self, track_visits: bool) {
        let horizon = (f64::from(self.timeout_ms) / 1e3 / self.dt_s).ceil() as usize;
        self.room_departures = Some(DelayLine::new(horizon.min(self.total_ticks).max(1)));
        self.room_visit_departures = track_visits.then(BTreeMap::new);
        if let Some(bots) = &mut self.bot_demand {
            bots.room_departures = Some(Vec::new());
        }
    }

    pub(super) fn draw_schedules_clicks(&mut self) {
        self.draw_schedules_clicks = true;
    }

    pub(super) fn track_draw_visits(&mut self, deadline: usize, track_retries: bool) {
        self.draw_visits = Some(DrawVisits {
            deadline,
            pending: BTreeMap::new(),
        });
        self.draw_retries = (track_retries && self.max_attempts > 1).then(DrawRetries::default);
        if let Some(refresh) = &mut self.refresh {
            refresh.draw = Some(DrawRefresh::for_draw());
        }
    }

    pub(super) fn track_buyer_visits(&mut self) {
        self.draw_visits
            .get_or_insert_with(|| DrawVisits {
                deadline: usize::MAX,
                pending: BTreeMap::new(),
            })
            .deadline = usize::MAX;
        if let Some(refresh) = &mut self.refresh {
            refresh.draw.get_or_insert_with(DrawRefresh::default);
        }
    }

    fn tracks_buyer_visits(&self) -> bool {
        self.draw_visits
            .as_ref()
            .is_some_and(|visits| visits.deadline == usize::MAX)
    }

    pub(super) fn draw_notice(&mut self, sends: &mut Sends) {
        if let Some(retries) = &mut self.draw_retries {
            retries.notice(&sends.draw_visits);
        }
        if let Some(draw) = self
            .refresh
            .as_mut()
            .and_then(|refresh| refresh.draw.as_mut())
        {
            draw.notice(sends);
        }
    }

    pub(super) fn track_draw_primaries(&mut self, visits: &[DrawVisit]) {
        if let Some(retries) = &mut self.draw_retries {
            retries.track(visits);
        }
    }

    pub(super) fn take_draw_retries(&mut self, k: usize) -> Option<Sends> {
        self.draw_retries
            .as_mut()
            .and_then(|retries| retries.take_sends(k))
    }

    /// Whether in-transit refresh timers inspect a request's visits.
    pub(super) fn has_refresh(&self) -> bool {
        self.refresh.is_some()
    }

    pub(super) fn has_room(&self) -> bool {
        self.room_departures.is_some()
    }

    pub(super) fn room_departures(&mut self, tick: usize) -> (f64, Vec<DrawVisit>) {
        (
            self.room_departures
                .as_mut()
                .map_or(0.0, |d| d.take(tick)[0]),
            self.room_visit_departures
                .as_mut()
                .and_then(|line| line.remove(&tick))
                .unwrap_or_default(),
        )
    }

    pub(super) fn close_draw_room_seat(&mut self, k: usize, visit: DrawVisit) {
        self.complete_room_session(
            k,
            visit.try_ix,
            visit.mass(),
            0.0,
            AttemptClock::default(),
            &[visit],
        );
    }

    pub(super) fn bot_room_departures(&mut self) -> Vec<BotVisit> {
        self.bot_demand
            .as_mut()
            .and_then(|bots| bots.room_departures.as_mut())
            .map(std::mem::take)
            .unwrap_or_default()
    }

    pub(super) fn schedule_double_clicks(
        &mut self,
        k: usize,
        first: f64,
        early: f64,
        clock: AttemptClock,
    ) {
        if self.dc_prob <= 0.0 || first <= 0.0 {
            return;
        }
        let mut from = 0.0;
        for &(t, w) in &self.dc_delays {
            let at = k.saturating_add(t);
            let mass = self.dc_prob * first * w;
            if at < self.total_ticks {
                let session = mass * clock.room_share;
                self.dc_line.add(
                    k,
                    at,
                    [
                        mass,
                        self.dc_prob * early * w,
                        session,
                        session * clock.room_until_s,
                    ],
                );
                if let Some(visits) = &mut self.draw_visits
                    && k < visits.deadline
                {
                    visits.pending.entry(at).or_default().push(DrawVisit {
                        origin: k,
                        from,
                        to: from + mass,
                        early: early / first,
                        try_ix: MAX_TRIES,
                        sent_tick: k,
                        replay: false,
                        first_checkout_s: None,
                        room_until_s: 0.0,
                        timed_out: false,
                        tarpitted: false,
                        issued_share: None,
                    });
                }
            }
            from += mass;
        }
    }

    /// Return the mean number of sends spent on refresh through this primary attempt.
    #[allow(clippy::too_many_arguments)]
    fn schedule_refreshes(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        latency_s: f64,
        clock: AttemptClock,
        visits: &[DrawVisit],
    ) -> f64 {
        let reply_ns = seconds_to_ns(clock.edge_s + latency_s);
        self.refresh_before(k, try_ix, mass, early, reply_ns, clock, visits)
    }

    /// Queue wakeups are needed only while a primary is waiting to start.
    pub(super) fn queued_refresh_ticks(
        &self,
        ingress: usize,
        clock: AttemptClock,
    ) -> impl Iterator<Item = usize> + '_ {
        let elapsed = seconds_to_ns(clock.edge_s);
        let dt = seconds_to_ns(self.dt_s);
        let timeout = u64::from(self.timeout_ms) * 1_000_000;
        self.refresh
            .iter()
            .filter(move |refresh| clock.refresh_used < f64::from(refresh.max))
            .flat_map(move |refresh| {
                (1..=refresh.max).filter_map(move |n| {
                    let due = u64::from(n) * refresh.interval_ns;
                    (elapsed < due && due < timeout).then(|| {
                        ingress.saturating_add(due.saturating_sub(elapsed).div_ceil(dt) as usize)
                    })
                })
            })
    }

    pub(super) fn refresh_while_queued(
        &mut self,
        k: usize,
        ingress: usize,
        try_ix: usize,
        clock: &mut AttemptClock,
        visits: &[DrawVisit],
    ) {
        let mass = visits.iter().map(|v| v.mass()).sum::<f64>();
        if mass <= 0.0 {
            return;
        }
        let early = visits.iter().map(|v| v.mass() * v.early).sum::<f64>() / mass;
        let mut before = *clock;
        before.queued_s = (k - ingress - 1) as f64 * self.dt_s;
        let end_ns =
            seconds_to_ns(clock.edge_s + (k - ingress) as f64 * self.dt_s).saturating_add(1);
        clock.refresh_used =
            self.refresh_before(k - 1, try_ix, mass, early, end_ns, before, visits);
    }

    #[allow(clippy::too_many_arguments)]
    fn refresh_before(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        end_ns: u64,
        clock: AttemptClock,
        visits: &[DrawVisit],
    ) -> f64 {
        let tracked = self.tracks_buyer_visits();
        let tracked_room = self.room_visit_departures.is_some();
        let Some(refresh) = &mut self.refresh else {
            return 0.0;
        };
        if try_ix >= self.max_attempts || mass <= 0.0 {
            return clock.refresh_used;
        }
        let mut used = clock.refresh_used;
        let active = (1.0 - clock.refresh_suppressed).clamp(0.0, 1.0);
        let end_ns = end_ns.min(u64::from(self.timeout_ms) * 1_000_000);
        let elapsed_s = clock.edge_s + clock.queued_s;
        let elapsed_ns = seconds_to_ns(elapsed_s);
        let previous_ns = if tracked {
            elapsed_ns
        } else {
            seconds_to_ns(clock.edge_s)
        };
        for n in 1..=refresh.max {
            let due_ns = u64::from(n) * refresh.interval_ns;
            if due_ns <= previous_ns {
                continue;
            }
            let active_used = (used - clock.suppressed_refresh_used).max(0.0);
            let share = (f64::from(refresh.max) * active - active_used).clamp(0.0, active);
            if share <= 0.0 || due_ns >= end_ns {
                break;
            }
            let after = if tracked {
                due_ns
                    .saturating_sub(elapsed_ns)
                    .div_ceil(seconds_to_ns(self.dt_s)) as usize
            } else {
                // Untracked cohorts forecast missed queue timers once their thread starts.
                (((due_ns as f64 / 1e9 - elapsed_s) / self.dt_s).ceil() as usize).max(1)
            };
            let at = k.saturating_add(after);
            if at < self.total_ticks {
                let resend = mass * share;
                // Tracked resends resolve the current seat when they reach the room.
                let sessions = if tracked_room {
                    0.0
                } else {
                    resend * clock.valid_room(at as f64 * self.dt_s)
                };
                refresh.schedule(k, at, try_ix, resend, early, sessions, clock, visits, share);
                used += share;
            }
        }
        used
    }

    /// The refresh event was registered at send time, before the edge forwards the request.
    pub(super) fn refresh_in_transit(&mut self, k: usize, delay_ns: u64, sends: &mut Sends) {
        let Some(refresh) = &self.refresh else {
            return;
        };
        let interval = refresh.interval_ns;
        let max = f64::from(refresh.max);
        let timeout = u64::from(self.timeout_ms) * 1_000_000;
        self.refresh_after_edge(k, sends);
        for a in 0..self.max_attempts {
            let mass = sends.full[a] + sends.replay[a];
            if mass > 0.0 {
                let clock = sends.clock(a);
                let end = seconds_to_ns(clock.edge_s).saturating_add(delay_ns);
                // A chained timer is only registered by the preceding refresh.
                // When transit was scheduled first, the next edge can hold or
                // reject this attempt before that timer runs at the same time.
                let chained_tie = self.room_visit_departures.is_some()
                    && end < timeout
                    && end > interval
                    && delay_ns > interval
                    && end.is_multiple_of(interval);
                sends.refresh_used[a] = self.refresh_before(
                    k,
                    a,
                    mass,
                    sends.early,
                    end.saturating_add(u64::from(!chained_tie)),
                    clock,
                    &sends.draw_visits,
                );
                if chained_tie {
                    let active = (1.0 - clock.refresh_suppressed).clamp(0.0, 1.0);
                    let spent = (sends.refresh_used[a] - clock.suppressed_refresh_used).max(0.0);
                    sends.edge_refresh_due[a] = (max * active - spent).clamp(0.0, active);
                }
            }
        }
    }

    /// A tied timer survives only if the packet passes the edges that run first.
    pub(super) fn refresh_after_edge(&mut self, k: usize, sends: &mut Sends) {
        let Some(refresh) = &mut self.refresh else {
            return;
        };
        // This tick's client sends have already gone through the route.
        let at = k + 1;
        for a in 0..self.max_attempts {
            let share = std::mem::take(&mut sends.edge_refresh_due[a]);
            let mass = sends.full[a] + sends.replay[a];
            if share > 0.0 && mass > 0.0 && at < self.total_ticks {
                refresh.schedule(
                    k,
                    at,
                    a,
                    mass * share,
                    sends.early,
                    0.0,
                    sends.clock(a),
                    &sends.draw_visits,
                    share,
                );
                sends.refresh_used[a] += share;
            }
        }
    }

    pub(super) fn refreshes(&mut self, k: usize, m: &mut Metrics, h: &Handles) -> Sends {
        let Some(refresh) = &mut self.refresh else {
            return Sends::default();
        };
        let mut totals = refresh.line.take(k);
        let draw_visits = refresh
            .draw
            .as_mut()
            .map_or_else(Vec::new, |draw| draw.take(k, &mut totals));
        let [mass, early, sessions, expiry, winners, tarpitted] = totals;
        let n = refresh.counted.add(mass);
        if n > 0 {
            m.inc(h.buyer_refreshes, n);
        }
        let mut sends = Sends {
            double_click: mass,
            early: if mass > 0.0 { early / mass } else { 0.0 },
            draw_visits,
            ..Sends::default()
        };
        if sessions > 0.0 {
            sends.room_share[MAX_TRIES] = sessions / mass;
            sends.room_until_s[MAX_TRIES] = expiry / sessions;
        }
        if mass > 0.0 {
            sends.lottery_share[MAX_TRIES] = winners / mass;
        }
        if winners > 0.0 {
            sends.tarpit_share[MAX_TRIES] = tarpitted / winners;
        }
        sends
    }

    fn complete_room_session(
        &mut self,
        k: usize,
        try_ix: usize,
        mut mass: f64,
        delay_s: f64,
        clock: AttemptClock,
        visits: &[DrawVisit],
    ) {
        if try_ix < MAX_TRIES
            && mass > 0.0
            && let Some(line) = &mut self.room_visit_departures
        {
            let ticks = seconds_to_ns(delay_s).div_ceil(seconds_to_ns(self.dt_s)) as usize;
            let at = k.saturating_add(ticks.max(1));
            if at < self.total_ticks {
                line.entry(at)
                    .or_default()
                    .extend(visits.iter().filter(|v| v.live_try(try_ix)).copied());
            }
            return;
        }
        if self.timed_edge {
            let now_s = k as f64 * self.dt_s + delay_s;
            mass *= clock.valid_room(now_s);
        }
        if try_ix < MAX_TRIES
            && mass > 0.0
            && let Some(line) = &mut self.room_departures
        {
            let at = k.saturating_add(((delay_s / self.dt_s).ceil() as usize).max(1));
            if at < self.total_ticks {
                line.add(k, at, [mass]);
            }
        }
    }

    /// `G(t) = (1/J) Σ_j F(t − think_j)`: the share of buyers whose first send is before `t`.
    fn g(&self, t: f64) -> f64 {
        let sum: f64 = self.think_s.iter().map(|d| self.law.cdf(t - d)).sum();
        sum / PROBES as f64
    }

    /// What the buyers send in tick `k`. Call once per tick, in order, before any `respond`
    /// or `timeout` of that tick.
    pub(crate) fn sends(&mut self, k: usize) -> Sends {
        let (t0, t1) = (k as f64 * self.dt_s, (k + 1) as f64 * self.dt_s);
        let natural = self.g(t1);
        let g1 = self.sale_clock.map_or(natural, |(start, skew)| {
            let clock = if skew > 0.0 {
                ((t1 - start + skew) / (2.0 * skew)).clamp(0.0, 1.0)
            } else {
                f64::from(t1 > start)
            };
            natural * clock
        });
        // against the running total, so rounding never drifts the cumulative mass
        let first = (self.n * g1 - self.sent).max(0.0);
        self.sent += first;
        let share = if let Some((start, _)) = self.sale_clock {
            // Buyers who would send before open share the same honest sale timestamp.
            let eligible = if self.t_cut <= start {
                let tied = self.g(start);
                if tied > 0.0 {
                    natural.min(tied) * self.g_cut / tied
                } else {
                    0.0
                }
            } else {
                natural.min(self.g_cut)
            };
            let early = if natural > 0.0 {
                self.n * g1 * (eligible / natural)
            } else {
                0.0
            };
            let delta = (early - self.early_sent).clamp(0.0, first);
            self.early_sent += delta;
            if first > 0.0 { delta / first } else { 0.0 }
        } else if t1 <= self.t_cut {
            1.0
        } else if t0 >= self.t_cut || g1 <= self.g_prev {
            0.0
        } else {
            ((self.g_cut - self.g_prev) / (g1 - self.g_prev)).clamp(0.0, 1.0)
        };
        self.g_prev = g1;
        let first_early = first * share;
        if (self.room_departures.is_none() || self.room_visit_departures.is_some())
            && !self.draw_schedules_clicks
        {
            self.schedule_double_clicks(k, first, first_early, AttemptClock::default());
        }
        let mut out = Sends::default();
        out.full[0] = first;
        if let Some(visits) = &mut self.draw_visits {
            out.draw_visits = visits.pending.remove(&k).unwrap_or_default();
            if first > 0.0 && k < visits.deadline {
                out.draw_visits.push(DrawVisit {
                    origin: k,
                    from: 0.0,
                    to: first,
                    early: share,
                    try_ix: 0,
                    sent_tick: k,
                    replay: false,
                    first_checkout_s: None,
                    room_until_s: 0.0,
                    timed_out: false,
                    tarpitted: false,
                    issued_share: None,
                });
            }
        }
        let (mut mass, mut early) = (first, first_early);
        for (i, line) in self.retry_lines.iter_mut().enumerate() {
            let [
                f,
                fe,
                r,
                re,
                age,
                session,
                expiry,
                refreshed,
                winners,
                tarpitted,
            ] = line.take(k);
            (out.full[i + 1], out.replay[i + 1]) = (f, r);
            if f + r > 0.0 {
                out.age_s[i + 1] = age / (f + r);
                out.refresh_used[i + 1] = refreshed / (f + r);
                out.lottery_share[i + 1] = winners / (f + r);
                if winners > 0.0 {
                    out.tarpit_share[i + 1] = tarpitted / winners;
                }
                out.room_share[i + 1] = session / (f + r);
                if session > 0.0 {
                    out.room_until_s[i + 1] = expiry / session;
                }
            }
            mass += f + r;
            early += fe + re;
        }
        let [d, de, session, expiry] = self.dc_line.take(k);
        out.double_click = d;
        if session > 0.0 {
            out.room_share[MAX_TRIES] = session / d;
            out.room_until_s[MAX_TRIES] = expiry / session;
        }
        mass += d;
        early += de;
        out.early = if mass > 0.0 {
            (early / mass).clamp(0.0, 1.0)
        } else {
            0.0
        };
        if self.mix_acc.iter().sum::<f64>() > 0.0 {
            self.mix = shares(&self.mix_acc);
            self.mix_acc = [0.0; 5];
        }
        if self.dc_acc.iter().sum::<f64>() > 0.0 {
            self.dc_mix = shares(&self.dc_acc);
            self.dc_acc = [0.0; 5];
        }
        if let Some(bots) = &mut self.bot_demand {
            out.bot_visits = bots.sends(k);
            out.bot = out.bot_visits.iter().map(|&visit| visit.mass()).sum();
        }
        out
    }

    /// Try `try_ix` of `mass` (early share `early`) got `o` after `latency_s`. An `Error`
    /// schedules full try `try_ix + 1` after the buyer backoff while `try_ix + 1 <
    /// max_attempts`; a response that must never retry (a double click) passes `MAX_TRIES`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn respond(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        o: Outcome,
        latency_s: f64,
        clock: AttemptClock,
        m: &mut Metrics,
        h: &Handles,
    ) {
        self.respond_with_visits(k, try_ix, mass, early, o, latency_s, clock, m, h, &[]);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn respond_with_visits(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        o: Outcome,
        latency_s: f64,
        mut clock: AttemptClock,
        m: &mut Metrics,
        h: &Handles,
        visits: &[DrawVisit],
    ) {
        clock.refresh_used =
            self.schedule_refreshes(k, try_ix, mass, early, latency_s, clock, visits);
        let ix = outcome_ix(o);
        self.record(
            ix,
            mass,
            ((latency_s + clock.edge_s + clock.held_s) * 1e9).round() as u64,
            m,
            h,
        );
        let retryable = matches!(
            o,
            Outcome::Error | Outcome::Throttled { .. } | Outcome::NotStarted
        );
        if (!retryable || try_ix + 1 >= self.max_attempts) && o != Outcome::Entered {
            let remaining = if self.timed.is_some() {
                clock.until_reply(latency_s)
            } else {
                latency_s
            };
            self.complete_room_session(k, try_ix, mass, remaining, clock, visits);
        }
        match o {
            Outcome::Ok => {
                self.ok += mass;
                self.ok_early += mass * early;
            }
            Outcome::Error | Outcome::Throttled { .. } | Outcome::NotStarted => {
                let ns = crate::model::retry_delay_ns(&o, 0);
                let replay = matches!(o, Outcome::Throttled { .. })
                    && !visits.is_empty()
                    && visits.iter().all(|visit| visit.replay);
                self.retry(
                    k,
                    try_ix,
                    mass,
                    early,
                    replay,
                    ns as f64 / 1e9,
                    latency_s,
                    clock,
                    m,
                    h,
                    visits,
                );
            }
            // the flow never answers pending: it models no D15 flows
            Outcome::SoldOut
            | Outcome::PaymentFailed
            | Outcome::LimitExceeded
            | Outcome::Pending
            | Outcome::Blocked
            | Outcome::NotSelected
            | Outcome::Entered => {}
        }
        if try_ix == 0 && ix < 5 {
            self.dc_acc[ix] += mass;
            if o != Outcome::Error {
                self.mix_acc[ix] += mass;
            }
        }
    }

    /// Try `try_ix` of `mass` hit the client timeout in tick `k`: latency `timeout_ms`
    /// (censored), then the next try as a replay (`replay`) or a full try.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn timeout(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        replay: bool,
        clock: AttemptClock,
        m: &mut Metrics,
        h: &Handles,
    ) {
        self.timeout_with_visits(k, try_ix, mass, early, replay, clock, m, h, &[]);
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn timeout_with_visits(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        replay: bool,
        mut clock: AttemptClock,
        m: &mut Metrics,
        h: &Handles,
        visits: &[DrawVisit],
    ) {
        let latency_s = clock.checkout_budget(f64::from(self.timeout_ms) / 1e3);
        clock.refresh_used =
            self.schedule_refreshes(k, try_ix, mass, early, latency_s, clock, visits);
        if self.timed_edge
            && let Some(timed) = &mut self.timed
        {
            let at = k.saturating_add((clock.until_reply(latency_s) / self.dt_s).ceil() as usize);
            if at < self.total_ticks {
                timed.decisions.add(k, at, [0.0, 0.0, mass]);
            }
        } else {
            self.record(TIMEOUT, mass, u64::from(self.timeout_ms) * 1_000_000, m, h);
        }
        if try_ix + 1 >= self.max_attempts {
            let remaining = if self.timed.is_some() {
                clock.until_reply(latency_s)
            } else {
                latency_s
            };
            self.complete_room_session(k, try_ix, mass, remaining, clock, visits);
        }
        self.retry(
            k, try_ix, mass, early, replay, 0.0, latency_s, clock, m, h, visits,
        );
    }

    #[cfg(test)]
    pub(crate) fn timeout_ticks(&self) -> u32 {
        ((f64::from(self.timeout_ms) / 1e3 / self.dt_s).ceil() as u32).max(1)
    }

    /// Total and early `ok` mass.
    pub(crate) fn winners(&self) -> (f64, f64) {
        (self.ok, self.ok_early)
    }

    /// Outcome shares of the first tries completed this tick, errors excluded (the last
    /// tick's that had any; all `sold_out` before the first).
    pub(crate) fn replay_mix(&self) -> [f64; 5] {
        if self.mix_acc.iter().sum::<f64>() > 0.0 {
            shares(&self.mix_acc)
        } else {
            self.mix
        }
    }

    /// Outcome shares of a double click: its original's answer when that finished a business
    /// outcome (the key is `Done`), else, the original having errored and freed the key, a fresh
    /// try that answers like a first try: `q_i * (1 + e)` per outcome and `e * e` errors, for a
    /// first-try error share `e`.
    pub(crate) fn double_click_mix(&self) -> [f64; 5] {
        let mut q = if self.dc_acc.iter().sum::<f64>() > 0.0 {
            shares(&self.dc_acc)
        } else {
            self.dc_mix
        };
        let e = q[4];
        q = q.map(|x| x * (1.0 + e));
        q[4] = e * e;
        q
    }

    fn record(&mut self, ix: usize, mass: f64, latency_ns: u64, m: &mut Metrics, h: &Handles) {
        let n = self.outcomes[ix].add(mass);
        if n > 0 {
            m.inc(h.buyers[ix], n);
        }
        let n = self.latency.add(mass);
        m.observe_ns_n(h.buyer_latency, latency_ns, n);
        if n > 0 {
            self.hist.saturating_record_n(latency_ns, n);
        }
    }

    /// Every recorded attempt latency.
    pub(crate) fn latency(&self) -> &Histogram<u64> {
        &self.hist
    }

    pub(super) fn bot_result(&mut self, ix: usize, mass: f64, m: &mut Metrics, h: &Handles) {
        if let Some(ids) = h.bots {
            let n = self.bot_outcomes[ix].add(mass);
            if n > 0 {
                m.inc(ids[ix], n);
            }
        }
    }

    pub(super) fn bot_edge_response(
        &mut self,
        k: usize,
        outcome: Option<Outcome>,
        visits: impl IntoIterator<Item = BotVisit>,
    ) {
        if let Some(bots) = &mut self.bot_demand {
            bots.after(k, outcome, visits);
        }
    }

    pub(super) fn bot_awaiting_checkout(&self, visit: BotVisit) -> bool {
        self.bot_demand
            .as_ref()
            .is_some_and(|bots| bots.awaiting_checkout(visit))
    }

    pub(super) fn bot_can_retry(&self, visit: BotVisit) -> bool {
        self.bot_demand
            .as_ref()
            .is_some_and(|bots| bots.can_retry(visit))
    }

    pub(super) fn bot_checkout_response(
        &mut self,
        k: usize,
        latency_s: f64,
        visit: BotVisit,
        outcome: Option<Outcome>,
    ) {
        if let Some(bots) = &mut self.bot_demand {
            bots.schedule_checkout(k, latency_s, visit, outcome);
        }
    }

    pub(super) fn bot_timeout(
        &mut self,
        k: usize,
        mass: f64,
        remaining_s: f64,
        m: &mut Metrics,
        h: &Handles,
    ) {
        if mass <= 0.0 {
            return;
        }
        let delay = seconds_to_ns(remaining_s).div_ceil(seconds_to_ns(self.dt_s)) as usize;
        if delay == 0 {
            self.bot_result(TIMEOUT, mass, m, h);
        } else if let Some(line) = &mut self.bot_timeouts {
            let at = k.saturating_add(delay);
            if at < self.total_ticks {
                line.add(k, at, [mass]);
            }
        }
    }

    pub(super) fn edge_result(
        &mut self,
        k: usize,
        mass: [f64; 2],
        outcome: Outcome,
        latency_s: f64,
        m: &mut Metrics,
        h: &Handles,
    ) {
        if mass[0] > 0.0 {
            self.respond(
                k,
                MAX_TRIES,
                mass[0],
                0.0,
                outcome,
                latency_s,
                AttemptClock::default(),
                m,
                h,
            );
        }
        if mass[1] > 0.0 {
            self.bot_result(outcome_ix(outcome), mass[1], m, h);
        }
    }

    pub(super) fn edge_throttled(
        &mut self,
        k: usize,
        sends: Sends,
        retry_after_ms: u32,
        m: &mut Metrics,
        h: &Handles,
    ) {
        let outcome = Outcome::Throttled { retry_after_ms };
        let tracked_replay = sends.draw_visits.iter().any(|visit| visit.replay);
        for (try_ix, (full, replay)) in sends.full.into_iter().zip(sends.replay).enumerate() {
            if replay > 0.0 && tracked_replay {
                for (mass, replay) in [(full, false), (replay, true)] {
                    if mass > 0.0 {
                        let visits: Vec<_> = sends
                            .draw_visits
                            .iter()
                            .filter(|v| v.live_try(try_ix) && v.replay == replay)
                            .copied()
                            .collect();
                        self.respond_with_visits(
                            k,
                            try_ix,
                            mass,
                            sends.early,
                            outcome,
                            0.0,
                            sends.clock(try_ix),
                            m,
                            h,
                            &visits,
                        );
                    }
                }
            } else if full + replay > 0.0 {
                let clock = sends.clock(try_ix);
                self.respond_with_visits(
                    k,
                    try_ix,
                    full + replay,
                    sends.early,
                    outcome,
                    0.0,
                    clock,
                    m,
                    h,
                    &sends.draw_visits,
                );
            }
        }
        if sends.double_click > 0.0 {
            self.respond(
                k,
                MAX_TRIES,
                sends.double_click,
                sends.early,
                outcome,
                0.0,
                sends.clock(MAX_TRIES),
                m,
                h,
            );
        }
        self.edge_result(k, [0.0, sends.live_bots()], outcome, 0.0, m, h);
        self.bot_edge_response(k, Some(outcome), sends.bot_visits);
    }

    pub(super) fn edge_timeouts(&mut self, k: usize, sends: Sends, m: &mut Metrics, h: &Handles) {
        self.bot_result(TIMEOUT, sends.live_bots(), m, h);
        self.bot_edge_response(k, None, sends.bot_visits.iter().copied());
        let tracked_replay = sends.draw_visits.iter().any(|visit| visit.replay);
        for (a, (full, replay)) in sends.full.into_iter().zip(sends.replay).enumerate() {
            let clock = sends.clock(a);
            if full > 0.0 {
                let full_visits;
                let visits = if replay > 0.0 && tracked_replay {
                    full_visits = sends
                        .draw_visits
                        .iter()
                        .copied()
                        .filter(|v| !v.replay)
                        .collect::<Vec<_>>();
                    &full_visits[..]
                } else {
                    &sends.draw_visits
                };
                self.timeout_with_visits(k, a, full, sends.early, false, clock, m, h, visits);
            }
            if replay > 0.0 {
                let visits = if tracked_replay {
                    sends
                        .draw_visits
                        .iter()
                        .copied()
                        .filter(|v| v.replay)
                        .collect()
                } else {
                    Vec::new()
                };
                self.timeout_with_visits(k, a, replay, sends.early, true, clock, m, h, &visits);
            }
        }
        if sends.double_click > 0.0 {
            self.timeout(
                k,
                MAX_TRIES,
                sends.double_click,
                sends.early,
                false,
                sends.clock(MAX_TRIES),
                m,
                h,
            );
        }
    }

    /// A primary timeout keeps its session while another try is scheduled. A double
    /// click's timeout leaves the primary session alone.
    pub(super) fn session_after_timeout(&self, try_ix: usize, age_s: f64) -> f64 {
        if try_ix == MAX_TRIES {
            return 1.0;
        }
        if try_ix + 1 >= self.max_attempts {
            return 0.0;
        }
        let Some(timed) = &self.timed else {
            return 1.0;
        };
        let Some(deadline) = timed.deadline_ns else {
            return 1.0;
        };
        timed.backoff[try_ix]
            .iter()
            .filter(|(wait, _)| (((age_s + wait) * 1e9).round() as u64) <= deadline)
            .map(|(_, share)| share)
            .sum()
    }

    #[allow(clippy::too_many_arguments)]
    fn retry(
        &mut self,
        k: usize,
        try_ix: usize,
        mass: f64,
        early: f64,
        replay: bool,
        override_s: f64,
        latency_s: f64,
        clock: AttemptClock,
        m: &mut Metrics,
        h: &Handles,
        visits: &[DrawVisit],
    ) {
        let r = try_ix + 1;
        if r >= self.max_attempts {
            return;
        }
        if let Some(patience) = &mut self.timed {
            let reply_delay_s = clock.until_reply(latency_s);
            let reply_age_s = clock.prior_s + clock.queued_s + reply_delay_s;
            let reply_at = k.saturating_add((reply_delay_s / self.dt_s).ceil() as usize);
            let mut abandoned = 0.0;
            let mut abandoned_visits = Vec::new();
            let mut tracked = 0.0;
            let override_probe = [(override_s, 1.0)];
            let backoff = if override_s > 0.0 {
                &override_probe[..]
            } else {
                &patience.backoff[r - 1]
            };
            let mut start = 0.0;
            for &(wait_s, share) in backoff {
                let slice_start = start;
                start += share;
                let mut part = mass * share;
                let age_s = reply_age_s + wait_s;
                let gives_up = patience
                    .deadline_ns
                    .is_some_and(|deadline| (age_s * 1e9).round() as u64 > deadline);
                let delay = (((reply_delay_s + wait_s) / self.dt_s).ceil() as usize).max(1);
                let at = k.saturating_add(delay);
                if let Some(draw) = &mut self.draw_retries
                    && reply_at < self.total_ticks
                {
                    let timing = RetryTiming {
                        reply_at,
                        // Responses discovered by this tick's checkout step can send on
                        // the next tick at the earliest.
                        send_at: at.max(reply_at.saturating_add(1)),
                        age_s,
                        abandoned: gives_up,
                    };
                    for visit in visits.iter().filter(|v| v.live_try(try_ix)) {
                        if !draw.tracks(visit) {
                            continue;
                        }
                        let Some(sample) = visit.slice(slice_start, share) else {
                            continue;
                        };
                        if part <= 0.0 {
                            break;
                        }
                        let fraction = (part / sample.mass()).min(1.0);
                        if let Some(sample) = sample.slice(0.0, fraction) {
                            let visit = DrawVisit { replay, ..sample };
                            part -= visit.mass();
                            tracked += visit.mass();
                            draw.forecast(visit, clock, timing);
                        }
                    }
                }
                if gives_up {
                    abandoned += part;
                    if self.room_visit_departures.is_some() {
                        abandoned_visits.extend(
                            visits
                                .iter()
                                .filter(|visit| visit.live_try(try_ix))
                                .filter_map(|visit| visit.slice(slice_start, share)),
                        );
                    }
                    continue;
                }
                if at < self.total_ticks && part > 0.0 {
                    let mut clock = clock;
                    clock.room_share = clock.valid_room(at as f64 * self.dt_s);
                    let add = retry_send(part, early, replay, age_s, clock);
                    self.retry_lines[r - 1].add(k, at, add);
                    queue_draw_retry(
                        &mut self.draw_visits,
                        at,
                        (try_ix, replay),
                        visits,
                        slice_start,
                        share,
                        self.draw_retries.as_ref(),
                    );
                }
            }
            if reply_at < self.total_ticks {
                patience.decisions.add(
                    k,
                    reply_at,
                    [(mass - tracked - abandoned).max(0.0), abandoned, 0.0],
                );
                if abandoned > 0.0 {
                    self.complete_room_session(
                        k,
                        try_ix,
                        abandoned,
                        reply_delay_s,
                        clock,
                        &abandoned_visits,
                    );
                }
            }
            return;
        }
        let n = self.retries.add(mass);
        if n > 0 {
            m.inc(h.buyer_retries, n);
        }
        let override_ticks = (override_s / self.dt_s).ceil() as usize;
        // shortcut: full jitter costs one add per distinct probe delay per call; batch per
        // tick if the server calls this per probe and profiling shows it.
        let mut start = 0.0;
        for &(t, w) in &self.backoff[r - 1] {
            let delay = if override_ticks > 0 {
                override_ticks
            } else {
                t
            };
            let at = k.saturating_add(delay);
            if at < self.total_ticks {
                self.retry_lines[r - 1].add(k, at, retry_send(mass * w, early, replay, 0.0, clock));
                queue_draw_retry(
                    &mut self.draw_visits,
                    at,
                    (try_ix, replay),
                    visits,
                    start,
                    w,
                    None,
                );
            }
            start += w;
        }
    }

    pub(super) fn retry_metrics(&mut self, k: usize, m: &mut Metrics, h: &Handles) {
        if let Some(line) = &mut self.bot_timeouts {
            let [timed_out] = line.take(k);
            self.bot_result(TIMEOUT, timed_out, m, h);
        }
        if let Some(patience) = &mut self.timed {
            let [mut retry, mut abandoned, timed_out] = patience.decisions.take(k);
            if let Some(draw) = &mut self.draw_retries {
                let [draw_retry, draw_abandoned] = draw.finish_replies(k, self.total_ticks);
                retry += draw_retry;
                abandoned += draw_abandoned;
            }
            super::server::add_counter(m, h.buyer_retries, &mut self.retries, retry);
            super::server::add_counter(m, h.buyer_abandoned, &mut patience.abandoned, abandoned);
            if timed_out > 0.0 {
                self.record(
                    TIMEOUT,
                    timed_out,
                    u64::from(self.timeout_ms) * 1_000_000,
                    m,
                    h,
                );
            }
        }
    }
}

fn seconds_to_ns(seconds: f64) -> u64 {
    (seconds * 1e9).round() as u64
}

fn queue_draw_retry(
    pending: &mut Option<DrawVisits>,
    at: usize,
    (try_ix, replay): (usize, bool),
    visits: &[DrawVisit],
    start: f64,
    share: f64,
    tracked: Option<&DrawRetries>,
) {
    if let Some(pending) = pending {
        for visit in visits
            .iter()
            .filter(|v| v.live_try(try_ix) && !tracked.is_some_and(|draw| draw.tracks(v)))
        {
            if let Some(part) = visit.slice(start, share) {
                let bucket = pending.pending.entry(at).or_default();
                bucket.push(DrawVisit {
                    try_ix: try_ix + 1,
                    sent_tick: at,
                    replay,
                    ..part
                });
                // join at doubling sizes: amortised O(log n) per push
                if bucket.len().is_power_of_two() {
                    DrawVisit::coalesce(bucket);
                }
            }
        }
    }
}

fn retry_send(mass: f64, early: f64, replay: bool, age_s: f64, clock: AttemptClock) -> [f64; 10] {
    let sessions = mass * clock.room_share;
    let mut add = [
        0.0,
        0.0,
        0.0,
        0.0,
        mass * age_s,
        sessions,
        sessions * clock.room_until_s,
        mass * clock.refresh_used,
        mass * clock.lottery_share,
        mass * clock.lottery_share * clock.tarpit_share,
    ];
    let index = if replay { 2 } else { 0 };
    add[index] = mass;
    add[index + 1] = mass * early;
    add
}

fn shares(acc: &[f64; 5]) -> [f64; 5] {
    let sum: f64 = acc.iter().sum();
    acc.map(|x| x / sum)
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_engine_core::{Metrics, SimTime};
    use failcraft_schema::BucketSnapshot;
    use serde_json::{Value, json};

    const DT: f64 = 0.001;

    fn bot(from: f64, to: f64) -> BotVisit {
        BotVisit {
            origin: 0,
            from,
            to,
            cohort_from: 0.0,
            cohort_to: 1.0,
            account: 0,
            attempt: 1,
            timed_out: false,
            reset_checkout: false,
            tarpitted: false,
            issued_share: None,
            gap: 0,
        }
    }

    /// Perf guard: repeated proportional splits and merges keep the bot fragments bounded
    /// (without coalescing they double per round), and slivers below the mass floor vanish.
    #[test]
    fn bot_visit_fragments_stay_bounded() {
        let mut held = Sends::default();
        held.bot_visits.push(bot(0.0, 1.0));
        for _ in 0..16 {
            let mut next = Sends::default();
            for v in held.bot_visits.drain(..) {
                let mut incoming = Sends::default();
                incoming
                    .bot_visits
                    .extend((0..32).filter_map(|i| v.slice(f64::from(i) / 32.0, 1.0 / 32.0)));
                next.merge(incoming);
            }
            held = next;
            assert!(
                held.bot_visits.len() <= 2 * COALESCE_MIN,
                "{} fragments",
                held.bot_visits.len()
            );
        }
        let mass: f64 = held.bot_visits.iter().map(|v| v.mass()).sum();
        assert!((mass - 1.0).abs() < 1e-9, "mass {mass}");
        assert!(bot(0.0, 1.0).slice(0.0, 1e-9).is_none());
    }

    #[test]
    fn decorrelated_retry_probes_start_at_base_and_respect_cap() {
        let backoff = Backoff::DecorrelatedJitter {
            base_ms: 100,
            cap_ms: 750,
        };
        let first = backoff_s(&backoff, 1);
        assert!(first.iter().all(|t| (0.1..=0.3).contains(t)));
        assert!(first.iter().any(|&t| t > 0.2));
        let later = backoff_s(&backoff, 5);
        assert!(later.iter().all(|t| (0.1..=0.75).contains(t)));
        assert!(later.iter().any(|&t| t > 0.3));
        assert_eq!(backoff_bound_s(&backoff, 5), 0.75);
    }

    /// `tests/common::scenario`'s shape: uniform 1,000 ms, no double clicks, think 0,
    /// one try, timeout 10 s; `patch` edits the JSON first.
    fn scen(count: u32, stock: u64, patch: impl FnOnce(&mut Value)) -> Scenario {
        let mut v = json!({
            "skus": [{"id": "sku-0", "stock": stock}],
            "buyers": {
                "count": count,
                "arrival": {"kind": "uniform", "window_ms": 1000},
                "double_click_prob": 0.0,
                "double_click_delay": {"kind": "constant", "ns": 0},
                "think_time": {"kind": "constant", "ns": 0},
                "retry": {"max_attempts": 1, "backoff": {"kind": "none"}},
                "timeout_ms": 10000
            },
            "payment_window_ms": 900000
        });
        patch(&mut v["buyers"]);
        serde_json::from_value(v).unwrap()
    }

    fn client(s: &Scenario, total_ticks: usize) -> Client {
        Client::new(s, DT, horizon_ticks(s, DT), total_ticks, false)
    }

    /// Buyer handles only: outcome `i` is counter `o{i}`.
    fn handles(m: &mut Metrics) -> Handles {
        Handles {
            buyers: std::array::from_fn(|i| m.counter(&format!("o{i}"))),
            bots: None,
            buyer_retries: m.counter("retries"),
            buyer_abandoned: m.counter("abandoned"),
            buyer_refreshes: m.counter("refreshes"),
            buyer_latency: m.histogram("latency"),
            edges: Vec::new(),
            lb_queue: Vec::new(),
            lb_forwarded: Vec::new(),
            checkouts: Vec::new(),
            stores: Vec::new(),
            payments: Vec::new(),
            webhooks: Vec::new(),
            poolers: Vec::new(),
            queues: Vec::new(),
            workers: Vec::new(),
            relays: Vec::new(),
            expiry: None,
            sagas: vec![],
            saga_queues: vec![],
            reconcilers: Vec::new(),
            k8s: None,
            faults: Vec::new(),
            skus: Vec::new(),
        }
    }

    fn one_bucket(m: &mut Metrics) -> BucketSnapshot {
        let mut b = m.finish(SimTime(1_000_000_000));
        assert_eq!(b.len(), 1);
        b.pop().unwrap()
    }

    fn rel(a: f64, b: f64) -> f64 {
        (a - b).abs() / b
    }

    #[test]
    fn spike_sends_follow_the_arrival_law() {
        let s = scen(1_000_000, 0, |b| {
            b["arrival"] = json!({"kind": "spike", "window_ms": 2000})
        });
        let mut c = client(&s, 2000);
        let v: Vec<f64> = (0..2000).map(|k| c.sends(k).full[0]).collect();
        assert!(rel(v.iter().sum(), 1e6) <= 1e-6);
        assert!(rel(v[..1000].iter().sum(), 750_000.0) <= 1e-9);
    }

    #[test]
    fn waves_split_buyers_by_index() {
        let s =
            scen(
                10,
                0,
                |b| {
                    b["arrival"] =
                        json!({"kind": "waves", "count": 3, "window_ms": 100, "gap_ms": 100})
                },
            );
        let mut c = client(&s, 1000);
        let v: Vec<f64> = (0..1000).map(|k| c.sends(k).full[0]).collect();
        // wave k starts at k·200 ms: indices {0,3,6,9}, {1,4,7}, {2,5,8}
        for (w, want) in [4.0, 3.0, 3.0].into_iter().enumerate() {
            let got: f64 = v[w * 200..w * 200 + 100].iter().sum();
            assert!((got - want).abs() <= 1e-9 * want, "wave {w}: {got}");
        }
    }

    #[test]
    fn constant_think_time_shifts_sends() {
        let s = scen(1000, 0, |b| {
            b["think_time"] = json!({"kind": "constant", "ns": 500_000_000})
        });
        let mut c = client(&s, 2000);
        let v: Vec<f64> = (0..2000).map(|k| c.sends(k).full[0]).collect();
        assert!(v[..500].iter().all(|&x| x == 0.0));
        assert!(v[500] > 0.0);
        assert_eq!(v.iter().sum::<f64>(), 1000.0);
    }

    #[test]
    fn double_clicks_follow_their_delay() {
        let s = scen(1000, 0, |b| {
            b["double_click_prob"] = json!(0.5);
            b["double_click_delay"] = json!({"kind": "constant", "ns": 100_000_000});
        });
        let mut c = client(&s, 2000);
        let v: Vec<Sends> = (0..2000).map(|k| c.sends(k)).collect();
        assert!(v[..100].iter().all(|x| x.double_click == 0.0));
        for k in 0..1900 {
            let (dc, first) = (v[k + 100].double_click, v[k].full[0]);
            assert!(
                (dc - 0.5 * first).abs() <= 1e-12,
                "tick {k}: {dc} vs {first}"
            );
        }
    }

    #[test]
    fn errors_retry_until_max_attempts() {
        let s =
            scen(
                1,
                0,
                |b| {
                    b["retry"] = json!({"max_attempts": 3, "backoff": {"kind": "fixed", "ms": 100}})
                },
            );
        let mut m = Metrics::new(1_000_000_000);
        let h = handles(&mut m);
        let mut c = client(&s, 1000);
        let mut retries = Vec::new();
        for k in 0..1000 {
            let x = c.sends(k);
            retries.push(x.full);
            if let Some(t) = [0, 100, 200].iter().position(|&at| at == k) {
                let mass = if t == 0 { 1.0 } else { x.full[t] };
                c.respond(
                    k,
                    t,
                    mass,
                    1.0,
                    Outcome::Error,
                    0.002,
                    AttemptClock::default(),
                    &mut m,
                    &h,
                );
            }
        }
        for (k, full) in retries.iter().enumerate() {
            let want_1 = if k == 100 { 1.0 } else { 0.0 };
            let want_2 = if k == 200 { 1.0 } else { 0.0 };
            assert_eq!((full[1], full[2]), (want_1, want_2), "tick {k}");
            assert!(full[3..].iter().all(|&x| x == 0.0), "tick {k}");
        }
        let b = one_bucket(&mut m);
        assert_eq!(b.counters["retries"], 2);
        assert_eq!(b.counters["o4"], 3);
    }

    #[test]
    fn timeout_retry_is_a_replay_when_asked() {
        let s =
            scen(
                1,
                0,
                |b| b["retry"] = json!({"max_attempts": 2, "backoff": {"kind": "fixed", "ms": 10}}),
            );
        let mut m = Metrics::new(1_000_000_000);
        let h = handles(&mut m);
        let mut c = client(&s, 100);
        c.sends(0);
        c.timeout(0, 0, 1.0, 0.0, true, AttemptClock::default(), &mut m, &h);
        c.timeout(0, 0, 2.0, 0.0, false, AttemptClock::default(), &mut m, &h);
        for k in 1..10 {
            c.sends(k);
        }
        let x = c.sends(10);
        assert_eq!((x.replay[1], x.full[1]), (1.0, 2.0));
        assert_eq!(x.early, 0.0);
        assert_eq!(c.timeout_ticks(), 10_000);
        let b = one_bucket(&mut m);
        assert_eq!((b.counters["o5"], b.counters["retries"]), (3, 3));
        let lat = &b.histograms["latency"];
        assert_eq!(lat.count, 3);
        assert!(rel(lat.p50_ns as f64, 1e10) <= 1e-3);
    }

    #[test]
    fn early_cut_matches_stock() {
        let s = scen(1000, 250, |_| {});
        let mut c = client(&s, 2000);
        let early: Vec<f64> = (0..2000).map(|k| c.sends(k).early).collect();
        assert!(early[..250].iter().all(|&e| e == 1.0));
        // t_cut = 250 ms falls on tick 250's start
        assert!(early[250] < 1e-9, "{}", early[250]);
        assert!(early[251..].iter().all(|&e| e == 0.0));
    }

    #[test]
    fn replay_mix_counts_first_tries_and_winners_split_early() {
        let s = scen(1, 0, |b| {
            b["retry"] = json!({"max_attempts": 2, "backoff": {"kind": "none"}})
        });
        let mut m = Metrics::new(1_000_000_000);
        let h = handles(&mut m);
        let mut c = client(&s, 100);
        assert_eq!(c.replay_mix(), [0.0, 1.0, 0.0, 0.0, 0.0]);
        c.sends(0);
        c.respond(
            0,
            0,
            3.0,
            0.5,
            Outcome::Ok,
            0.0,
            AttemptClock::default(),
            &mut m,
            &h,
        );
        c.respond(
            0,
            0,
            1.0,
            0.5,
            Outcome::SoldOut,
            0.0,
            AttemptClock::default(),
            &mut m,
            &h,
        );
        c.respond(
            0,
            0,
            9.0,
            0.5,
            Outcome::Error,
            0.0,
            AttemptClock::default(),
            &mut m,
            &h,
        );
        c.respond(
            0,
            1,
            9.0,
            0.5,
            Outcome::PaymentFailed,
            0.0,
            AttemptClock::default(),
            &mut m,
            &h,
        );
        assert_eq!(c.replay_mix(), [0.75, 0.25, 0.0, 0.0, 0.0]);
        // a tick with no first try keeps the last mix
        c.sends(1);
        assert_eq!(c.replay_mix(), [0.75, 0.25, 0.0, 0.0, 0.0]);
        assert_eq!(c.winners(), (3.0, 1.5));
    }
}
