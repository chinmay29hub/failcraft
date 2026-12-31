//! Expected bot-filter outcomes and the shared lottery draw.

use std::collections::BTreeMap;
use std::ops::Range;
use std::rc::Rc;

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::{PROBES, mean_s, probe_u, quantile_s};
use failcraft_engine_flow::series::Carry;
use failcraft_schema::{BotFilterConfig, FilterAction, LotteryConfig, Scenario};

use super::{MAX_TRIES, Sends, Transit, ticks};
use crate::edge::filter::{FILTER_CHALLENGE, FILTER_DENY, FILTER_PASS, FILTER_TARPIT};
use crate::entities::Outcome;
use crate::flow::client::{BotVisit, Client, Delays, DrawVisit, delays, double_click_s};
use crate::flow::server::add_counter;
use crate::metrics::{BotFilterHandles, LotteryHandles};
use crate::model::MS;

mod tickets;
use tickets::Tickets;

pub(super) struct Filter {
    cfg: BotFilterConfig,
    solve_prob: f64,
    inspect: usize,
    pub(super) challenge: [usize; PROBES],
    tarpit: usize,
    transit: Transit,
    dt_ns: u64,
    counts: [Carry; 7],
    cleared_bots: BotRanges,
    after_draw: bool,
}

#[derive(Default)]
struct BotScreening {
    inspected: Sends,
    delayed: Sends,
    blocked: Vec<BotVisit>,
    newly_solved: f64,
}

impl Filter {
    pub(super) fn new(
        cfg: &BotFilterConfig,
        solve_prob: f64,
        dt_ns: u64,
        timeout_s: Option<f64>,
        after_draw: bool,
    ) -> Self {
        let inspect_ns = (mean_s(&cfg.inspect_time) * 1e9).round() as u64;
        let challenge = if let FilterAction::Challenge { solve_time, .. } = &cfg.action {
            std::array::from_fn(|j| {
                let solve = (quantile_s(solve_time, probe_u(7, j)) * 1e9).round() as u64;
                ticks(inspect_ns.saturating_add(solve), dt_ns)
            })
        } else {
            [0; PROBES]
        };
        let tarpit = if let FilterAction::Tarpit { delay_ms } = cfg.action {
            ticks(inspect_ns.saturating_add(u64::from(delay_ms) * MS), dt_ns)
        } else {
            0
        };
        Self {
            cfg: cfg.clone(),
            solve_prob,
            inspect: ticks(inspect_ns, dt_ns),
            challenge,
            tarpit,
            transit: Transit::new(timeout_s),
            dt_ns,
            counts: Default::default(),
            cleared_bots: BTreeMap::new(),
            after_draw,
        }
    }

    /// A blocked request waited for the inspection that flagged it.
    pub(super) fn inspect_s(&self) -> f64 {
        mean_s(&self.cfg.inspect_time)
    }

    pub(super) fn step(
        &mut self,
        k: usize,
        mut sends: Sends,
        m: &mut Metrics,
        h: BotFilterHandles,
        client: &mut Client,
    ) -> (Sends, [f64; 2], Sends) {
        let BotScreening {
            inspected,
            delayed,
            blocked,
            newly_solved,
        } = self.screen_bots(&mut sends);
        let blocked_bots = blocked.iter().map(|v| v.mass()).sum::<f64>();
        let live_blocked_bots = blocked
            .iter()
            .filter(|v| !v.timed_out)
            .map(|v| v.mass())
            .sum();
        let bot_screened = blocked_bots + newly_solved + delayed.bot;
        client.bot_edge_response(k, Some(Outcome::Blocked), blocked);
        let mut passed_before = if self.after_draw {
            Sends::default()
        } else {
            sends.take_lottery_holders()
        };
        let tarpit = matches!(self.cfg.action, FilterAction::Tarpit { .. });
        let delayed_before = if tarpit {
            passed_before.take_tarpitted()
        } else {
            Sends::default()
        };
        let repeat_tarpits = delayed_before.total();
        sends.tarpit_share.fill(0.0);
        sends.orphan_tarpit.fill(0.0);
        let human = sends.total();
        let physical = sends.orphaned.iter().sum::<f64>();
        let screened = human * self.cfg.false_positive_prob;
        let mut pass = sends.scaled(1.0 - self.cfg.false_positive_prob, 0.0);
        for visit in &mut pass.draw_visits {
            visit.tarpitted = false;
        }
        pass.merge(passed_before);
        pass.merge(inspected);
        add_counter(
            m,
            h.requests[FILTER_PASS],
            &mut self.counts[FILTER_PASS],
            (pass.total() - newly_solved).max(0.0),
        );
        self.queue(k, self.inspect, pass, client);
        let (ix, blocked, abandoned) = match self.cfg.action {
            FilterAction::Deny {} => (FILTER_DENY, screened, 0.0),
            FilterAction::Tarpit { .. } => {
                let screened = self.cfg.false_positive_prob;
                let mut tarpitted = sends.scaled_from(1.0 - screened, screened, 0.0, 0.0);
                tarpitted.tarpit_share.fill(1.0);
                tarpitted.orphan_tarpit = tarpitted.orphaned;
                for visit in &mut tarpitted.draw_visits {
                    visit.tarpitted = true;
                }
                tarpitted.merge(delayed_before);
                tarpitted.merge(delayed);
                self.queue(k, self.tarpit, tarpitted, client);
                (FILTER_TARPIT, 0.0, 0.0)
            }
            FilterAction::Challenge { abandon_prob, .. } => {
                let screened_share = self.cfg.false_positive_prob;
                let share = screened_share * (1.0 - abandon_prob) / PROBES as f64;
                let mut shared = None;
                for (j, dt) in self.challenge.into_iter().enumerate() {
                    let start = 1.0 - screened_share + j as f64 * share;
                    let delay_ns = (dt as u64).saturating_mul(self.dt_ns);
                    if share > 0.0 && self.transit.can_defer(&sends, delay_ns, client) {
                        if sends.human_total() > 0.0 {
                            let src = shared.get_or_insert_with(|| Rc::new(sends.clone()));
                            self.transit.pass_slice_after(
                                k,
                                self.dt_ns,
                                delay_ns,
                                (src, start, share, j),
                            );
                        }
                        continue;
                    }
                    let mut solved_human = sends.scaled_from(start, share, 0.0, 0.0);
                    solved_human.challenge[j] = solved_human.total();
                    self.queue(k, dt, solved_human, client);
                }
                let blocked = screened * abandon_prob;
                (FILTER_CHALLENGE, blocked, blocked)
            }
        };
        add_counter(
            m,
            h.requests[ix],
            &mut self.counts[ix],
            screened + repeat_tarpits + bot_screened,
        );
        add_counter(m, h.blocked_human, &mut self.counts[4], blocked);
        add_counter(m, h.blocked_bot, &mut self.counts[5], blocked_bots);
        add_counter(m, h.abandoned, &mut self.counts[6], abandoned);
        let blocked_human = if human > 0.0 {
            blocked * (1.0 - physical / human).clamp(0.0, 1.0)
        } else {
            0.0
        };
        (
            self.transit.take(k),
            [blocked_human, live_blocked_bots],
            self.transit.expired(k),
        )
    }

    fn screen_bots(&mut self, sends: &mut Sends) -> BotScreening {
        let bots = sends.take_bots();
        let mut result = BotScreening::default();
        result.inspected.bot_edge_s = bots.bot_edge_s;
        result.delayed.bot_edge_s = bots.bot_edge_s;
        for visit in bots.bot_visits {
            if !self.after_draw && visit.issued_share.is_some() {
                if visit.tarpitted {
                    result.delayed.add_bot(visit);
                } else {
                    result.inspected.add_bot(visit);
                }
                continue;
            }
            // Keep the screening thresholds fixed on the account's original cohort.
            let width = visit.cohort_to - visit.cohort_from;
            let detected = visit.cohort_from + width * (1.0 - self.cfg.detect_prob);
            if let Some(pass) = visit.clip(visit.from, detected) {
                result.inspected.add_bot(pass);
            }
            let Some(screened) = visit.clip(detected, visit.to) else {
                continue;
            };
            match self.cfg.action {
                FilterAction::Deny {} => result.blocked.push(screened),
                FilterAction::Tarpit { .. } => result.delayed.add_bot(BotVisit {
                    tarpitted: true,
                    ..screened
                }),
                FilterAction::Challenge { .. } => {
                    let solved = detected + width * self.cfg.detect_prob * self.solve_prob;
                    if let Some(pass) = screened.clip(screened.from, solved) {
                        let ranges = self
                            .cleared_bots
                            .entry((pass.origin, pass.account))
                            .or_default();
                        result.newly_solved += insert_range(ranges, pass.from..pass.to, |_| {});
                        result.inspected.add_bot(pass);
                    }
                    if let Some(blocked) = screened.clip(solved, screened.to) {
                        result.blocked.push(blocked);
                    }
                }
            }
        }
        result
    }

    fn queue(&mut self, k: usize, delay: usize, sends: Sends, client: &mut Client) {
        if sends.total() > 0.0 {
            self.transit.pass_after(
                k,
                self.dt_ns,
                (delay as u64).saturating_mul(self.dt_ns),
                sends,
                client,
            );
        }
    }
}

pub(super) struct Routes {
    pub(super) buyers: bool,
    pub(super) bots: bool,
    pub(super) routed_notices: bool,
    pub(super) defer_checkout: bool,
}

pub(super) struct Draw {
    tick: usize,
    expires_tick: usize,
    verify_at_checkout: bool,
    defer_checkout: bool,
    tokens: f64,
    notify: [u64; PROBES],
    entries: [f64; 3],
    ticket_mass: Option<f64>,
    ownership: Option<DrawOwnership>,
    bots: Option<Box<BotDraw>>,
    tarpitted_entries: f64,
    /// Mass-weighted tick of human entries, used as the first-send time on a standalone draw.
    entry_ticks: f64,
    selected_share: f64,
    clicks: Option<DrawClicks>,
    notices: BTreeMap<usize, DrawNotice>,
    counts: [Carry; 8],
    dt_ns: u64,
}

#[derive(Default)]
struct DrawNotice {
    sends: Sends,
    buyer_probes: Vec<usize>,
    bot_probes: Vec<usize>,
}

#[derive(Default)]
struct DrawOwnership {
    /// Accepted and forwarded buyer ranges, ordered and disjoint within each first-send tick.
    entries: Vec<Vec<Range<f64>>>,
    /// Indexed by first-send tick.
    forwarded: Vec<CheckoutRanges>,
    entrants: Vec<(DrawVisit, f64)>,
    tickets: Option<Tickets<usize>>,
    /// Tight token buckets need disjoint holders for subsequent physical debits.
    select_ranges: bool,
    track_checkout_visits: bool,
}

type BotRanges = BTreeMap<(usize, u32), Vec<Range<f64>>>;

#[derive(Default)]
struct BotDraw {
    entries: BotRanges,
    winners: BotRanges,
    checkout: BotCheckout,
    entrants: Vec<(BotVisit, f64)>,
    tickets: Option<Tickets<(usize, u32)>>,
}

#[derive(Default)]
struct CheckoutRanges {
    ranges: Vec<Range<f64>>,
    /// First-checkout time per disjoint range, sorted by start.
    first_s: Vec<(Range<f64>, f64)>,
    /// Newly recorded first-checkout times not yet in `first_s`; most origins never read them.
    pending: Vec<(Range<f64>, f64)>,
    track_visits: bool,
}

impl CheckoutRanges {
    /// Record a first checkout. Times arrive in non-decreasing order, so adjacent pieces
    /// from one tick fold together and the ordered map is only built if someone reads it.
    fn record(pending: &mut Vec<(Range<f64>, f64)>, range: Range<f64>, now_s: f64) {
        if let Some((last, at)) = pending.last_mut()
            && *at == now_s
            && last.end == range.start
        {
            last.end = range.end;
        } else {
            pending.push((range, now_s));
        }
    }

    fn settle(&mut self) {
        if self.pending.len() <= 4 {
            for piece in self.pending.drain(..) {
                let at = self
                    .first_s
                    .partition_point(|(range, _)| range.start < piece.0.start);
                self.first_s.insert(at, piece);
            }
        } else {
            self.first_s.append(&mut self.pending);
            // Pieces are disjoint, so sorting by start orders them.
            self.first_s.sort_by(|a, b| a.0.start.total_cmp(&b.0.start));
        }
    }

    fn forget(&mut self, from: f64, to: f64) {
        self.settle();
        self.ranges.clear();
        for (range, first) in std::mem::take(&mut self.first_s) {
            for kept in [
                range.start..range.end.min(from),
                range.start.max(to)..range.end,
            ] {
                if kept.start < kept.end {
                    insert_range(&mut self.ranges, kept.clone(), |_| {});
                    self.first_s.push((kept, first));
                }
            }
        }
    }

    /// Recorded ranges overlapping `from..to`, in ascending order.
    fn first_in(&mut self, from: f64, to: f64) -> impl Iterator<Item = &(Range<f64>, f64)> {
        self.settle();
        let lo = self.first_s.partition_point(|(range, _)| range.end <= from);
        self.first_s[lo..]
            .iter()
            .take_while(move |(range, _)| range.start < to)
    }
}

#[derive(Default)]
pub(super) struct BotCheckout {
    forwarded: BTreeMap<(usize, u32), CheckoutRanges>,
}

#[derive(Default)]
struct DrawBuyers {
    mass: f64,
    early_mass: f64,
    arrival_ticks: f64,
    tarpitted_mass: f64,
}

impl BotDraw {
    fn enter(&mut self, visit: BotVisit) -> f64 {
        let key = (visit.origin, visit.account);
        if let Some(tickets) = &mut self.tickets {
            tickets.add(key, visit.from, visit.to);
        }
        let entries = self.entries.entry(key).or_default();
        insert_range(entries, visit.from..visit.to, |part| {
            self.entrants.push((
                BotVisit {
                    from: part.start,
                    to: part.end,
                    ..visit
                },
                1.0,
            ));
        })
    }

    fn select_tickets(&mut self, total: f64, drawn: f64) -> f64 {
        let selection = self
            .tickets
            .take()
            .expect("duplicate ticket accounting")
            .draw(total, drawn);
        self.entrants = std::mem::take(&mut self.entrants)
            .into_iter()
            .flat_map(|(visit, _)| {
                selection
                    .parts((visit.origin, visit.account), visit.from, visit.to)
                    .map(move |(span, share)| {
                        (
                            BotVisit {
                                from: span.start,
                                to: span.end,
                                ..visit
                            },
                            share,
                        )
                    })
            })
            .collect();
        self.entrants
            .iter()
            .map(|(visit, share)| visit.mass() * share)
            .sum()
    }

    /// Winning ranges of a notice probe, recorded when the draw runs so revisits can find them;
    /// the notice's visits are cut when it is due (`issue`).
    fn record_winners(&mut self, probe: usize, selected: f64) {
        for (visit, share) in &self.entrants {
            let Some(part) = visit
                .slice(probe as f64 / PROBES as f64, 1.0 / PROBES as f64)
                .and_then(|part| part.slice(0.0, selected * share))
            else {
                continue;
            };
            let ranges = self.winners.entry((part.origin, part.account)).or_default();
            insert_range(ranges, part.from..part.to, |_| {});
        }
    }

    fn issue(&self, probe: usize, selected: f64, sends: &mut Sends) {
        for (visit, share) in &self.entrants {
            let Some(part) = visit
                .slice(probe as f64 / PROBES as f64, 1.0 / PROBES as f64)
                .and_then(|part| part.slice(0.0, selected * share))
            else {
                continue;
            };
            sends.bot_visits.push(BotVisit {
                issued_share: Some(1.0),
                timed_out: false,
                ..part
            });
        }
    }

    fn revisits(
        &mut self,
        sends: &mut Sends,
        k: usize,
        now_s: f64,
        live_token: bool,
        client: &mut Client,
        defer_checkout: bool,
    ) {
        let visits = std::mem::take(&mut sends.bot_visits);
        for visit in visits.iter().copied().filter(|v| v.issued_share.is_some()) {
            if live_token && defer_checkout {
                sends.bot_visits.push(visit);
            } else if live_token {
                self.checkout.forward(sends, visit, now_s, client);
            } else {
                client.bot_edge_response(k, Some(Outcome::Blocked), [visit]);
            }
        }
        for mut visit in visits.into_iter().filter(|v| v.issued_share.is_none()) {
            let winners = self
                .winners
                .get(&(visit.origin, visit.account))
                .map_or(&[][..], Vec::as_slice);
            let start = winners.partition_point(|range| range.end <= visit.from);
            for range in &winners[start..] {
                if range.start >= visit.to {
                    break;
                }
                if visit.from < range.start {
                    client.bot_edge_response(
                        k,
                        Some(Outcome::NotSelected),
                        [BotVisit {
                            to: range.start,
                            ..visit
                        }],
                    );
                }
                let part = BotVisit {
                    from: range.start.max(visit.from),
                    to: range.end.min(visit.to),
                    issued_share: Some(1.0),
                    ..visit
                };
                sends.lottery_bots += part.mass();
                if visit.timed_out {
                    sends.orphan_lottery_bots += part.mass();
                }
                if live_token && defer_checkout {
                    sends.bot_visits.push(part);
                } else if live_token {
                    self.checkout.forward(sends, part, now_s, client);
                } else {
                    client.bot_edge_response(k, Some(Outcome::Blocked), [part]);
                }
                visit.from = part.to;
            }
            if visit.from < visit.to {
                client.bot_edge_response(k, Some(Outcome::NotSelected), [visit]);
            }
        }
    }
}

impl BotCheckout {
    pub(super) fn direct(&mut self, sends: &mut Sends, now_s: f64, client: &Client) {
        let visits = std::mem::take(&mut sends.bot_visits);
        for &visit in &visits {
            self.forward(sends, visit, now_s, client);
        }
        sends.bot_visits = visits;
    }

    fn forward(&mut self, sends: &mut Sends, mut visit: BotVisit, now_s: f64, client: &Client) {
        let checkout = self
            .forwarded
            .entry((visit.origin, visit.account))
            .or_default();
        if visit.reset_checkout {
            checkout.forget(visit.from, visit.to);
            visit.reset_checkout = false;
        }
        // Room verification needs each physical request, including a notice for
        // an account that has already moved on after entering the draw.
        let track = !visit.timed_out
            && (client.has_room()
                || visit.issued_share.is_none()
                || client.bot_awaiting_checkout(visit));
        let mut age = 0.0;
        for (range, first) in checkout.first_in(visit.from, visit.to) {
            let from = range.start.max(visit.from);
            let to = range.end.min(visit.to);
            if from < to {
                age += (to - from) * (now_s - first);
                if track {
                    sends.bot_checkout_visits[1].push(BotVisit { from, to, ..visit });
                }
            }
        }
        let first = insert_range(&mut checkout.ranges, visit.from..visit.to, |part| {
            if track {
                sends.bot_checkout_visits[0].push(BotVisit {
                    from: part.start,
                    to: part.end,
                    ..visit
                });
            }
            CheckoutRanges::record(&mut checkout.pending, part, now_s);
        });
        let class = usize::from(visit.timed_out);
        sends.prior_bot_checkout[class] += (visit.mass() - first).max(0.0);
        sends.bot_checkout_age_s[class] += age;
    }
}

impl DrawOwnership {
    /// Ranges are indexed by first-send tick.
    fn ranges_of(entries: &mut Vec<Vec<Range<f64>>>, origin: usize) -> &mut Vec<Range<f64>> {
        if entries.len() <= origin {
            entries.resize_with(origin + 1, Vec::new);
        }
        &mut entries[origin]
    }

    fn enter(&mut self, visit: DrawVisit) -> f64 {
        if let Some(tickets) = &mut self.tickets {
            tickets.add(visit.origin, visit.from, visit.to);
        }
        let ranges = Self::ranges_of(&mut self.entries, visit.origin);
        insert_range(ranges, visit.from..visit.to, |range| {
            self.entrants.push((
                DrawVisit {
                    from: range.start,
                    to: range.end,
                    ..visit
                },
                1.0,
            ));
        })
    }

    /// A cohort enters as one slice per probe and tick, so its winners arrive as many touching
    /// pieces. Join those that agree on everything `issue` keeps; each notice probe then
    /// slices one range instead of one per piece.
    fn join_entrants(&mut self) {
        self.entrants
            .sort_by(|(a, _), (b, _)| a.origin.cmp(&b.origin).then(a.from.total_cmp(&b.from)));
        self.entrants
            .dedup_by(|(next, next_share), (last, last_share)| {
                let joins = last.origin == next.origin
                    && last_share.to_bits() == next_share.to_bits()
                    && (next.from - last.to).abs() <= 1e-12 * last.to.abs().max(1.0)
                    && last.early.to_bits() == next.early.to_bits()
                    && last.room_until_s.to_bits() == next.room_until_s.to_bits()
                    && last.tarpitted == next.tarpitted
                    && last.timed_out == next.timed_out
                    && last.first_checkout_s == next.first_checkout_s
                    && last.issued_share == next.issued_share;
                if joins {
                    last.to = last.to.max(next.to);
                }
                joins
            });
    }

    fn select_tickets(&mut self, total: f64, drawn: f64) -> DrawBuyers {
        let selection = self
            .tickets
            .take()
            .expect("duplicate ticket accounting")
            .draw(total, drawn);
        self.entrants = std::mem::take(&mut self.entrants)
            .into_iter()
            .flat_map(|(visit, _)| {
                selection
                    .parts(visit.origin, visit.from, visit.to)
                    .map(move |(span, share)| {
                        (
                            DrawVisit {
                                from: span.start,
                                to: span.end,
                                ..visit
                            },
                            share,
                        )
                    })
            })
            .collect();
        let mut stats = DrawBuyers::default();
        for (visit, share) in &self.entrants {
            let mass = visit.mass() * share;
            stats.mass += mass;
            stats.early_mass += mass * visit.early;
            stats.arrival_ticks += mass * visit.origin as f64;
            stats.tarpitted_mass += mass * f64::from(visit.tarpitted);
        }
        stats
    }

    fn forward(
        &mut self,
        visit: DrawVisit,
        live_token: bool,
        now_s: f64,
        late_primary: bool,
        outgoing: &mut Vec<DrawVisit>,
    ) -> f64 {
        if !live_token {
            return 0.0;
        }
        if self.forwarded.len() <= visit.origin {
            self.forwarded
                .resize_with(visit.origin + 1, CheckoutRanges::default);
        }
        let checkout = &mut self.forwarded[visit.origin];
        // Keep ordinary winner checkout pooled unless the cohort needs a shared bucket
        // balance or a pre-notice primary has reached checkout on its own.
        checkout.track_visits |= (self.select_ranges && self.track_checkout_visits) || late_primary;
        if checkout.track_visits {
            for (range, first) in checkout.first_in(visit.from, visit.to) {
                outgoing.push(DrawVisit {
                    from: range.start.max(visit.from),
                    to: range.end.min(visit.to),
                    replay: true,
                    first_checkout_s: Some(*first),
                    ..visit
                });
            }
        }
        insert_range(&mut checkout.ranges, visit.from..visit.to, |range| {
            if checkout.track_visits {
                outgoing.push(DrawVisit {
                    from: range.start,
                    to: range.end,
                    replay: false,
                    first_checkout_s: None,
                    ..visit
                });
            }
            if self.track_checkout_visits {
                CheckoutRanges::record(&mut checkout.pending, range, now_s);
            }
        })
    }

    fn pass_draw(
        &mut self,
        mut visit: DrawVisit,
        live_token: bool,
        now_s: f64,
        late_primary: bool,
        defer_checkout: bool,
        outgoing: &mut Vec<DrawVisit>,
    ) -> f64 {
        if !defer_checkout {
            return self.forward(visit, live_token, now_s, late_primary, outgoing);
        }
        if !live_token {
            return 0.0;
        }
        visit.replay = false;
        visit.first_checkout_s = None;
        outgoing.push(visit);
        visit.to - visit.from
    }

    fn finish_checkout(&mut self, sends: &mut Sends, now_s: f64, ready: bool) {
        sends.prior_checkout.fill(0.0);
        sends.first_lottery_click = 0.0;
        sends.orphaned.fill(0.0);
        sends.orphan_rooms.fill(0.0);
        sends.orphan_expiry.fill(0.0);
        sends.orphan_tarpit.fill(0.0);
        for visit in std::mem::take(&mut sends.draw_visits) {
            let mass = visit.mass();
            let fresh = if ready {
                self.forward(visit, true, now_s, false, &mut sends.draw_visits)
                    * visit.issued_share.unwrap_or(1.0)
            } else {
                // An expired token still gets a physical checkout rejection.
                sends.draw_visits.push(visit);
                mass
            }
            .min(mass);
            let repeat = mass - fresh;
            if visit.timed_out {
                sends.orphaned[0] += fresh;
                sends.orphaned[2] += repeat;
                if visit.room_until_s > 0.0 {
                    sends.orphan_rooms[0] += fresh;
                    sends.orphan_rooms[2] += repeat;
                    sends.orphan_expiry[0] += fresh * visit.room_until_s;
                    sends.orphan_expiry[2] += repeat * visit.room_until_s;
                }
                if visit.tarpitted {
                    sends.orphan_tarpit[0] += fresh;
                    sends.orphan_tarpit[2] += repeat;
                }
            } else if visit.try_ix == MAX_TRIES {
                sends.first_lottery_click += fresh;
            } else {
                sends.prior_checkout[visit.try_ix] += repeat;
            }
        }
        sends.orphan_lottery = sends.orphaned;
    }

    fn close_rejected_room_seats(
        &self,
        k: usize,
        visits: &[DrawVisit],
        live_token: bool,
        client: &mut Client,
    ) {
        for &visit in visits.iter().filter(|visit| {
            visit.room_until_s > 0.0 && visit.try_ix < MAX_TRIES && !visit.timed_out
        }) {
            if !live_token {
                client.close_draw_room_seat(k, visit);
            } else if visit.issued_share.is_none() {
                // Entries contain the disjoint winning ranges after selection.
                let winners = self
                    .entries
                    .get(visit.origin)
                    .map_or(&[][..], Vec::as_slice);
                let start = winners.partition_point(|span| span.end <= visit.from);
                let mut from = visit.from;
                for span in &winners[start..] {
                    if span.start >= visit.to {
                        break;
                    }
                    if from < span.start {
                        client.close_draw_room_seat(
                            k,
                            DrawVisit {
                                from,
                                to: span.start,
                                ..visit
                            },
                        );
                    }
                    from = span.end;
                }
                if from < visit.to {
                    client.close_draw_room_seat(k, DrawVisit { from, ..visit });
                }
            }
        }
    }

    /// Winning ranges of a notice probe, recorded when the draw runs so revisits can intersect
    /// them; the notice's visits are cut when it is due (`issue`).
    fn record_winners(&mut self, probe: usize, selected: f64) {
        for (visit, share) in &self.entrants {
            if let Some(winner) = visit
                .slice(probe as f64 / PROBES as f64, 1.0 / PROBES as f64)
                .and_then(|part| part.slice(0.0, selected * share))
            {
                let entries = Self::ranges_of(&mut self.entries, winner.origin);
                insert_range(entries, winner.from..winner.to, |_| {});
            }
        }
    }

    fn issue(&self, probe: usize, selected: f64, due: usize, sends: &mut Sends) {
        for (visit, share) in &self.entrants {
            let Some(mut part) = visit.slice(probe as f64 / PROBES as f64, 1.0 / PROBES as f64)
            else {
                continue;
            };
            let mut density = selected;
            if self.select_ranges {
                let Some(winner) = part.slice(0.0, selected * share) else {
                    continue;
                };
                part = winner;
                density = 1.0;
            }
            sends.draw_visits.push(DrawVisit {
                try_ix: 0,
                sent_tick: due,
                replay: false,
                timed_out: false,
                issued_share: Some(density),
                ..part
            });
        }
    }

    /// Resolve original requests against the draw and track their checkout ownership.
    fn revisits(
        &mut self,
        sends: &mut Sends,
        selected: f64,
        live_token: bool,
        now_s: f64,
        defer_checkout: bool,
    ) -> Sends {
        let selected = if self.select_ranges { 1.0 } else { selected };
        let visits = std::mem::take(&mut sends.draw_visits);
        if self.track_checkout_visits {
            // The checkout separates fresh work from lottery replays using prior_checkout.
            for a in 0..MAX_TRIES {
                sends.full[a] += std::mem::take(&mut sends.replay[a]);
            }
            sends.orphaned[0] += std::mem::take(&mut sends.orphaned[1]);
            sends.orphan_lottery[0] += std::mem::take(&mut sends.orphan_lottery[1]);
            sends.orphan_tarpit[0] += std::mem::take(&mut sends.orphan_tarpit[1]);
        }
        // Known token holders win ties with ordinary visits in the same tick.
        for visit in visits.iter().copied().filter(|v| v.issued_share.is_some()) {
            let issued = visit.issued_share.unwrap_or_default();
            let fresh = (issued
                * self.pass_draw(
                    visit,
                    live_token,
                    now_s,
                    false,
                    defer_checkout,
                    &mut sends.draw_visits,
                ))
            .min(visit.mass());
            let repeat = (visit.mass() - fresh).max(0.0);
            if visit.try_ix == MAX_TRIES {
                if visit.timed_out {
                    sends.orphaned[2] = (sends.orphaned[2] - fresh).max(0.0);
                    sends.orphan_lottery[2] = (sends.orphan_lottery[2] - fresh).max(0.0);
                    sends.orphaned[0] += fresh;
                    sends.orphan_lottery[0] += fresh;
                } else {
                    sends.first_lottery_click += fresh;
                }
                continue;
            }
            if visit.timed_out {
                sends.orphaned[0] = (sends.orphaned[0] - repeat).max(0.0);
                sends.orphan_lottery[0] = (sends.orphan_lottery[0] - repeat).max(0.0);
                sends.orphaned[2] += repeat;
                sends.orphan_lottery[2] += repeat;
            } else if visit.try_ix < MAX_TRIES {
                sends.prior_checkout[visit.try_ix] += repeat;
            }
        }
        let mut revisits = Sends {
            early: sends.early,
            age_s: sends.age_s,
            edge_s: sends.edge_s,
            held_s: sends.held_s,
            refresh_used: sends.refresh_used,
            refresh_suppressed: sends.refresh_suppressed,
            suppressed_refresh_used: sends.suppressed_refresh_used,
            ..Sends::default()
        };
        let mut tarpitted_primaries = [0.0; MAX_TRIES];
        let mut edge_work = 0.0;
        let mut eligible = Vec::new();
        for visit in visits.into_iter().filter(|v| v.issued_share.is_none()) {
            let Some(entered) = self.entries.get(visit.origin) else {
                continue;
            };
            eligible.clear();
            let start = entered.partition_point(|range| range.end <= visit.from);
            for range in &entered[start..] {
                if range.start >= visit.to {
                    break;
                }
                eligible.push(DrawVisit {
                    from: visit.from.max(range.start),
                    to: visit.to.min(range.end),
                    ..visit
                });
            }
            for part in &eligible {
                let mass = part.mass() * selected;
                let primary = self.track_checkout_visits && part.try_ix < MAX_TRIES;
                let checkout = DrawVisit {
                    try_ix: if primary { part.try_ix } else { MAX_TRIES },
                    issued_share: Some(selected),
                    ..*part
                };
                let fresh = (self.pass_draw(
                    checkout,
                    live_token,
                    now_s,
                    primary && !part.timed_out,
                    defer_checkout,
                    &mut revisits.draw_visits,
                ) * selected)
                    .min(mass);
                if part.timed_out {
                    revisits.orphaned[0] += fresh;
                    revisits.orphaned[2] += mass - fresh;
                } else if primary {
                    let a = part.try_ix;
                    revisits.full[a] += mass;
                    revisits.prior_checkout[a] += (mass - fresh).max(0.0);
                    tarpitted_primaries[a] += mass * f64::from(part.tarpitted);
                } else {
                    revisits.double_click += mass;
                    revisits.first_lottery_click += fresh;
                    edge_work += mass * sends.edge_s[part.try_ix];
                }
            }
        }
        for (a, mass) in revisits.full.into_iter().enumerate() {
            if mass > 0.0 {
                revisits.lottery_share[a] = 1.0;
                revisits.tarpit_share[a] = tarpitted_primaries[a] / mass;
            }
        }
        if revisits.double_click > 0.0 {
            revisits.edge_s[MAX_TRIES] = edge_work / revisits.double_click;
            revisits.lottery_share[MAX_TRIES] = 1.0;
        }
        revisits.orphan_lottery = revisits.orphaned;
        revisits
    }
}

struct DrawClicks {
    probability: f64,
    delays: Delays,
    horizon: usize,
    /// Entered click mass and its early component, then click mass from late buyers.
    pending: BTreeMap<usize, [f64; 3]>,
}

impl DrawClicks {
    fn schedule(&mut self, k: usize, first: f64, early: f64, entered: bool) {
        if first <= 0.0 {
            return;
        }
        for &(delay, weight) in &self.delays {
            let at = k.saturating_add(delay);
            if at < self.horizon {
                let mass = first * self.probability * weight;
                let due = self.pending.entry(at).or_default();
                if entered {
                    due[0] += mass;
                    due[1] += mass * early;
                } else {
                    due[2] += mass;
                }
            }
        }
    }
}

impl Draw {
    pub(super) fn open(&self, k: usize) -> bool {
        k < self.tick
    }

    pub(super) fn entry_deadline(&self) -> Option<usize> {
        self.ownership.as_ref().map(|_| self.tick)
    }

    pub(super) fn tracks_checkout_visits(&self) -> bool {
        self.ownership
            .as_ref()
            .is_some_and(|ownership| ownership.track_checkout_visits)
    }

    pub(super) fn new(
        cfg: &LotteryConfig,
        dt_ns: u64,
        scenario: &Scenario,
        horizon: usize,
        track_buyer_buckets: bool,
        routes: Routes,
    ) -> Self {
        let entry_ns = u64::from(cfg.entry_window_ms) * MS;
        let ttl_ns = u64::from(cfg.token_ttl_ms) * MS;
        Self {
            tick: ticks(entry_ns, dt_ns),
            expires_tick: ticks(entry_ns + ttl_ns, dt_ns),
            verify_at_checkout: cfg.verify_at_checkout,
            defer_checkout: routes.defer_checkout,
            tokens: f64::from(cfg.tokens),
            notify: std::array::from_fn(|j| {
                (quantile_s(&cfg.notify, probe_u(8, j)) * 1e9).round() as u64
            }),
            entries: [0.0; 3],
            ticket_mass: (!cfg.dedupe).then_some(0.0),
            ownership: (routes.buyers && routes.routed_notices).then(|| DrawOwnership {
                select_ranges: routes.defer_checkout || track_buyer_buckets || !cfg.dedupe,
                track_checkout_visits: routes.defer_checkout
                    || track_buyer_buckets
                    || scenario.buyers.retry.max_attempts > 1,
                tickets: (!cfg.dedupe).then(Tickets::new),
                ..DrawOwnership::default()
            }),
            bots: routes.bots.then(|| {
                Box::new(BotDraw {
                    tickets: (!cfg.dedupe).then(Tickets::new),
                    ..BotDraw::default()
                })
            }),
            tarpitted_entries: 0.0,
            entry_ticks: 0.0,
            selected_share: 0.0,
            clicks: (routes.buyers
                && !routes.routed_notices
                && scenario.buyers.double_click_prob > 0.0)
                .then(|| DrawClicks {
                    probability: scenario.buyers.double_click_prob,
                    delays: delays(double_click_s(scenario), dt_ns as f64 / 1e9),
                    horizon,
                    pending: BTreeMap::new(),
                }),
            notices: BTreeMap::new(),
            counts: Default::default(),
            dt_ns,
        }
    }

    pub(super) fn schedules_clicks(&self) -> bool {
        self.clicks.is_some()
    }

    pub(super) fn finish_checkout(&mut self, k: usize, sends: &mut Sends, client: &Client) {
        if !self.defer_checkout {
            return;
        }
        let now_s = (k as u64 * self.dt_ns) as f64 / 1e9;
        let ready = !self.verify_at_checkout || k < self.expires_tick;
        if let Some(ownership) = &mut self.ownership {
            ownership.finish_checkout(sends, now_s, ready);
        }
        if let Some(bots) = &mut self.bots {
            if ready {
                bots.checkout.direct(sends, now_s, client);
            } else {
                sends.bot_checkout_visits[0].extend(sends.bot_visits.iter().copied().filter(
                    |visit| {
                        !visit.timed_out
                            && (client.has_room() || client.bot_awaiting_checkout(*visit))
                    },
                ));
            }
        }
    }

    pub(super) fn state_bits(&self, bits: &mut Vec<u64>) {
        bits.extend(self.entries.map(f64::to_bits));
        bits.extend(self.ticket_mass.map(f64::to_bits));
        bits.extend(self.counts.iter().map(|c| c.total().to_bits()));
    }

    pub(super) fn take_notices(&mut self, k: usize, m: &mut Metrics, h: LotteryHandles) -> Sends {
        if k == self.tick {
            self.draw(k, m, h);
        }
        let Some(mut notice) = self.notices.remove(&k) else {
            return Sends::default();
        };
        if let Some(ownership) = &mut self.ownership {
            for probe in notice.buyer_probes {
                ownership.issue(probe, self.selected_share, k, &mut notice.sends);
            }
            if self.notices.is_empty() {
                ownership.entrants = Vec::new();
            }
        }
        if let Some(bots) = &mut self.bots {
            for probe in notice.bot_probes {
                bots.issue(probe, self.selected_share, &mut notice.sends);
            }
            if self.notices.is_empty() {
                bots.entrants = Vec::new();
            }
        }
        notice.sends
    }

    pub(super) fn step(
        &mut self,
        k: usize,
        mut sends: Sends,
        notices_routed: bool,
        client: &mut Client,
        m: &mut Metrics,
        h: LotteryHandles,
    ) -> (Sends, [f64; 2], [f64; 2]) {
        let entry_early = sends.early;
        let mut notified = if notices_routed {
            Sends::default()
        } else {
            self.take_notices(k, m, h)
        };
        if let Some(clicks) = &mut self.clicks {
            clicks.schedule(k, sends.full[0], sends.early, k < self.tick);
            let [entered, early, late] = clicks.pending.remove(&k).unwrap_or_default();
            let mass = entered + late;
            if mass > 0.0 {
                let mut due = Sends {
                    double_click: mass,
                    early: early / mass,
                    ..Sends::default()
                };
                due.lottery_share[MAX_TRIES] = self.selected_share * entered / mass;
                let after_click = self
                    .notify
                    .iter()
                    .filter(|&&ns| self.tick.saturating_add(ticks(ns, self.dt_ns)) > k)
                    .count();
                due.first_lottery_click =
                    self.selected_share * entered * after_click as f64 / PROBES as f64;
                sends.merge(due);
            }
        }
        let total = sends.total();
        let physical = sends.orphaned.iter().sum::<f64>();
        let live_bots = sends.live_bots();
        if k < self.tick {
            let tickets = self.ticket_mass.as_mut().map(|total| {
                let entered = sends.draw_visits.iter().map(|v| v.mass()).sum::<f64>()
                    + sends.bot_visits.iter().map(|v| v.mass()).sum::<f64>();
                *total += entered;
                entered
            });
            let first = if let Some(ownership) = &mut self.ownership {
                let mut first = 0.0;
                for visit in sends.draw_visits {
                    let added = ownership.enter(visit);
                    first += added;
                    self.entries[0] += added * visit.early;
                    self.entries[1] += added * (1.0 - visit.early);
                    self.entry_ticks += added * visit.origin as f64;
                    if visit.tarpitted {
                        self.tarpitted_entries += added;
                    }
                }
                first
            } else {
                let first = sends.full[0];
                self.entries[0] += first * entry_early;
                self.entries[1] += first * (1.0 - entry_early);
                self.entry_ticks += first * k as f64;
                first
            };
            let bot_entries = self.bots.as_mut().map_or(0.0, |bots| {
                sends
                    .bot_visits
                    .iter()
                    .copied()
                    .map(|visit| bots.enter(visit))
                    .sum()
            });
            self.entries[2] += bot_entries;
            client.bot_edge_response(k, Some(Outcome::Entered), sends.bot_visits);
            add_counter(m, h.requests[0], &mut self.counts[0], total);
            add_counter(
                m,
                h.entries,
                &mut self.counts[4],
                tickets.unwrap_or(first + bot_entries),
            );
            return (
                Sends::default(),
                [(total - sends.bot - physical).max(0.0), live_bots],
                [0.0; 2],
            );
        }
        let live_token = k < self.expires_tick;
        if client.has_room()
            && let Some(ownership) = &self.ownership
        {
            ownership.close_rejected_room_seats(k, &sends.draw_visits, live_token, client);
        }
        if let Some(bots) = &mut self.bots {
            let now_s = k as f64 * self.dt_ns as f64 / 1e9;
            bots.revisits(
                &mut notified,
                k,
                now_s,
                live_token,
                client,
                self.defer_checkout,
            );
            bots.revisits(
                &mut sends,
                k,
                now_s,
                live_token,
                client,
                self.defer_checkout,
            );
        }
        let revisits = self
            .ownership
            .as_mut()
            .map_or_else(Sends::default, |ownership| {
                ownership.revisits(
                    &mut sends,
                    self.selected_share,
                    live_token,
                    k as f64 * self.dt_ns as f64 / 1e9,
                    self.defer_checkout,
                )
            });
        client.track_draw_primaries(&revisits.draw_visits);
        let mut expired = [0.0; 2];
        let mut rejected = 0.0;
        for (a, (full, replay)) in sends.full.iter_mut().zip(&mut sends.replay).enumerate() {
            let selected = sends.lottery_share[a].clamp(0.0, 1.0);
            rejected += (*full + *replay) * (1.0 - selected);
            *full *= selected;
            *replay *= selected;
        }
        let selected = sends.lottery_share[MAX_TRIES].clamp(0.0, 1.0);
        rejected += sends.double_click * (1.0 - selected);
        sends.double_click *= selected;
        sends.lottery_share.fill(1.0);
        let bots = (sends.bot - sends.lottery_bots).max(0.0);
        sends.bot -= bots;
        sends.orphan_bots = sends.orphan_bots.min(sends.orphan_lottery_bots);
        let rejected_live_bots = (live_bots - sends.live_bots()).max(0.0);
        for (all, issued) in sends.orphaned.iter_mut().zip(sends.orphan_lottery) {
            *all = all.min(issued);
        }
        let admitted_physical: f64 = sends.orphaned.iter().sum();
        let revisit_physical: f64 = revisits.orphaned.iter().sum();
        let issued_physical = admitted_physical + revisit_physical;
        let rejected_physical = (physical - issued_physical).max(0.0);
        rejected = (rejected - revisits.double_click - revisits.full.iter().sum::<f64>()).max(0.0);
        sends.merge(revisits);
        sends.challenge = [0.0; PROBES];
        sends.merge(notified);
        let mut expired_physical = 0.0;
        if k >= self.expires_tick {
            expired[0] += (sends.total() - sends.bot - issued_physical).max(0.0);
            expired[1] += sends.live_bots();
            expired_physical = issued_physical + sends.orphan_bots;
            sends = Sends::default();
        }
        add_counter(m, h.requests[1], &mut self.counts[1], sends.total());
        add_counter(
            m,
            h.requests[2],
            &mut self.counts[2],
            rejected + bots + rejected_physical,
        );
        add_counter(
            m,
            h.requests[3],
            &mut self.counts[3],
            expired.iter().sum::<f64>() + expired_physical,
        );
        (sends, [rejected, rejected_live_bots], expired)
    }

    fn draw(&mut self, k: usize, m: &mut Metrics, h: LotteryHandles) {
        let total = self
            .ticket_mass
            .unwrap_or_else(|| self.entries.iter().sum());
        if total <= 0.0 {
            return;
        }
        let won = total.min(self.tokens);
        let (human, bot, buyers) = if self.ticket_mass.is_some() {
            let buyers = self
                .ownership
                .as_mut()
                .expect("duplicate tickets need buyer ranges")
                .select_tickets(total, won);
            let bot = self
                .bots
                .as_mut()
                .map_or(0.0, |bots| bots.select_tickets(total, won));
            // Each entrant now carries its own chance of receiving a notice.
            self.selected_share = 1.0;
            (buyers.mass, bot, buyers)
        } else {
            self.selected_share = won / total;
            let bot = won * self.entries[2] / total;
            (
                won - bot,
                bot,
                DrawBuyers {
                    mass: self.entries[0] + self.entries[1],
                    early_mass: self.entries[0],
                    arrival_ticks: self.entry_ticks,
                    tarpitted_mass: self.tarpitted_entries,
                },
            )
        };
        let (early, mean_entry, tarpitted) = if buyers.mass > 0.0 {
            (
                buyers.early_mass / buyers.mass,
                buyers.arrival_ticks / buyers.mass,
                (buyers.tarpitted_mass / buyers.mass).clamp(0.0, 1.0),
            )
        } else {
            (0.0, 0.0, 0.0)
        };
        add_counter(m, h.issued_human, &mut self.counts[5], human);
        add_counter(m, h.issued_bot, &mut self.counts[6], bot);
        add_counter(m, h.losers, &mut self.counts[7], total - won);
        if let Some(ownership) = &mut self.ownership
            && ownership.select_ranges
        {
            // After selection, ordinary revisits intersect only the winning ranges.
            ownership.entries.clear();
        }
        if let Some(ownership) = &mut self.ownership {
            ownership.join_entrants();
        }
        for (probe, ns) in self.notify.into_iter().enumerate() {
            let due = k.saturating_add(ticks(ns, self.dt_ns));
            let notice = self.notices.entry(due).or_default();
            let sends = &mut notice.sends;
            sends.early = early;
            sends.full[0] += human / PROBES as f64;
            sends.lottery_share[0] = 1.0;
            if let Some(ownership) = &mut self.ownership {
                if ownership.select_ranges {
                    // Revisits need the explicit winning ranges before notices arrive.
                    ownership.record_winners(probe, self.selected_share);
                }
                notice.buyer_probes.push(probe);
            }
            sends.tarpit_share[0] = tarpitted;
            sends.age_s[0] = (due as f64 - mean_entry) * self.dt_ns as f64 / 1e9;
            sends.bot += bot / PROBES as f64;
            sends.lottery_bots = sends.bot;
            if let Some(bots) = &mut self.bots {
                bots.record_winners(probe, self.selected_share);
                notice.bot_probes.push(probe);
            }
            if let Some(clicks) = &self.clicks {
                let first: f64 = clicks
                    .pending
                    .range(..due.min(self.expires_tick))
                    .map(|(_, due_clicks)| due_clicks[0])
                    .sum();
                sends.prior_checkout[0] += first * self.selected_share / PROBES as f64;
            }
        }
        if let Some(bots) = &mut self.bots {
            bots.entries.clear();
        }
    }
}

fn insert_range(
    ranges: &mut Vec<Range<f64>>,
    visit: Range<f64>,
    mut piece: impl FnMut(Range<f64>),
) -> f64 {
    let start = ranges.partition_point(|range| range.end < visit.start);
    let end = start + ranges[start..].partition_point(|range| range.start <= visit.end);
    if start == end {
        let added = visit.end - visit.start;
        piece(visit.clone());
        ranges.insert(start, visit);
        return added;
    }
    let mut cursor = visit.start;
    let mut added = 0.0;
    for range in &ranges[start..end] {
        if cursor < range.start {
            piece(cursor..range.start);
            added += range.start - cursor;
        }
        cursor = cursor.max(range.end);
    }
    if cursor < visit.end {
        piece(cursor..visit.end);
        added += visit.end - cursor;
    }
    if added > 0.0 {
        let from = ranges[start].start.min(visit.start);
        let to = ranges[end - 1].end.max(visit.end);
        ranges.splice(start..end, std::iter::once(from..to));
    }
    added
}
