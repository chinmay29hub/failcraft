//! Fluid edge stages in front of the checkout.

mod draw;
mod limit;
mod origin;
mod room_tickets;
mod transit;

use std::collections::{BTreeMap, VecDeque};

use failcraft_engine_core::{CounterId, Metrics};
use failcraft_engine_flow::dist::mean_s;
use failcraft_engine_flow::series::{Carry, Chunk, Fifo};
use failcraft_schema::{
    CdnConfig, RateAlgorithm, RateLimiterConfig, RateScope, RoomMode, Scenario, WaitingRoomConfig,
};

use super::client::{Client, MAX_TRIES, Sends};
use super::faults::Timeline;
use super::server::add_counter;
use crate::edge::cdn::{Get, Page};
use crate::edge::room::allowed;
use crate::entities::Outcome;
use crate::metrics::{CdnHandles, EdgeHandles, Handles, WaitingRoomHandles};
use crate::model::MS;
use crate::validate::{EdgeCfg, Topology};
pub(super) use room_tickets::RoomTickets;
use room_tickets::{HeldExpiry, RoomVisit, room_sends, take_visits};
use transit::Transit;

fn ticks(ns: u64, dt_ns: u64) -> usize {
    usize::try_from(ns.div_ceil(dt_ns)).unwrap_or(usize::MAX)
}

pub(super) struct Edge {
    stages: Vec<(usize, Stage)>,
    /// Lengths of the buyer-only and bot-only sections before their shared suffix.
    prefixes: [usize; 2],
    room: bool,
    draw_stage: Option<usize>,
    route_lottery_notices: bool,
    direct_bots: Option<Box<draw::BotCheckout>>,
    missing_token: [bool; 2],
    track_buyer_visits: bool,
    dt_ns: u64,
    challenge_ticks: Option<[usize; failcraft_engine_flow::dist::PROBES]>,
}

pub(super) fn buyer_bucket_needs_tracking(
    cfg: &RateLimiterConfig,
    scenario: &Scenario,
    uses_draw: bool,
) -> bool {
    matches!(cfg.scope, RateScope::PerClient {})
        && (cfg.algorithm != RateAlgorithm::TokenBucket
            || cfg.burst
                < scenario.buyers.retry.max_attempts
                    + u32::from(scenario.buyers.double_click_prob > 0.0)
                    + scenario.buyers.refresh.as_ref().map_or(0, |cfg| cfg.max)
                    + u32::from(uses_draw))
}

pub(super) fn buyer_has_secondary(scenario: &Scenario) -> bool {
    scenario.buyers.double_click_prob > 0.0
        || scenario
            .buyers
            .refresh
            .as_ref()
            .is_some_and(|refresh| refresh.max > 0)
}

enum Stage {
    Cdn(Box<Cdn>),
    Room(Box<Room>),
    Filter(draw::Filter),
    Limiter(limit::Limiter, Option<usize>),
    Draw(draw::Draw),
}

impl Edge {
    pub(super) fn new(
        topo: &Topology,
        scenario: &Scenario,
        dt_ns: u64,
        horizon: usize,
        timed_edge: bool,
    ) -> Self {
        let open_ns = scenario
            .sale
            .as_ref()
            .map_or(0, |s| u64::from(s.start_ms) * MS);
        let timeout_s = timed_edge.then_some(f64::from(scenario.buyers.timeout_ms) / 1e3);
        let buyer_hops = &topo.chains[0].hops;
        let bot_hops = &topo.chains[1].hops;
        let prefixes = if scenario.bots.is_some() && buyer_hops != bot_hops {
            if let Some(buyers) = buyer_hops.iter().position(|ix| bot_hops.contains(ix)) {
                let bots = bot_hops
                    .iter()
                    .position(|ix| *ix == buyer_hops[buyers])
                    .expect("joining edge is on the bot path");
                [buyers, bots]
            } else {
                [buyer_hops.len(), bot_hops.len()]
            }
        } else {
            [0, 0]
        };
        let positions = super::draw_positions(topo);
        let [buyer_draw, bot_draw] = positions;
        let draw_index = buyer_draw
            .map(|pos| buyer_hops[pos])
            .or_else(|| bot_draw.map(|pos| bot_hops[pos]));
        let draw_config = draw_index.map(|ix| match &topo.edges[ix].cfg {
            EdgeCfg::Lottery(cfg) => cfg,
            _ => unreachable!("draw position is a lottery"),
        });
        let has_draw_suffix = [buyer_hops, bot_hops]
            .into_iter()
            .zip(positions)
            .any(|(hops, draw)| draw.is_some_and(|pos| pos + 1 < hops.len()));
        let has_draw = draw_config.is_some();
        let bypass_draw = scenario.bots.is_some() && positions.iter().any(Option::is_none);
        let missing_token = positions
            .map(|draw| draw.is_none() && draw_config.is_some_and(|cfg| cfg.verify_at_checkout));
        let route_lottery_notices = draw_config
            .is_some_and(|cfg| !cfg.dedupe || bypass_draw || buyer_hops.len() + prefixes[1] > 1);
        let track_buyer_buckets = buyer_hops.iter().any(|&ix| {
            matches!(&topo.edges[ix].cfg, EdgeCfg::RateLimiter(cfg)
                if buyer_bucket_needs_tracking(cfg, scenario, buyer_draw.is_some()))
        });
        let room_at = buyer_hops
            .iter()
            .position(|&ix| matches!(topo.edges[ix].cfg, EdgeCfg::WaitingRoom(_)));
        let room = room_at.is_some()
            || (scenario.bots.is_some()
                && bot_hops
                    .iter()
                    .any(|&ix| matches!(topo.edges[ix].cfg, EdgeCfg::WaitingRoom(_))));
        let room_with_bots = room && scenario.bots.is_some();
        let room_with_draw = room && has_draw;
        let shared_room_limiter = room && buyer_hops.iter().any(|&ix| {
            matches!(&topo.edges[ix].cfg, EdgeCfg::RateLimiter(cfg) if !matches!(cfg.scope, RateScope::PerClient {}))
        });
        // A refresh sent in upstream transit may reach the room before or after
        // the original request gets a seat. Both visits need the same ticket.
        let downstream_room_refresh = room_at.is_some_and(|hop| hop > 0)
            && scenario
                .buyers
                .refresh
                .as_ref()
                .is_some_and(|refresh| refresh.max > 0);
        let track_room_sessions =
            shared_room_limiter || downstream_room_refresh || room_with_bots || room_with_draw;
        let stages: Vec<_> = buyer_hops[..prefixes[0]]
            .iter()
            .chain(&bot_hops[..prefixes[1]])
            .chain(&buyer_hops[prefixes[0]..])
            .map(|&ix| {
                let stage =
                    match &topo.edges[ix].cfg {
                        EdgeCfg::Cdn(cfg) => Stage::Cdn(Box::new(Cdn::new(cfg, dt_ns, timeout_s))),
                        EdgeCfg::WaitingRoom(cfg) => Stage::Room(Box::new(Room::new(
                            cfg,
                            open_ns,
                            dt_ns,
                            scenario.buyers.patience_ms,
                            timed_edge,
                            track_room_sessions
                                || (track_buyer_buckets && buyer_has_secondary(scenario)),
                            room_with_bots || room_with_draw,
                        ))),
                        EdgeCfg::BotFilter(cfg) => {
                            let solve = scenario.bots.as_ref().map_or(0.0, |bot| bot.solve_prob);
                            let after_draw = [buyer_hops, bot_hops].into_iter().zip(positions).any(
                                |(hops, pos)| pos.is_some_and(|pos| hops[pos + 1..].contains(&ix)),
                            );
                            Stage::Filter(draw::Filter::new(
                                cfg, solve, dt_ns, timeout_s, after_draw,
                            ))
                        }
                        EdgeCfg::RateLimiter(cfg) => Stage::Limiter(
                            limit::Limiter::new(
                                cfg,
                                timeout_s,
                                dt_ns,
                                track_buyer_buckets && buyer_hops.contains(&ix),
                                matches!(cfg.scope, RateScope::PerClient {})
                                    && bot_hops.contains(&ix)
                                    && scenario.bots.as_ref().is_some_and(|bots| {
                                        cfg.algorithm != RateAlgorithm::TokenBucket
                                            || cfg.burst <= bots.attempts_per_account
                                    }),
                            ),
                            topo.edges[ix].backend,
                        ),
                        EdgeCfg::Lottery(cfg) => Stage::Draw(draw::Draw::new(
                            cfg,
                            dt_ns,
                            scenario,
                            horizon,
                            track_buyer_buckets,
                            draw::Routes {
                                buyers: buyer_draw.is_some(),
                                bots: bot_draw.is_some(),
                                routed_notices: route_lottery_notices,
                                defer_checkout: has_draw_suffix || room_with_draw,
                            },
                        )),
                    };
                (ix, stage)
            })
            .collect();
        let challenge_ticks = stages.iter().find_map(|(ix, stage)| match stage {
            Stage::Filter(f) if buyer_hops.contains(ix) => Some(f.challenge),
            _ => None,
        });
        Self {
            draw_stage: stages
                .iter()
                .position(|(_, stage)| matches!(stage, Stage::Draw(_))),
            stages,
            prefixes,
            room,
            route_lottery_notices,
            direct_bots: (scenario.bots.is_some() && bot_draw.is_none() && !missing_token[1])
                .then(Box::default),
            missing_token,
            track_buyer_visits: track_buyer_buckets || track_room_sessions,
            dt_ns,
            challenge_ticks,
        }
    }

    pub(super) fn has_room(&self) -> bool {
        self.room
    }

    pub(super) fn tracks_room_tickets(&self) -> bool {
        self.stages
            .iter()
            .any(|(_, stage)| matches!(stage, Stage::Room(room) if room.tickets.is_some()))
    }

    pub(super) fn verified_room_tickets(&self) -> Option<&RoomTickets> {
        self.stages.iter().find_map(|(_, stage)| match stage {
            Stage::Room(room) if room.cfg.verify_at_checkout => room.tickets.as_deref(),
            _ => None,
        })
    }

    pub(super) fn tracks_buyer_visits(&self) -> bool {
        self.track_buyer_visits
    }

    pub(super) fn draw_schedules_clicks(&self) -> bool {
        self.stages
            .iter()
            .any(|(_, stage)| matches!(stage, Stage::Draw(draw) if draw.schedules_clicks()))
    }

    pub(super) fn draw_entry_deadline(&self) -> Option<usize> {
        if self.route_lottery_notices
            && let Some((_, Stage::Draw(draw))) = self.draw_stage.and_then(|ix| self.stages.get(ix))
        {
            draw.entry_deadline()
        } else {
            None
        }
    }

    pub(super) fn tracks_draw_checkout_visits(&self) -> bool {
        matches!(self.draw_stage.and_then(|ix| self.stages.get(ix)),
            Some((_, Stage::Draw(draw))) if draw.tracks_checkout_visits())
    }

    pub(super) fn state_bits(&self, bits: &mut Vec<u64>) {
        for (_, stage) in &self.stages {
            match stage {
                Stage::Cdn(cdn) => {
                    bits.extend([
                        cdn.page.expires_ns,
                        cdn.page.stale_until_ns,
                        cdn.fetch_done.map_or(u64::MAX, |t| t as u64),
                        cdn.waiters.total().to_bits(),
                    ]);
                    if let Some(origin) = &cdn.origin {
                        origin.state_bits(bits);
                    }
                }
                Stage::Room(room) => bits.extend([
                    room.waiting.to_bits(),
                    room.sessions.to_bits(),
                    room.admitted.total().to_bits(),
                    room.reserved.to_bits(),
                    room.synced_used.to_bits(),
                ]),
                Stage::Draw(draw) => draw.state_bits(bits),
                Stage::Limiter(limiter, _) => limiter.state_bits(bits),
                Stage::Filter(_) => {}
            }
        }
    }

    pub(super) fn step(
        &mut self,
        k: usize,
        mut sends: Sends,
        client: &mut Client,
        faults: &Timeline,
        m: &mut Metrics,
        h: &Handles,
    ) -> Sends {
        if self.route_lottery_notices
            && let Some((ix, Stage::Draw(draw))) =
                self.draw_stage.and_then(|ix| self.stages.get_mut(ix))
            && let EdgeHandles::Lottery(lh) = h.edges[*ix]
        {
            let mut notices = draw.take_notices(k, m, lh);
            client.draw_notice(&mut notices);
            sends.merge(notices);
            if let Some(retries) = client.take_draw_retries(k) {
                sends.merge(retries);
            }
        }
        let mut run = |mut sends: Sends, stages: &mut [(usize, Stage)]| {
            for (ix, stage) in stages {
                sends = match (stage, h.edges[*ix]) {
                    (Stage::Cdn(cdn), EdgeHandles::Cdn(ch)) => {
                        let (next, expired) = cdn.step(k, sends, m, ch, client);
                        if expired.total() > 0.0 {
                            client.edge_timeouts(k, expired, m, h);
                        }
                        next
                    }
                    (Stage::Room(room), EdgeHandles::WaitingRoom(rh)) => {
                        let (departed, buyers) = client.room_departures(k);
                        let closed = buyers
                            .into_iter()
                            .map(RoomVisit::from)
                            .chain(
                                client
                                    .bot_room_departures()
                                    .into_iter()
                                    .map(RoomVisit::from),
                            )
                            .collect();
                        let departures = (departed, closed);
                        room.step(k, sends, departures, m, rh, h.buyer_abandoned)
                    }
                    (Stage::Filter(filter), EdgeHandles::BotFilter(fh)) => {
                        let (next, blocked, expired) = filter.step(k, sends, m, fh, client);
                        client.edge_result(k, blocked, Outcome::Blocked, filter.inspect_s(), m, h);
                        if expired.total() > 0.0 {
                            client.edge_timeouts(k, expired, m, h);
                        }
                        next
                    }
                    (Stage::Limiter(limiter, backend), EdgeHandles::RateLimiter(lh)) => {
                        let effect = backend.map(|ix| faults.effect(ix));
                        let (next, rejected, expired) =
                            limiter.step(k, sends, effect, m, lh, client);
                        let rtt_s = limiter.backend_ns(effect) as f64 / 1e9;
                        let ra = limiter.retry_after_ms();
                        client.edge_throttled(k, rejected, ra, rtt_s, m, h);
                        if expired.total() > 0.0 {
                            client.edge_timeouts(k, expired, m, h);
                        }
                        next
                    }
                    (Stage::Draw(draw), EdgeHandles::Lottery(lh)) => {
                        let open = draw.open(k);
                        let live = sends.full.iter().chain(&sends.replay).sum::<f64>()
                            + sends.double_click;
                        let edge_work = sends
                            .full
                            .iter()
                            .zip(sends.replay)
                            .zip(sends.edge_s)
                            .zip(sends.held_s)
                            .map(|(((&full, replay), edge), held)| (full + replay) * (edge + held))
                            .sum::<f64>()
                            + sends.double_click * sends.edge_s[MAX_TRIES];
                        let edge_mean = if live > 0.0 { edge_work / live } else { 0.0 };
                        let challenge = sends.challenge;
                        let (next, mut visitors, expired) =
                            draw.step(k, sends, self.route_lottery_notices, client, m, lh);
                        let outcome = if open {
                            Outcome::Entered
                        } else {
                            Outcome::NotSelected
                        };
                        let mut visitor_work = edge_mean * visitors[0];
                        if let Some(probes) = self.challenge_ticks {
                            for (delay, mass) in probes.into_iter().zip(challenge) {
                                let delayed = mass.min(visitors[0]).max(0.0);
                                if delayed > 0.0 {
                                    visitors[0] -= delayed;
                                    let latency = delay as f64 * self.dt_ns as f64 / 1e9;
                                    visitor_work -= delayed * latency;
                                    client.edge_result(k, [delayed, 0.0], outcome, latency, m, h);
                                }
                            }
                        }
                        let visitor_latency = if visitors[0] > 0.0 {
                            (visitor_work / visitors[0]).max(0.0)
                        } else {
                            0.0
                        };
                        client.edge_result(k, visitors, outcome, visitor_latency, m, h);
                        client.edge_result(k, expired, Outcome::Blocked, edge_mean, m, h);
                        next
                    }
                    _ => unreachable!("edge handles use the same topology as the Flow stages"),
                };
            }
            sends
        };
        if self.prefixes != [0, 0] {
            let bots = sends.take_bots();
            let (buyer_prefix, after_buyers) = self.stages.split_at_mut(self.prefixes[0]);
            let (bot_prefix, shared) = after_buyers.split_at_mut(self.prefixes[1]);
            sends = run(sends, buyer_prefix);
            sends.merge(run(bots, bot_prefix));
            sends = run(sends, shared);
        } else {
            sends = run(sends, &mut self.stages);
        }
        if let Some((_, Stage::Draw(draw))) = self.draw_stage.and_then(|ix| self.stages.get_mut(ix))
        {
            draw.finish_checkout(k, &mut sends, client);
        }
        let closed = client.bot_room_departures();
        if !closed.is_empty()
            && let Some((ix, Stage::Room(room))) = self
                .stages
                .iter_mut()
                .find(|(_, stage)| matches!(stage, Stage::Room(_)))
            && let EdgeHandles::WaitingRoom(rh) = h.edges[*ix]
            && let Some(tickets) = &mut room.tickets
        {
            let now_s = (k as u64 * self.dt_ns) as f64 / 1e9;
            let closed: Vec<_> = closed.into_iter().map(RoomVisit::from).collect();
            let (_, ended) = tickets.depart(k, now_s, &closed);
            room.sessions = (room.sessions - ended).max(0.0);
            m.set_gauge(rh.active_sessions, room.sessions);
            let capacity = room.cfg.max_active.map_or(f64::INFINITY, f64::from);
            m.set_gauge(rh.overshoot, (room.sessions - capacity).max(0.0));
        }
        client.refresh_after_edge(k, &mut sends);
        if self.room && !self.track_buyer_visits {
            client.schedule_double_clicks(
                k,
                sends.full[0],
                sends.full[0] * sends.early,
                sends.clock(0),
            );
        }
        if let Some(checkout) = &mut self.direct_bots {
            checkout.direct(&mut sends, k as f64 * self.dt_ns as f64 / 1e9, client);
        } else if self.missing_token[1] {
            // Verification runs before idempotency, so these accounts never claim a checkout.
            sends.bot_checkout_visits[0].extend(
                sends
                    .bot_visits
                    .iter()
                    .copied()
                    .filter(|visit| !visit.timed_out),
            );
        }
        if self.missing_token[0] {
            // Every request needs a thread for verification, including clicks and refreshes.
            for (first, replay) in sends.full.iter_mut().zip(&mut sends.replay) {
                *first += std::mem::take(replay);
            }
            sends.prior_checkout.fill(0.0);
            sends.first_lottery_click = sends.double_click;
            for classes in [
                &mut sends.orphaned,
                &mut sends.orphan_rooms,
                &mut sends.orphan_expiry,
                &mut sends.orphan_lottery,
                &mut sends.orphan_tarpit,
            ] {
                *classes = [classes.iter().sum(), 0.0, 0.0];
            }
            for visit in &mut sends.draw_visits {
                visit.replay = false;
            }
        }
        sends
    }
}

struct Cdn {
    cfg: CdnConfig,
    page: Page,
    dt_ns: u64,
    edge_ns: u64,
    origin_ticks: usize,
    fetch_done: Option<usize>,
    origin: Option<origin::Origin>,
    waiters: Sends,
    transit: Transit,
    timed: bool,
    counts: [Carry; 5],
}

impl Cdn {
    fn new(cfg: &CdnConfig, dt_ns: u64, timeout_s: Option<f64>) -> Self {
        let delay = |d| ticks((mean_s(d) * 1e9).round() as u64, dt_ns);
        Self {
            cfg: cfg.clone(),
            page: Page::new(),
            dt_ns,
            edge_ns: (mean_s(&cfg.edge_time) * 1e9).round() as u64,
            origin_ticks: delay(&cfg.origin_time).max(1),
            fetch_done: None,
            origin: (!(cfg.cacheable && cfg.collapsing)).then(|| origin::Origin::new(cfg)),
            waiters: Sends::default(),
            transit: Transit::new(timeout_s),
            timed: timeout_s.is_some(),
            counts: Default::default(),
        }
    }

    fn finish_hold(sends: &mut Sends, hold_s: f64) {
        sends.age_s[0] += hold_s;
        sends.held_s[0] += sends.edge_s[0] + hold_s;
        sends.edge_s[0] = 0.0;
        sends.edge_refresh_due[0] = 0.0;
        sends.refresh_suppressed[0] = 1.0;
        sends.suppressed_refresh_used[0] = sends.refresh_used[0];
    }

    fn step(
        &mut self,
        k: usize,
        mut sends: Sends,
        m: &mut Metrics,
        h: CdnHandles,
        client: &mut Client,
    ) -> (Sends, Sends) {
        let now_ns = k as u64 * self.dt_ns;
        let mut pass = Sends::default();
        if let Some(origin) = &mut self.origin {
            pass = origin.complete(k, &mut self.page, &self.cfg, now_ns);
        } else if self.fetch_done == Some(k) {
            self.fetch_done = None;
            self.page.on_fetched(&self.cfg, now_ns);
            pass = std::mem::take(&mut self.waiters);
        }
        let first = std::mem::take(&mut sends.full[0]);
        add_counter(m, h.requests[4], &mut self.counts[4], sends.total());
        if first > 0.0 {
            let mut first_sends = Sends {
                early: sends.early,
                age_s: sends.age_s,
                edge_s: sends.edge_s,
                held_s: sends.held_s,
                refresh_used: sends.refresh_used,
                edge_refresh_due: sends.edge_refresh_due,
                refresh_suppressed: sends.refresh_suppressed,
                suppressed_refresh_used: sends.suppressed_refresh_used,
                room_share: sends.room_share,
                room_until_s: sends.room_until_s,
                lottery_share: sends.lottery_share,
                tarpit_share: sends.tarpit_share,
                ..Sends::default()
            };
            sends.draw_visits.retain(|visit| {
                if visit.live_try(0) && !visit.replay {
                    first_sends.draw_visits.push(*visit);
                    false
                } else {
                    true
                }
            });
            let get = self.page.on_get(&self.cfg, now_ns);
            first_sends.full[0] = first;
            first_sends.prior_checkout[0] = std::mem::take(&mut sends.prior_checkout[0]);
            let share = first / (first + (sends.total() - sends.bot).max(0.0));
            for (first, remaining) in first_sends.challenge.iter_mut().zip(&mut sends.challenge) {
                *first = *remaining * share;
                *remaining -= *first;
            }
            if let Some(origin) = &mut self.origin {
                match get {
                    Get::Fetch | Get::Join => {
                        let miss = if get == Get::Join {
                            0.0
                        } else if origin.serial() {
                            first.min(1.0)
                        } else {
                            first
                        };
                        add_counter(m, h.requests[2], &mut self.counts[2], miss);
                        add_counter(m, h.requests[3], &mut self.counts[3], first - miss);
                        origin.enqueue(k, first_sends, 0.0, m, h);
                        self.page.leader = Some(0);
                    }
                    Get::Hit | Get::Stale { .. } => {
                        let ix = usize::from(get != Get::Hit);
                        add_counter(m, h.requests[ix], &mut self.counts[ix], first);
                        if get == (Get::Stale { revalidate: true }) {
                            origin.enqueue(k, Sends::default(), 1.0, m, h);
                            self.page.leader = Some(0);
                        }
                        pass.merge(first_sends);
                    }
                }
            } else {
                if matches!(get, Get::Fetch | Get::Stale { revalidate: true }) {
                    self.fetch_done = Some(k.saturating_add(self.origin_ticks));
                    self.page.leader = Some(0);
                    m.inc(h.origin_fetches, 1);
                }
                match get {
                    Get::Fetch | Get::Join => {
                        if get == Get::Fetch {
                            let leader = first.min(1.0);
                            add_counter(m, h.requests[2], &mut self.counts[2], leader);
                            add_counter(m, h.requests[3], &mut self.counts[3], first - leader);
                        } else {
                            add_counter(m, h.requests[3], &mut self.counts[3], first);
                        }
                        let hold_ticks = self.fetch_done.expect("miss has a scheduled origin") - k;
                        let dt_s = if self.timed {
                            self.dt_ns as f64 / 1e9
                        } else {
                            0.0
                        };
                        Self::finish_hold(&mut first_sends, hold_ticks as f64 * dt_s);
                        self.waiters.merge(first_sends);
                    }
                    Get::Hit | Get::Stale { .. } => {
                        let ix = usize::from(get != Get::Hit);
                        add_counter(m, h.requests[ix], &mut self.counts[ix], first);
                        pass.merge(first_sends);
                    }
                }
            }
        }
        if let Some(origin) = &mut self.origin {
            let dt_s = if self.timed {
                self.dt_ns as f64 / 1e9
            } else {
                0.0
            };
            origin.start(k, self.origin_ticks, dt_s, m, h);
        }
        pass.merge(sends);
        if pass.total() > 0.0 {
            self.transit
                .pass_after(k, self.dt_ns, self.edge_ns, pass, client);
        }
        (self.transit.take(k), self.transit.expired(k))
    }
}

struct Room {
    cfg: WaitingRoomConfig,
    dt_ns: u64,
    open_ns: u64,
    session_ticks: usize,
    patience_ticks: Option<usize>,
    poll_ticks: usize,
    sync_ticks: usize,
    sync_due: Option<usize>,
    queued: Fifo<2>,
    active: Fifo<1>,
    scratch: Vec<Chunk<2>>,
    departures: Vec<Chunk<1>>,
    waiting: f64,
    /// Arrival classes and weighted enqueue time for the pre-sale shuffle.
    prequeue: [f64; 3],
    /// The pre-sale shuffle keeps individual arrival cohorts when a deadline is set.
    shuffled: ShuffledWaiters,
    /// Unreserved random-mode demand, with its mass-weighted enqueue tick.
    random_queue: [f64; 3],
    /// Tickets that poll on the same tick modulo `poll_ticks`, ordered by arrival.
    random_polls: BTreeMap<usize, Fifo<2>>,
    sessions: f64,
    synced_used: f64,
    reserved: f64,
    /// Early mass, late mass and mass-weighted wait in ticks, grouped by next poll.
    ready: BTreeMap<usize, [f64; 3]>,
    timing: Option<RoomTiming>,
    tickets: Option<Box<RoomTickets>>,
    /// Fair-timestamp tickets retain their sequence even if their patience expires.
    abandoned_ranks: f64,
    /// Fair-timestamp reservations whose next poll falls after their patience deadline.
    abandon_at: BTreeMap<usize, f64>,
    awaiting_abandon: f64,
    admitted: Carry,
    expired: Carry,
    wait_samples: Carry,
    abandoned: Carry,
}

impl Room {
    fn new(
        cfg: &WaitingRoomConfig,
        open_ns: u64,
        dt_ns: u64,
        patience_ms: Option<u32>,
        timed: bool,
        track_tickets: bool,
        track_polling: bool,
    ) -> Self {
        let poll_ticks = ticks(u64::from(cfg.poll_ms) * MS, dt_ns).max(1);
        let tickets = track_tickets.then(|| {
            if (patience_ms.is_some() || track_polling)
                && matches!(cfg.mode, RoomMode::FairTimestamp | RoomMode::Random)
            {
                Box::new(RoomTickets::with_polling(
                    poll_ticks,
                    cfg.mode == RoomMode::FairTimestamp,
                ))
            } else {
                Box::default()
            }
        });
        Self {
            cfg: cfg.clone(),
            dt_ns,
            open_ns,
            session_ticks: ticks(u64::from(cfg.session_ms) * MS, dt_ns),
            patience_ticks: patience_ms.map(|ms| ticks(u64::from(ms) * MS, dt_ns)),
            poll_ticks,
            sync_ticks: ticks(u64::from(cfg.sync_ms) * MS, dt_ns).max(1),
            sync_due: None,
            queued: Fifo::default(),
            active: Fifo::default(),
            scratch: Vec::new(),
            departures: Vec::new(),
            waiting: 0.0,
            prequeue: [0.0; 3],
            shuffled: ShuffledWaiters::default(),
            random_queue: [0.0; 3],
            random_polls: BTreeMap::new(),
            sessions: 0.0,
            synced_used: 0.0,
            reserved: 0.0,
            ready: BTreeMap::new(),
            timing: timed.then(RoomTiming::default),
            tickets,
            abandoned_ranks: 0.0,
            abandon_at: BTreeMap::new(),
            awaiting_abandon: 0.0,
            admitted: Carry::default(),
            expired: Carry::default(),
            wait_samples: Carry::default(),
            abandoned: Carry::default(),
        }
    }

    fn step(
        &mut self,
        k: usize,
        mut sends: Sends,
        (departed, closed): (f64, Vec<RoomVisit>),
        m: &mut Metrics,
        h: WaitingRoomHandles,
        buyer_abandoned: CounterId,
    ) -> Sends {
        let now_ns = k as u64 * self.dt_ns;
        let now_s = now_ns as f64 / 1e9;
        let expired = if let Some(tickets) = &mut self.tickets {
            let (expired, ended) = tickets.depart(k, now_s, &closed);
            self.sessions = (self.sessions - expired - ended).max(0.0);
            expired
        } else {
            // Untracked cohorts match departures to the oldest outstanding sessions.
            self.departures.clear();
            self.active
                .pop_into(departed.min(self.sessions), &mut self.departures);
            self.sessions -= self.departures.iter().map(|c| c.mass[0]).sum::<f64>();
            let mut expired = 0.0;
            if let Some(cutoff) = k.checked_sub(self.session_ticks) {
                self.active.age_out(cutoff as u32, |c| expired += c.mass[0]);
                self.departures.clear();
                self.active.pop_into(expired, &mut self.departures);
                self.sessions -= expired;
            }
            expired
        };
        add_counter(m, h.sessions_expired, &mut self.expired, expired);
        let random_backlog = self.random_queue[0] + self.random_queue[1];
        if now_ns >= self.open_ns {
            let [early, late, weighted_tick] = std::mem::take(&mut self.prequeue);
            if early + late > 0.0 {
                // A shuffled prequeue has the same early share at every position.
                self.queued.push(
                    (weighted_tick / (early + late)).round() as u32,
                    [early, late],
                );
            }
        }
        let dc = f64::from(self.cfg.datacenters);
        if self.sync_due == Some(k) {
            // Each datacenter starts from the same active-session snapshot.
            self.synced_used = self.sessions * dc;
            self.sync_due = Some(k.saturating_add(self.sync_ticks));
        }
        let cutoff = self
            .patience_ticks
            .filter(|_| self.tickets.is_none())
            .and_then(|patience| k.checked_sub(patience));
        self.abandon_tickets((k, false), m, buyer_abandoned);
        // The first poll is queued before the abandonment event on an exact tie.
        let poll_before_abandon =
            self.cfg.mode == RoomMode::Random && self.patience_ticks == Some(self.poll_ticks);
        if let Some(cutoff) = cutoff.filter(|_| !poll_before_abandon) {
            let [early, late] = self.queued.discard_through(cutoff as u32);
            let abandoned = early + late;
            if self.cfg.mode == RoomMode::FairTimestamp {
                self.abandoned_ranks += abandoned;
            }
            let reserved_abandon = self.abandon_at.remove(&k).unwrap_or_default();
            self.awaiting_abandon = (self.awaiting_abandon - reserved_abandon).max(0.0);
            let abandoned_now = abandoned
                + reserved_abandon
                + self.shuffled.expire(cutoff as u32)
                + self.expire_random_polls(cutoff);
            self.waiting = (self.waiting - abandoned_now).max(0.0);
            add_counter(m, buyer_abandoned, &mut self.abandoned, abandoned_now);
            if let Some(timing) = &mut self.timing {
                timing.discard_through(cutoff as u32);
            }
        }
        let capacity = self.cfg.max_active.map_or(f64::INFINITY, f64::from);
        let budget = allowed(self.cfg.outflow_per_s, self.open_ns, now_ns);
        let tracked_poll = self.polls_attempts();
        let ranked_poll = tracked_poll && self.cfg.mode == RoomMode::FairTimestamp;
        if self.timing.is_some() {
            let available = capacity * dc - self.synced_used - self.reserved;
            let available = if ranked_poll {
                available
            } else {
                available.min(
                    budget as f64 - self.admitted.total() - self.reserved - self.abandoned_ranks,
                )
            };
            let waiting = (self.waiting - self.reserved - self.awaiting_abandon).max(0.0);
            let immediate = if now_ns < self.open_ns {
                0.0
            } else {
                match self.cfg.mode {
                    RoomMode::Fifo | RoomMode::ShuffledPrequeue if self.waiting > 1e-9 => 0.0,
                    RoomMode::FairTimestamp if ranked_poll => available.max(0.0),
                    RoomMode::FairTimestamp => (available - waiting).max(0.0),
                    _ => available.max(0.0),
                }
            };
            self.arrive(k, &mut sends, immediate, budget, m, h);
        } else {
            let first = std::mem::take(&mut sends.full[0]);
            self.enqueue(
                k,
                [first * sends.early, first * (1.0 - sends.early)],
                None,
                Vec::new(),
            );
        }
        let admit = (self.waiting - self.reserved - self.awaiting_abandon)
            .min(capacity * dc - self.synced_used - self.reserved)
            .min(budget as f64 - self.admitted.total() - self.reserved - self.abandoned_ranks)
            .max(0.0);
        if tracked_poll {
            let slots = if now_ns < self.open_ns {
                0.0
            } else if ranked_poll {
                capacity * dc - self.synced_used
            } else {
                (capacity * dc - self.synced_used).min(budget as f64 - self.admitted.total())
            };
            sends.merge(self.admit_polled(k, slots.max(0.0), budget, m, h));
        } else if self.cfg.mode == RoomMode::Random {
            if self.patience_ticks.is_some() || self.timing.is_some() {
                self.reserve_polling_cohorts(k, admit);
            } else {
                self.reserve_random(k, admit, random_backlog > 0.0);
            }
        } else {
            let ([early, late, enqueue], clocks, visits) = self.shuffled.take(admit);
            let sampled = early + late;
            if sampled > 0.0 {
                self.reserve(k, [early, late], (sampled * k as f64 - enqueue).max(0.0));
                if let Some(timing) = &mut self.timing
                    && let Some(clocks) = clocks
                {
                    // The shuffled pool stores age minus enqueue time for each attempt class.
                    let wait_s = k as f64 * self.dt_ns as f64 / 1e9;
                    let ready = timing.ready.entry(k).or_default();
                    ready.demand.add(clocks, 1.0, wait_s);
                    ready.visits.extend(visits);
                }
            }
            self.reserve_in_order(k, (admit - sampled).max(0.0));
        }
        if let Some(cutoff) = cutoff.filter(|_| poll_before_abandon) {
            let abandoned = self.expire_random_polls(cutoff);
            self.waiting = (self.waiting - abandoned).max(0.0);
            add_counter(m, buyer_abandoned, &mut self.abandoned, abandoned);
            if let Some(timing) = &mut self.timing {
                timing.discard_through(cutoff as u32);
            }
        }

        let [early, late, wait] = self.ready.remove(&k).unwrap_or_default();
        let admitted = early + late;
        if admitted > 0.0 {
            self.reserved = (self.reserved - admitted).max(0.0);
            self.waiting = (self.waiting - admitted).max(0.0);
            self.record_admission(k, admitted, wait, m, h);
            let expires_at = k + self.session_ticks;
            let expiry = expires_at as f64 * self.dt_ns as f64 / 1e9;
            let mut released = if let Some(timing) = &mut self.timing {
                let mut ready = timing
                    .ready
                    .remove(&k)
                    .expect("timed reservations record buyer age");
                let mut released = ready.demand.release(early / admitted, expiry);
                for visit in &mut ready.visits {
                    visit.room_until_s = expiry;
                }
                if self.tickets.is_some() && !ready.visits.is_empty() {
                    room_sends(&released, ready.visits)
                } else {
                    for visit in ready.visits {
                        visit.add_to(&mut released);
                    }
                    released
                }
            } else {
                let mut released = Sends {
                    early: early / admitted,
                    ..Sends::default()
                };
                released.full[0] = admitted;
                released.age_s[0] = wait / admitted * self.dt_ns as f64 / 1e9;
                released
            };
            if let Some(tickets) = &mut self.tickets {
                tickets.admit(
                    &mut released,
                    now_s,
                    expires_at,
                    expiry,
                    self.patience_ticks.is_some(),
                );
            }
            sends.merge(released);
        }
        self.abandon_tickets((k, true), m, buyer_abandoned);
        m.set_gauge(h.queue_depth, self.waiting);
        m.set_gauge(h.active_sessions, self.sessions.max(0.0));
        m.set_gauge(h.overshoot, (self.sessions - capacity).max(0.0));
        sends
    }

    fn arrive(
        &mut self,
        k: usize,
        sends: &mut Sends,
        immediate: f64,
        budget: u64,
        m: &mut Metrics,
        h: WaitingRoomHandles,
    ) {
        let now_s = k as f64 * self.dt_ns as f64 / 1e9;
        let deadline = self
            .patience_ticks
            .filter(|_| self.tickets.is_some())
            .map(|patience| {
                let deadline = k.saturating_add(patience);
                let now_ns = k as u64 * self.dt_ns;
                let period = 1_000_000_000u64.div_ceil(u64::from(self.cfg.outflow_per_s).max(1));
                let first_tick_fires_first = if self.polls_attempts() {
                    patience == self.poll_ticks
                } else {
                    now_ns >= self.open_ns
                        && deadline
                            == ticks(
                                self.open_ns + ((now_ns - self.open_ns) / period + 1) * period,
                                self.dt_ns,
                            )
                };
                (deadline, first_tick_fires_first)
            });
        let mut entering = if let Some(tickets) = &mut self.tickets {
            tickets.enter(sends, k, now_s, deadline)
        } else {
            Self::split_sessions(sends, now_s)
        };
        let ranked_waiting = if self.cfg.mode == RoomMode::FairTimestamp
            && let Some(tickets) = &mut self.tickets
            && tickets.polls_attempts()
        {
            let (eligible, waiting) =
                tickets.partition_ranks(take_visits(&mut entering), budget as f64);
            let waiting = room_sends(&entering, waiting);
            entering = room_sends(&entering, eligible);
            waiting
        } else {
            Sends::default()
        };
        let incoming = entering.total();
        if incoming <= 0.0 && ranked_waiting.total() <= 0.0 {
            return;
        }
        let admitted = immediate.min(incoming);
        let share = if incoming > 0.0 {
            admitted / incoming
        } else {
            0.0
        };
        if admitted > 0.0 {
            let mut passing = entering.scaled(share, share);
            let expires_at = k + self.session_ticks;
            let expiry = if self.tickets.is_some() {
                expires_at as f64 * self.dt_ns as f64 / 1e9
            } else {
                now_s + self.session_ticks as f64 * self.dt_ns as f64 / 1e9
            };
            passing.room_share.fill(1.0);
            passing.room_until_s.fill(expiry);
            passing.orphan_rooms = passing.orphaned;
            passing.orphan_expiry = passing.orphaned.map(|n| n * expiry);
            for visit in &mut passing.draw_visits {
                visit.room_until_s = expiry;
            }
            if let Some(tickets) = &mut self.tickets {
                tickets.admit(&mut passing, now_s, expires_at, expiry, false);
            }
            sends.merge(passing);
            self.record_admission(k, admitted, 0.0, m, h);
        }

        // An expired request can take an immediate slot. The Exact room discards a
        // dead attempt rather than forwarding it when its held ticket is released.
        let mut held = entering.scaled_from(share, 1.0 - share, share, 1.0 - share);
        held.merge(ranked_waiting);
        let dead: f64 = std::mem::take(&mut held.orphaned).iter().sum();
        if self.cfg.mode == RoomMode::FairTimestamp && !self.polls_attempts() {
            self.abandoned_ranks += dead;
        }
        held.draw_visits.retain(|visit| !visit.timed_out);
        held.bot -= std::mem::take(&mut held.orphan_bots);
        held.bot_visits.retain(|visit| !visit.timed_out);
        if let Some(tickets) = &mut self.tickets {
            tickets.hold_leads(&held, k, now_s, deadline);
        }
        let total = held.total();
        self.enqueue(
            k,
            [total * held.early, total * (1.0 - held.early)],
            Some(RoomDemand::new(&held)),
            take_visits(&mut held).collect(),
        );
    }

    fn polls_attempts(&self) -> bool {
        self.tickets
            .as_ref()
            .is_some_and(|tickets| tickets.polls_attempts())
    }

    fn admit_polled(
        &mut self,
        k: usize,
        slots: f64,
        budget: u64,
        m: &mut Metrics,
        h: WaitingRoomHandles,
    ) -> Sends {
        let expires_at = k + self.session_ticks;
        let expiry = (expires_at as u64 * self.dt_ns) as f64 / 1e9;
        let now_s = (k as u64 * self.dt_ns) as f64 / 1e9;
        let tickets = self.tickets.as_mut().expect("attempt polling has tickets");
        let admitted = tickets.poll(k, slots, budget as f64, expiry);
        if admitted.is_empty() {
            return Sends::default();
        }
        let mass: f64 = admitted.iter().map(|item| item.visit.mass()).sum();
        let wait: f64 = admitted
            .iter()
            .map(|item| item.visit.mass() * (k - item.entered) as f64)
            .sum();
        let mut released = Sends::default();
        for item in admitted {
            item.visit.add_to(&mut released);
        }
        tickets.admit(&mut released, now_s, expires_at, expiry, true);
        self.waiting = (self.waiting - mass).max(0.0);
        self.record_admission(k, mass, wait, m, h);
        released
    }

    fn split_sessions(sends: &mut Sends, now_s: f64) -> Sends {
        if !sends.draw_visits.is_empty() {
            let (seated, waiting) = std::mem::take(&mut sends.draw_visits)
                .into_iter()
                .partition(|visit| now_s < visit.room_until_s);
            let entering = limit::buyer_sends(sends, waiting);
            *sends = limit::buyer_sends(sends, seated);
            return entering;
        }
        let mut entering = Sends {
            early: sends.early,
            ..Sends::default()
        };
        for a in 0..sends.orphaned.len() {
            let seated = sends.seated_orphans(a, now_s);
            entering.orphaned[a] = sends.orphaned[a] - seated;
            sends.orphaned[a] = seated;
            if seated <= 0.0 {
                sends.orphan_rooms[a] = 0.0;
                sends.orphan_expiry[a] = 0.0;
            }
        }
        for a in 0..MAX_TRIES {
            let active = if now_s < sends.room_until_s[a] {
                sends.room_share[a].clamp(0.0, 1.0)
            } else {
                0.0
            };
            entering.full[a] = sends.full[a] * (1.0 - active);
            entering.replay[a] = sends.replay[a] * (1.0 - active);
            entering.age_s[a] = sends.age_s[a];
            entering.edge_s[a] = sends.edge_s[a];
            entering.held_s[a] = sends.held_s[a];
            entering.refresh_used[a] = sends.refresh_used[a];
            entering.refresh_suppressed[a] = sends.refresh_suppressed[a];
            entering.suppressed_refresh_used[a] = sends.suppressed_refresh_used[a];
            sends.full[a] *= active;
            sends.replay[a] *= active;
            sends.room_share[a] = 1.0;
        }
        if sends.double_click > 0.0 {
            let active = sends.clock(MAX_TRIES).valid_room(now_s);
            entering.double_click = sends.double_click * (1.0 - active);
            entering.edge_s[MAX_TRIES] = sends.edge_s[MAX_TRIES];
            sends.double_click *= active;
            sends.room_share[MAX_TRIES] = 1.0;
        }
        entering
    }

    fn enqueue(
        &mut self,
        k: usize,
        mass: [f64; 2],
        mut clocks: Option<RoomDemand>,
        visits: Vec<RoomVisit>,
    ) {
        let first = mass[0] + mass[1];
        if first <= 0.0 {
            return;
        }
        self.waiting += first;
        if self.sync_due.is_none() {
            self.sync_due = Some(k.saturating_add(self.sync_ticks));
        }
        if self.polls_attempts() {
            return;
        }
        if self.cfg.mode == RoomMode::ShuffledPrequeue && (k as u64 * self.dt_ns) < self.open_ns {
            if self.patience_ticks.is_some() || self.timing.is_some() {
                if let Some(clocks) = &mut clocks {
                    clocks.advance(-(k as f64 * self.dt_ns as f64 / 1e9));
                }
                self.shuffled.push(k as u32, mass, clocks, visits);
            } else {
                self.prequeue[0] += mass[0];
                self.prequeue[1] += mass[1];
                self.prequeue[2] += first * k as f64;
            }
            return;
        }
        if self.cfg.mode == RoomMode::Random {
            if self.patience_ticks.is_some() || self.timing.is_some() {
                self.random_polls
                    .entry(k % self.poll_ticks)
                    .or_default()
                    .push(k as u32, mass);
            } else {
                self.random_queue[0] += mass[0];
                self.random_queue[1] += mass[1];
                self.random_queue[2] += first * k as f64;
            }
        } else {
            self.queued.push(k as u32, mass);
        }
        if let Some(timing) = &mut self.timing
            && let Some(clocks) = clocks
        {
            timing.arrivals.insert(
                k as u32,
                RoomArrival {
                    mass: first,
                    demand: clocks,
                    visits,
                },
            );
        }
    }

    fn record_admission(
        &mut self,
        k: usize,
        admitted: f64,
        wait: f64,
        m: &mut Metrics,
        h: WaitingRoomHandles,
    ) {
        if self.sync_due.is_none() {
            self.sync_due = Some(k.saturating_add(self.sync_ticks));
        }
        self.sessions += admitted;
        self.synced_used += admitted;
        if self.tickets.is_none() {
            self.active.push(k as u32, [admitted]);
        }
        add_counter(m, h.admitted, &mut self.admitted, admitted);
        m.observe_ns_n(
            h.wait_ns,
            ((wait / admitted) * self.dt_ns as f64).round() as u64,
            self.wait_samples.add(admitted),
        );
    }
    fn reserve_random(&mut self, k: usize, admit: f64, queued_before_tick: bool) {
        let available = self.random_queue[0] + self.random_queue[1];
        if available <= 0.0 || admit <= 0.0 {
            return;
        }
        // Poll phases mix in the backlog. New traffic can enter immediately.
        let wait = if queued_before_tick {
            self.poll_ticks / 2
        } else {
            0
        };
        let due = k.saturating_add(wait);
        let taken = self.random_queue.map(|x| x * (admit / available).min(1.0));
        for (queued, released) in self.random_queue.iter_mut().zip(taken) {
            *queued = (*queued - released).max(0.0);
        }
        let mass = taken[0] + taken[1];
        let ready = self.ready.entry(due).or_default();
        ready[0] += taken[0];
        ready[1] += taken[1];
        ready[2] += (mass * due as f64 - taken[2]).max(0.0);
        self.reserved += mass;
    }

    fn expire_random_polls(&mut self, cutoff: usize) -> f64 {
        let phase = cutoff % self.poll_ticks;
        let Some(cohorts) = self.random_polls.get_mut(&phase) else {
            return 0.0;
        };
        let [early, late] = cohorts.discard_through(cutoff as u32);
        if cohorts.is_empty() {
            self.random_polls.remove(&phase);
        }
        early + late
    }

    fn reserve_polling_cohorts(&mut self, k: usize, admit: f64) {
        let phase = k % self.poll_ticks;
        let Some(cohorts) = self.random_polls.get_mut(&phase) else {
            return;
        };
        self.scratch.clear();
        cohorts.pop_into(admit, &mut self.scratch);
        let (mut early, mut late, mut wait) = (0.0, 0.0, 0.0);
        for c in &self.scratch {
            early += c.mass[0];
            late += c.mass[1];
            wait += (c.mass[0] + c.mass[1]) * (k - c.tick as usize) as f64;
            if let Some(timing) = &mut self.timing {
                let pending = cohorts.cohort_mut(c.tick);
                timing.reserve(k, c, pending.as_deref(), self.dt_ns);
                if pending.is_none() {
                    timing.arrivals.remove(&c.tick);
                }
            }
        }
        if cohorts.is_empty() {
            self.random_polls.remove(&phase);
        }
        if early + late > 0.0 {
            self.reserve(k, [early, late], wait);
        }
    }

    fn reserve(&mut self, tick: usize, [early, late]: [f64; 2], weighted_wait: f64) {
        let ready = self.ready.entry(tick).or_default();
        ready[0] += early;
        ready[1] += late;
        ready[2] += weighted_wait;
        self.reserved += early + late;
    }

    fn reserve_in_order(&mut self, k: usize, admit: f64) {
        self.scratch.clear();
        self.queued.pop_into(admit, &mut self.scratch);
        for c in &self.scratch {
            let mass = c.mass[0] + c.mass[1];
            if mass <= 0.0 {
                if let Some(timing) = &mut self.timing {
                    timing.arrivals.remove(&c.tick);
                }
                continue;
            }
            let age = k - c.tick as usize;
            let next_poll = if self.cfg.mode == RoomMode::FairTimestamp {
                age.div_ceil(self.poll_ticks)
                    .saturating_mul(self.poll_ticks)
            } else {
                age
            };
            // Exact enqueues the first poll before abandonment and later polls after it.
            if let Some(patience) = self.patience_ticks
                && self.tickets.is_none()
                && (next_poll > patience || (next_poll == patience && next_poll > self.poll_ticks))
            {
                let deadline = (c.tick as usize).saturating_add(patience);
                *self.abandon_at.entry(deadline).or_default() += mass;
                self.awaiting_abandon += mass;
                self.abandoned_ranks += mass;
                if let Some(timing) = &mut self.timing {
                    if let Some(pending) = self.queued.cohort_mut(c.tick) {
                        if let Some(arrival) = timing.arrivals.get_mut(&c.tick) {
                            arrival.take_visits(c, Some(pending), &mut Vec::new());
                        }
                    } else {
                        timing.arrivals.remove(&c.tick);
                    }
                }
                continue;
            }
            let due = (c.tick as usize).saturating_add(next_poll);
            let ready = self.ready.entry(due).or_default();
            ready[0] += c.mass[0];
            ready[1] += c.mass[1];
            ready[2] += mass * next_poll as f64;
            self.reserved += mass;
            if let Some(timing) = &mut self.timing {
                let pending = self.queued.cohort_mut(c.tick);
                timing.reserve(due, c, pending.as_deref(), self.dt_ns);
                if pending.is_none() {
                    timing.arrivals.remove(&c.tick);
                }
            }
        }
    }

    fn abandon_tickets(&mut self, phase: (usize, bool), m: &mut Metrics, counter: CounterId) {
        if let Some(tickets) = &mut self.tickets {
            let (abandoned, empty) = tickets.abandon(phase);
            for item in empty {
                self.remove_empty_ticket(item);
            }
            add_counter(m, counter, &mut self.abandoned, abandoned);
        }
    }

    fn remove_empty_ticket(&mut self, item: HeldExpiry) {
        let tick = item.entered as u32;
        let entered_ns = item.entered as u64 * self.dt_ns;
        let removed = if self.polls_attempts() {
            item.visit.mass()
        } else if self.cfg.mode == RoomMode::ShuffledPrequeue && entered_ns < self.open_ns {
            self.shuffled.remove_ticket(tick, item.visit)
        } else if let Some(timing) = &mut self.timing
            && let Some(arrival) = timing.arrivals.get_mut(&tick)
            && let Some(chunk) = self.queued.cohort_mut(tick)
        {
            let removed = remove_visit(&mut arrival.visits, item.visit);
            let mass = chunk.mass[0] + chunk.mass[1];
            if arrival.visits.is_empty() {
                self.queued.remove_cohort(tick);
                timing.arrivals.remove(&tick);
            } else if removed > 0.0 && mass > 0.0 {
                chunk.mass = chunk
                    .mass
                    .map(|part| part * (1.0 - (removed / mass).min(1.0)));
            }
            removed
        } else {
            0.0
        };
        self.waiting = (self.waiting - removed).max(0.0);
    }
}

fn remove_visit(visits: &mut Vec<RoomVisit>, target: RoomVisit) -> f64 {
    let mut mass = 0.0;
    let mut split = Vec::new();
    visits.retain_mut(|visit| {
        if visit.account() != target.account() || visit.to <= target.from || visit.from >= target.to
        {
            return true;
        }
        mass += visit.to.min(target.to) - visit.from.max(target.from);
        if visit.from < target.from {
            if target.to < visit.to {
                let mut rest = *visit;
                rest.from = target.to;
                split.push(rest);
            }
            visit.to = target.from;
            true
        } else if target.to < visit.to {
            visit.from = target.to;
            true
        } else {
            false
        }
    });
    visits.extend(split);
    mass
}

#[derive(Default)]
struct RoomTiming {
    arrivals: BTreeMap<u32, RoomArrival>,
    ready: BTreeMap<usize, RoomReservation>,
}

struct RoomArrival {
    mass: f64,
    demand: RoomDemand,
    visits: Vec<RoomVisit>,
}

#[derive(Default)]
struct RoomReservation {
    demand: RoomDemand,
    visits: Vec<RoomVisit>,
}

impl RoomArrival {
    fn take_visits(
        &mut self,
        chunk: &Chunk<2>,
        pending: Option<&Chunk<2>>,
        out: &mut Vec<RoomVisit>,
    ) {
        if self.visits.is_empty() {
            return;
        }
        let mass = chunk.mass[0] + chunk.mass[1];
        let remaining = pending.map_or(0.0, |c| c.mass[0] + c.mass[1]);
        RoomVisit::take_share(&mut self.visits, mass / (mass + remaining), out);
    }
}

impl RoomTiming {
    fn reserve(&mut self, due: usize, c: &Chunk<2>, pending: Option<&Chunk<2>>, dt_ns: u64) {
        let arrival = self
            .arrivals
            .get_mut(&c.tick)
            .expect("room arrival is tracked");
        let wait_s = (due - c.tick as usize) as f64 * dt_ns as f64 / 1e9;
        let ready = self.ready.entry(due).or_default();
        ready.demand.add(
            arrival.demand,
            (c.mass[0] + c.mass[1]) / arrival.mass,
            wait_s,
        );
        arrival.take_visits(c, pending, &mut ready.visits);
    }

    fn discard_through(&mut self, tick: u32) {
        while self
            .arrivals
            .first_key_value()
            .is_some_and(|(&k, _)| k <= tick)
        {
            self.arrivals.pop_first();
        }
    }
}

/// Waiting buyers grouped by primary attempt, with age weighted by request mass.
#[derive(Clone, Copy, Default)]
struct RoomDemand {
    full: [f64; MAX_TRIES],
    replay: [f64; MAX_TRIES],
    double_click: f64,
    weighted_age: [f64; MAX_TRIES],
    weighted_refresh_used: [f64; MAX_TRIES],
}

impl RoomDemand {
    fn new(sends: &Sends) -> Self {
        Self {
            full: sends.full,
            replay: sends.replay,
            double_click: sends.double_click,
            weighted_age: std::array::from_fn(|a| {
                (sends.full[a] + sends.replay[a]) * sends.age_s[a]
            }),
            weighted_refresh_used: std::array::from_fn(|a| {
                (sends.full[a] + sends.replay[a]) * sends.refresh_used[a]
            }),
        }
    }

    fn add(&mut self, other: Self, share: f64, wait_s: f64) {
        self.double_click += other.double_click * share;
        for a in 0..MAX_TRIES {
            self.full[a] += other.full[a] * share;
            self.replay[a] += other.replay[a] * share;
            self.weighted_age[a] +=
                (other.weighted_age[a] + (other.full[a] + other.replay[a]) * wait_s) * share;
            self.weighted_refresh_used[a] += other.weighted_refresh_used[a] * share;
        }
    }

    fn advance(&mut self, age_s: f64) {
        for a in 0..MAX_TRIES {
            self.weighted_age[a] += (self.full[a] + self.replay[a]) * age_s;
        }
    }

    fn release(self, early: f64, expiry_s: f64) -> Sends {
        let mut sends = Sends {
            full: self.full.map(|mass| mass.max(0.0)),
            replay: self.replay.map(|mass| mass.max(0.0)),
            double_click: self.double_click.max(0.0),
            early,
            ..Sends::default()
        };
        for a in 0..MAX_TRIES {
            let mass = sends.full[a] + sends.replay[a];
            if mass > 0.0 {
                sends.age_s[a] = (self.weighted_age[a] / mass).max(0.0);
                sends.refresh_used[a] = (self.weighted_refresh_used[a] / mass).max(0.0);
                sends.refresh_suppressed[a] = 1.0;
                sends.suppressed_refresh_used[a] = sends.refresh_used[a];
                sends.room_share[a] = 1.0;
                sends.room_until_s[a] = expiry_s;
            }
        }
        if sends.double_click > 0.0 {
            sends.room_share[MAX_TRIES] = 1.0;
            sends.room_until_s[MAX_TRIES] = expiry_s;
        }
        sends
    }
}

/// A pre-sale arrival pool sampled uniformly after the sale opens. The same survival
/// fraction applies to all cohorts until expiry, so a draw never scans the backlog.
struct ShuffledWaiters {
    cohorts: VecDeque<(Chunk<2>, Option<RoomDemand>)>,
    survival: f64,
    /// Live early mass, late mass, and mass-weighted enqueue tick.
    totals: [f64; 3],
    demand: Option<RoomDemand>,
    visits: BTreeMap<u32, Vec<RoomVisit>>,
}

impl Default for ShuffledWaiters {
    fn default() -> Self {
        Self {
            cohorts: VecDeque::new(),
            survival: 1.0,
            totals: [0.0; 3],
            demand: None,
            visits: BTreeMap::new(),
        }
    }
}

impl ShuffledWaiters {
    fn remove_ticket(&mut self, tick: u32, visit: RoomVisit) -> f64 {
        let Some(visits) = self.visits.get_mut(&tick) else {
            return 0.0;
        };
        let removed = remove_visit(visits, visit);
        if removed <= 0.0 {
            return 0.0;
        }
        let ix = self.cohorts.partition_point(|(chunk, _)| chunk.tick < tick);
        let (chunk, demand) = &mut self.cohorts[ix];
        let share = (removed / ((chunk.mass[0] + chunk.mass[1]) * self.survival)).min(1.0);
        for (part, total) in chunk.mass.iter_mut().zip(&mut self.totals[..2]) {
            let lost = *part * share;
            *part -= lost;
            *total = (*total - lost * self.survival).max(0.0);
        }
        self.totals[2] = (self.totals[2] - removed * f64::from(tick)).max(0.0);
        if let Some(demand) = demand {
            let mut lost = RoomDemand::default();
            lost.add(*demand, share, 0.0);
            demand.add(lost, -1.0, 0.0);
            if let Some(total) = &mut self.demand {
                total.add(lost, -self.survival, 0.0);
            }
        }
        if visits.is_empty() {
            self.visits.remove(&tick);
            self.cohorts.remove(ix);
        }
        if self.visits.is_empty() {
            self.cohorts.clear();
            self.totals = [0.0; 3];
            self.demand = None;
        }
        removed
    }

    fn push(
        &mut self,
        tick: u32,
        mass: [f64; 2],
        demand: Option<RoomDemand>,
        visits: Vec<RoomVisit>,
    ) {
        // Only pre-sale arrivals join this pool. Sampling starts at sale open.
        debug_assert_eq!(self.survival, 1.0);
        self.totals[0] += mass[0];
        self.totals[1] += mass[1];
        self.totals[2] += (mass[0] + mass[1]) * f64::from(tick);
        if let Some(demand) = demand {
            self.demand
                .get_or_insert_with(RoomDemand::default)
                .add(demand, 1.0, 0.0);
        }
        self.cohorts.push_back((Chunk { tick, mass }, demand));
        if !visits.is_empty() {
            self.visits.insert(tick, visits);
        }
    }

    fn expire(&mut self, cutoff: u32) -> f64 {
        let mut expired = 0.0;
        while self.cohorts.front().is_some_and(|(c, _)| c.tick <= cutoff) {
            let (c, demand) = self.cohorts.pop_front().expect("checked front");
            self.visits.remove(&c.tick);
            let [early, late] = c.mass.map(|part| part * self.survival);
            self.totals[0] = (self.totals[0] - early).max(0.0);
            self.totals[1] = (self.totals[1] - late).max(0.0);
            self.totals[2] = (self.totals[2] - (early + late) * f64::from(c.tick)).max(0.0);
            expired += early + late;
            if let (Some(total), Some(demand)) = (&mut self.demand, demand) {
                total.add(demand, -self.survival, 0.0);
            }
        }
        if self.cohorts.is_empty() {
            self.totals = [0.0; 3];
            self.demand = None;
        }
        expired
    }

    fn take(&mut self, admit: f64) -> ([f64; 3], Option<RoomDemand>, Vec<RoomVisit>) {
        let available = self.totals[0] + self.totals[1];
        if available <= 0.0 || admit <= 0.0 {
            return ([0.0; 3], None, Vec::new());
        }
        if admit >= available {
            self.cohorts.clear();
            let visits = std::mem::take(&mut self.visits)
                .into_values()
                .flatten()
                .collect();
            return (std::mem::take(&mut self.totals), self.demand.take(), visits);
        }
        let share = admit / available;
        self.survival *= 1.0 - share;
        let admitted = self.totals.map(|total| total * share);
        self.totals = self.totals.map(|total| total * (1.0 - share));
        let released = self.demand.as_mut().map(|total| {
            let mut released = RoomDemand::default();
            released.add(*total, share, 0.0);
            total.add(released, -1.0, 0.0);
            released
        });
        let mut visits = Vec::new();
        for waiting in self.visits.values_mut() {
            RoomVisit::take_share(waiting, share, &mut visits);
        }
        (admitted, released, visits)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flow::client::DrawVisit;

    #[test]
    fn shuffled_room_keeps_age_and_refresh_budget_by_attempt() {
        let mut queue = ShuffledWaiters::default();
        let first_visit = DrawVisit {
            origin: 1,
            from: 0.0,
            to: 6.0,
            early: 1.0,
            try_ix: 0,
            sent_tick: 0,
            replay: false,
            first_checkout_s: None,
            room_until_s: 0.0,
            timed_out: false,
            tarpitted: false,
            issued_share: None,
        };
        let mut first = Sends::default();
        first.full[0] = 6.0;
        first.age_s[0] = 1.5;
        let mut first = RoomDemand::new(&first);
        first.advance(-1.0);
        queue.push(1, [6.0, 0.0], Some(first), vec![first_visit.into()]);

        let mut retry = Sends::default();
        retry.replay[1] = 4.0;
        retry.age_s[1] = 2.0;
        retry.refresh_used[1] = 2.0;
        let mut retry = RoomDemand::new(&retry);
        retry.advance(-3.0);
        let retry_visit = DrawVisit {
            origin: 2,
            early: 0.0,
            to: 4.0,
            try_ix: 1,
            replay: true,
            ..first_visit
        };
        queue.push(3, [0.0, 4.0], Some(retry), vec![retry_visit.into()]);

        let (_, sample, visits) = queue.take(5.0);
        assert_eq!(
            visits
                .iter()
                .map(|v| (v.account(), v.from, v.to))
                .collect::<Vec<_>>(),
            [
                (room_tickets::RoomAccount::Buyer(1), 0.0, 3.0),
                (room_tickets::RoomAccount::Buyer(2), 0.0, 2.0)
            ]
        );
        let mut sample = sample.unwrap();
        sample.advance(4.0);
        let released = sample.release(0.6, 10.0);
        assert_eq!((released.full[0], released.age_s[0]), (3.0, 4.5));
        assert_eq!((released.replay[1], released.age_s[1]), (2.0, 3.0));
        assert_eq!(
            (released.refresh_used[1], released.refresh_suppressed[1]),
            (2.0, 1.0)
        );

        assert_eq!(queue.expire(1), 3.0);
        let (_, remaining, visits) = queue.take(10.0);
        assert_eq!(
            visits
                .iter()
                .map(|v| (v.account(), v.from, v.to))
                .collect::<Vec<_>>(),
            [(room_tickets::RoomAccount::Buyer(2), 2.0, 4.0)]
        );
        let mut remaining = remaining.unwrap();
        remaining.advance(5.0);
        let released = remaining.release(0.0, 11.0);
        assert_eq!(released.full[0], 0.0);
        assert_eq!((released.replay[1], released.age_s[1]), (2.0, 4.0));
        assert_eq!(released.suppressed_refresh_used[1], 2.0);
    }
}
