//! D3: edge request pipeline (`cdn`, `bot_filter`, `rate_limiter`, `waiting_room`, `lottery`).

pub(crate) mod cdn;
pub(crate) mod filter;
pub(crate) mod limiter;
pub(crate) mod lottery;
pub(crate) mod room;

use std::collections::VecDeque;

use failcraft_engine_core::{Ctx, SampleNs, SimTime, Xoshiro256PlusPlus};
use failcraft_schema::{
    BackendDown, BotFilterConfig, CdnConfig, FilterAction, LotteryConfig, RateLimiterConfig,
    RoomMode, WaitingRoomConfig,
};

use crate::entities::{NONE, Outcome, Slab};
use crate::metrics::EdgeHandles;
use crate::model::{Event, FlashSale, MS};
use crate::resources::Servers;
use crate::traffic::{TAG_NOTIFY, trait_rng};
use crate::validate::{EdgeCfg, Topology};

use cdn::{Get, Page};
use filter::{Filter, traits};
use limiter::{Decision, Limiter};
use lottery::{Lottery, draw};
use room::{Room, allowed, shuffle};

pub(crate) enum EdgeStep {
    Pass {
        after_ns: u64,
    },
    Held,
    /// The outcome, answered after the box's own time on this request.
    Reject(Outcome, u64),
}

struct OriginFetch {
    waiters: VecDeque<u32>,
}

enum EdgeBox {
    Cdn {
        cfg: CdnConfig,
        page: Page,
        origin: Servers,
        fetches: Slab<OriginFetch>,
        stream: Option<Xoshiro256PlusPlus>,
    },
    BotFilter {
        cfg: BotFilterConfig,
        filter: Filter,
        stream: Option<Xoshiro256PlusPlus>,
    },
    RateLimiter {
        cfg: RateLimiterConfig,
        backend: Option<usize>,
        limiter: Limiter,
        stream: Option<Xoshiro256PlusPlus>,
    },
    WaitingRoom {
        cfg: WaitingRoomConfig,
        open_ns: u64,
        tick_ns: u64,
        room: Room,
        stream: Option<Xoshiro256PlusPlus>,
    },
    Lottery {
        cfg: LotteryConfig,
        lottery: Lottery,
        stream: Option<Xoshiro256PlusPlus>,
    },
}

pub(crate) struct EdgeState {
    boxes: Vec<EdgeBox>,
}

impl EdgeState {
    pub(crate) fn new(topo: &Topology, identities: usize, open_ns: u64) -> Self {
        let boxes = topo
            .edges
            .iter()
            .map(|e| match &e.cfg {
                EdgeCfg::Cdn(cfg) => EdgeBox::Cdn {
                    cfg: cfg.clone(),
                    page: Page::new(),
                    origin: Servers::new(cfg.origin_concurrency, 16),
                    fetches: Slab::with_capacity(16),
                    stream: None,
                },
                EdgeCfg::BotFilter(cfg) => EdgeBox::BotFilter {
                    cfg: cfg.clone(),
                    filter: Filter::new(identities),
                    stream: None,
                },
                EdgeCfg::RateLimiter(cfg) => EdgeBox::RateLimiter {
                    cfg: cfg.clone(),
                    backend: e.backend,
                    limiter: Limiter::new(cfg, identities),
                    stream: None,
                },
                EdgeCfg::WaitingRoom(cfg) => EdgeBox::WaitingRoom {
                    cfg: cfg.clone(),
                    open_ns,
                    tick_ns: 1_000_000_000u64.div_ceil(u64::from(cfg.outflow_per_s).max(1)),
                    room: Room::new(cfg, identities),
                    stream: None,
                },
                EdgeCfg::Lottery(cfg) => EdgeBox::Lottery {
                    cfg: cfg.clone(),
                    lottery: Lottery::new(identities),
                    stream: None,
                },
            })
            .collect();
        EdgeState { boxes }
    }

    pub(crate) fn init(&mut self, ctx: &mut Ctx<Event>, topo: &Topology) {
        for (ix, (b, et)) in self.boxes.iter_mut().zip(&topo.edges).enumerate() {
            let box_id = topo.box_ids[et.box_ix].as_str();
            match b {
                EdgeBox::Cdn { stream, .. } => {
                    *stream = Some(ctx.stream(&format!("box/{box_id}/cdn")));
                }
                EdgeBox::BotFilter { stream, .. } => {
                    *stream = Some(ctx.stream(&format!("box/{box_id}/filter")));
                }
                EdgeBox::RateLimiter {
                    backend: Some(_),
                    stream,
                    ..
                } => {
                    *stream = Some(ctx.stream(&format!("box/{box_id}/limiter")));
                }
                EdgeBox::WaitingRoom {
                    cfg,
                    open_ns,
                    room,
                    stream,
                    ..
                } => {
                    if cfg.mode == RoomMode::ShuffledPrequeue {
                        *stream = Some(ctx.stream(&format!("box/{box_id}/room")));
                        ctx.schedule_at(SimTime(*open_ns + 1), Event::RoomOpen { edge: ix as u16 });
                    } else {
                        room.opened = true;
                    }
                }
                EdgeBox::Lottery { cfg, stream, .. } => {
                    *stream = Some(ctx.stream(&format!("box/{box_id}/lottery")));
                    ctx.schedule_at(
                        SimTime(u64::from(cfg.entry_window_ms) * MS),
                        Event::LotteryDraw { edge: ix as u16 },
                    );
                }
                EdgeBox::RateLimiter { .. } => {}
            }
        }
    }

    pub(crate) fn verify_at_checkout(&self, buyer: u32, now_ns: u64) -> bool {
        if buyer == NONE {
            return true;
        }
        for b in &self.boxes {
            match b {
                EdgeBox::WaitingRoom { cfg, room, .. }
                    if cfg.verify_at_checkout
                        && !room.has_valid_session(
                            buyer,
                            now_ns,
                            u64::from(cfg.session_ms) * MS,
                        ) =>
                {
                    return false;
                }
                EdgeBox::Lottery { cfg, lottery, .. }
                    if cfg.verify_at_checkout
                        && !lottery.has_valid_token(
                            buyer,
                            now_ns,
                            u64::from(cfg.token_ttl_ms) * MS,
                        ) =>
                {
                    return false;
                }
                _ => {}
            }
        }
        true
    }

    /// Entrants wait for a lottery drawn before `end_ns`: their clients poll at the draw.
    pub(crate) fn lottery_waits(&self, end_ns: u64) -> bool {
        self.boxes.iter().any(|b| {
            matches!(b, EdgeBox::Lottery { cfg, lottery, .. }
                if !lottery.drawn
                    && !lottery.entries.is_empty()
                    && u64::from(cfg.entry_window_ms) * MS < end_ns)
        })
    }

    pub(crate) fn room_admissions(&self) -> Vec<(u64, u32)> {
        for b in &self.boxes {
            if let EdgeBox::WaitingRoom { room, .. } = b {
                return room.admissions.clone();
            }
        }
        Vec::new()
    }
}

fn next_tick_delay(open_ns: u64, tick_ns: u64, now_ns: u64) -> u64 {
    if now_ns < open_ns {
        (open_ns + tick_ns) - now_ns
    } else {
        let elapsed = now_ns - open_ns;
        let next = ((elapsed / tick_ns) + 1) * tick_ns;
        (open_ns + next) - now_ns
    }
}

fn sync_room_gauges(
    ctx: &mut Ctx<Event>,
    cfg: &WaitingRoomConfig,
    room: &Room,
    h: crate::metrics::WaitingRoomHandles,
) {
    let qd = match cfg.mode {
        RoomMode::Fifo | RoomMode::ShuffledPrequeue => room.queue.len() as f64,
        RoomMode::FairTimestamp | RoomMode::Random => room.waiting_count as f64,
    };
    ctx.metrics.set_gauge(h.queue_depth, qd);
    ctx.metrics.set_gauge(h.active_sessions, room.active as f64);
    ctx.metrics.set_gauge(h.overshoot, room.overshoot(cfg));
}

impl FlashSale {
    pub(crate) fn step_edge(&mut self, ctx: &mut Ctx<Event>, edge_ix: usize, a: u32) -> EdgeStep {
        let eh = self.hd().edges[edge_ix];
        let (buyer, new_tgen) = {
            let at = &self.attempts[a as usize];
            (at.buyer, at.tgen.wrapping_add(1))
        };
        let buyer_ref = &self.buyers[buyer as usize];
        let is_bot = buyer_ref.bot != NONE;
        let is_first_primary = !is_bot && buyer_ref.tries == 1 && buyer_ref.primary == a;
        let patience_ms = if is_bot {
            None
        } else {
            self.scenario.buyers.patience_ms
        };
        let now = ctx.now().as_ns();
        let mut release_other: Option<Vec<u32>> = None;

        let step = match (&mut self.edge.boxes[edge_ix], eh) {
            (
                EdgeBox::Cdn {
                    cfg,
                    page,
                    origin,
                    fetches,
                    stream,
                },
                EdgeHandles::Cdn(h),
            ) => {
                let s = stream.as_mut().expect("cdn stream");
                let edge_ns = cfg.edge_time.sample_ns(s);
                if !is_first_primary {
                    ctx.metrics.inc(h.requests[4], 1);
                    EdgeStep::Pass { after_ns: edge_ns }
                } else {
                    match page.on_get(cfg, now) {
                        Get::Hit => {
                            ctx.metrics.inc(h.requests[0], 1);
                            EdgeStep::Pass { after_ns: edge_ns }
                        }
                        Get::Stale { revalidate } => {
                            ctx.metrics.inc(h.requests[1], 1);
                            if revalidate {
                                let fid = fetches.insert(OriginFetch {
                                    waiters: VecDeque::new(),
                                });
                                page.leader = Some(fid);
                                Self::start_cdn_fetch(ctx, edge_ix, cfg, origin, h, s, fid);
                            }
                            EdgeStep::Pass { after_ns: edge_ns }
                        }
                        Get::Join => {
                            ctx.metrics.inc(h.requests[3], 1);
                            let fid = page.leader.expect("join requires active leader");
                            fetches.get_mut(fid).waiters.push_back(a);
                            EdgeStep::Held
                        }
                        Get::Fetch => {
                            ctx.metrics.inc(h.requests[2], 1);
                            let mut waiters = VecDeque::with_capacity(1);
                            waiters.push_back(a);
                            let fid = fetches.insert(OriginFetch { waiters });
                            if page.leader.is_none()
                                && (cfg.cacheable || (cfg.collapsing && !cfg.hit_for_miss))
                            {
                                page.leader = Some(fid);
                            }
                            Self::start_cdn_fetch(ctx, edge_ix, cfg, origin, h, s, fid);
                            EdgeStep::Held
                        }
                    }
                }
            }
            (
                EdgeBox::BotFilter {
                    cfg,
                    filter,
                    stream,
                },
                EdgeHandles::BotFilter(h),
            ) => {
                let inspect_ns = cfg
                    .inspect_time
                    .sample_ns(stream.as_mut().expect("filter stream"));
                let solve_time = match &cfg.action {
                    FilterAction::Challenge { solve_time, .. } => Some(solve_time),
                    _ => None,
                };
                let t = traits(self.seed, buyer, solve_time);
                let d = filter.decide(
                    cfg,
                    self.scenario.bots.as_ref(),
                    buyer,
                    is_bot,
                    &t,
                    inspect_ns,
                );
                ctx.metrics.inc(h.requests[d.outcome_ix], 1);
                if d.blocked {
                    ctx.metrics.inc(
                        if is_bot {
                            h.blocked_bot
                        } else {
                            h.blocked_human
                        },
                        1,
                    );
                }
                if d.abandoned {
                    ctx.metrics.inc(h.abandoned, 1);
                }
                d.step
            }
            (
                EdgeBox::RateLimiter {
                    cfg,
                    backend,
                    limiter,
                    stream,
                },
                EdgeHandles::RateLimiter(h),
            ) => {
                let mut paused = 0;
                let rtt = if let Some(b_ix) = *backend {
                    let base = cfg
                        .backend_rtt
                        .sample_ns(stream.as_mut().expect("backend stream"));
                    if self.faults.is_down(b_ix) {
                        ctx.metrics.inc(h.backend_errors, 1);
                        match cfg.on_backend_down {
                            BackendDown::FailOpen => {
                                ctx.metrics.inc(h.allowed, 1);
                                ctx.metrics.observe_ns(h.delay_ns, 0);
                                return EdgeStep::Pass { after_ns: 0 };
                            }
                            BackendDown::FailClosed => {
                                ctx.metrics.inc(h.throttled, 1);
                                return EdgeStep::Reject(
                                    Outcome::Throttled {
                                        retry_after_ms: cfg.retry_after_ms.unwrap_or(0),
                                    },
                                    0,
                                );
                            }
                        }
                    }
                    paused = self.faults.pause_left(b_ix, now);
                    base.saturating_add(self.faults.extra_ns(b_ix, now))
                } else {
                    0
                };
                let step = match limiter.decide(now, buyer) {
                    Decision::Allow => {
                        ctx.metrics.inc(h.allowed, 1);
                        ctx.metrics.observe_ns(h.delay_ns, 0);
                        EdgeStep::Pass { after_ns: rtt }
                    }
                    Decision::Delay(d) => {
                        ctx.metrics.inc(h.delayed, 1);
                        ctx.metrics.observe_ns(h.delay_ns, d);
                        EdgeStep::Pass { after_ns: d + rtt }
                    }
                    Decision::Reject => {
                        ctx.metrics.inc(h.throttled, 1);
                        // the shared counter was consulted: a 429 crosses the backend too
                        EdgeStep::Reject(
                            Outcome::Throttled {
                                retry_after_ms: cfg.retry_after_ms.unwrap_or(0),
                            },
                            rtt,
                        )
                    }
                };
                let drain = self.sends_end_ns != u64::MAX;
                match step {
                    EdgeStep::Pass { after_ns } => {
                        let ev = Event::EdgeNext { attempt: a };
                        self.faults.hold(drain, ev, now, after_ns, paused);
                    }
                    EdgeStep::Reject(outcome, after_ns) => {
                        let ev = Event::Reply {
                            attempt: a,
                            outcome,
                        };
                        self.faults.hold(drain, ev, now, after_ns, paused);
                    }
                    EdgeStep::Held => {}
                }
                step
            }
            (
                EdgeBox::WaitingRoom {
                    cfg,
                    open_ns,
                    tick_ns,
                    room,
                    ..
                },
                EdgeHandles::WaitingRoom(h),
            ) => {
                let session_ns = u64::from(cfg.session_ms) * MS;
                if room.has_valid_session(buyer, now, session_ns) {
                    EdgeStep::Pass { after_ns: 0 }
                } else {
                    if cfg.mode == RoomMode::FairTimestamp && room.seq[buyer as usize] == u32::MAX {
                        let s = room.next_seq;
                        room.next_seq += 1;
                        room.seq[buyer as usize] = s;
                    }
                    let budget = allowed(cfg.outflow_per_s, *open_ns, now);
                    let dc_ok = room.dc_allows(buyer, cfg);
                    let can_immediate = now >= *open_ns
                        && dc_ok
                        && match cfg.mode {
                            RoomMode::Fifo | RoomMode::ShuffledPrequeue => {
                                room.opened && room.queue.is_empty() && room.admitted_total < budget
                            }
                            RoomMode::FairTimestamp => u64::from(room.seq[buyer as usize]) < budget,
                            RoomMode::Random => room.admitted_total < budget,
                        };
                    if can_immediate {
                        release_other = Some(Self::mark_room_admitted(
                            ctx, edge_ix, cfg, room, h, buyer, now,
                        ));
                        EdgeStep::Pass { after_ns: 0 }
                    } else {
                        let id = buyer as usize;
                        if room.wait_since[id] == u64::MAX {
                            room.wait_since[id] = now;
                        }
                        if !room.queued[id] {
                            room.queued[id] = true;
                            room.waiting_count += 1;
                            if matches!(cfg.mode, RoomMode::Fifo | RoomMode::ShuffledPrequeue) {
                                room.queue.push_back(buyer);
                            }
                        }
                        room.held[id].push(a);
                        match cfg.mode {
                            RoomMode::Fifo | RoomMode::ShuffledPrequeue => {
                                if room.opened && !room.tick_armed {
                                    room.tick_armed = true;
                                    ctx.schedule_in(
                                        next_tick_delay(*open_ns, *tick_ns, now),
                                        Event::RoomTick {
                                            edge: edge_ix as u16,
                                        },
                                    );
                                }
                            }
                            RoomMode::FairTimestamp | RoomMode::Random => {
                                ctx.schedule_in(
                                    u64::from(cfg.poll_ms) * MS,
                                    Event::RoomPoll {
                                        attempt: a,
                                        tgen: new_tgen,
                                    },
                                );
                            }
                        }
                        if cfg.max_active.is_some() && !room.sync_armed {
                            room.sync_armed = true;
                            ctx.schedule_in(
                                u64::from(cfg.sync_ms) * MS,
                                Event::RoomSync {
                                    edge: edge_ix as u16,
                                },
                            );
                        }
                        if let Some(p_ms) = patience_ms {
                            ctx.schedule_in(
                                u64::from(p_ms) * MS,
                                Event::Abandon {
                                    attempt: a,
                                    tgen: new_tgen,
                                },
                            );
                        }
                        sync_room_gauges(ctx, cfg, room, h);
                        EdgeStep::Held
                    }
                }
            }
            (EdgeBox::Lottery { cfg, lottery, .. }, EdgeHandles::Lottery(h)) => {
                if lottery.drawn {
                    let ttl_ns = u64::from(cfg.token_ttl_ms) * MS;
                    if lottery.token_ns[buyer as usize] == u64::MAX {
                        ctx.metrics.inc(h.requests[2], 1);
                        EdgeStep::Reject(Outcome::NotSelected, 0)
                    } else if lottery.has_valid_token(buyer, now, ttl_ns) {
                        ctx.metrics.inc(h.requests[1], 1);
                        EdgeStep::Pass { after_ns: 0 }
                    } else {
                        ctx.metrics.inc(h.requests[3], 1);
                        EdgeStep::Reject(Outcome::Blocked, 0)
                    }
                } else {
                    if !cfg.dedupe || !lottery.entered[buyer as usize] {
                        lottery.entered[buyer as usize] = true;
                        lottery.entries.push(buyer);
                        ctx.metrics.inc(h.entries, 1);
                    }
                    ctx.metrics.inc(h.requests[0], 1);
                    EdgeStep::Reject(Outcome::Entered, 0)
                }
            }
            _ => EdgeStep::Pass { after_ns: 0 },
        };
        if let Some(held_list) = release_other {
            for h_a in held_list {
                self.release(ctx, h_a);
            }
        }
        step
    }

    fn mark_room_admitted(
        ctx: &mut Ctx<Event>,
        _edge_ix: usize,
        cfg: &WaitingRoomConfig,
        room: &mut Room,
        h: crate::metrics::WaitingRoomHandles,
        buyer: u32,
        now: u64,
    ) -> Vec<u32> {
        let id = buyer as usize;
        if room.queued[id] {
            room.queued[id] = false;
            room.waiting_count = room.waiting_count.saturating_sub(1);
        }
        let waited = if room.wait_since[id] != u64::MAX {
            let w = now.saturating_sub(room.wait_since[id]);
            room.wait_since[id] = u64::MAX;
            w
        } else {
            0
        };
        room.admitted_ns[id] = now;
        room.active += 1;
        room.admitted_total += 1;
        let dc = id % (cfg.datacenters as usize).max(1);
        room.dc.admitted(dc);
        room.admissions.push((now, buyer));
        ctx.metrics.inc(h.admitted, 1);
        ctx.metrics.observe_ns(h.wait_ns, waited);
        let r_gen = room.session_gen[id];
        ctx.schedule_in(
            u64::from(cfg.session_ms) * MS,
            Event::SessionExpire {
                identity: buyer,
                r#gen: r_gen,
            },
        );
        if cfg.max_active.is_some() && !room.sync_armed {
            room.sync_armed = true;
            ctx.schedule_in(
                u64::from(cfg.sync_ms) * MS,
                Event::RoomSync {
                    edge: _edge_ix as u16,
                },
            );
        }
        sync_room_gauges(ctx, cfg, room, h);
        std::mem::take(&mut room.held[id])
    }

    pub(crate) fn handle_room_open(&mut self, ctx: &mut Ctx<Event>, edge_ix: usize) {
        let EdgeHandles::WaitingRoom(h) = self.hd().edges[edge_ix] else {
            return;
        };
        if let EdgeBox::WaitingRoom {
            cfg,
            open_ns,
            tick_ns,
            room,
            stream,
        } = &mut self.edge.boxes[edge_ix]
        {
            room.opened = true;
            if cfg.mode == RoomMode::ShuffledPrequeue && room.queue.len() > 1 {
                let slice = room.queue.make_contiguous();
                shuffle(slice, stream.as_mut().expect("room stream"));
            }
            if !room.queue.is_empty() && !room.tick_armed {
                room.tick_armed = true;
                let now = ctx.now().as_ns();
                ctx.schedule_in(
                    next_tick_delay(*open_ns, *tick_ns, now),
                    Event::RoomTick {
                        edge: edge_ix as u16,
                    },
                );
            }
            sync_room_gauges(ctx, cfg, room, h);
        }
    }

    pub(crate) fn handle_room_tick(&mut self, ctx: &mut Ctx<Event>, edge_ix: usize) {
        let EdgeHandles::WaitingRoom(h) = self.hd().edges[edge_ix] else {
            return;
        };
        let now = ctx.now().as_ns();
        let mut to_release = Vec::new();
        if let EdgeBox::WaitingRoom {
            cfg,
            open_ns,
            tick_ns,
            room,
            ..
        } = &mut self.edge.boxes[edge_ix]
        {
            room.tick_armed = false;
            let budget = allowed(cfg.outflow_per_s, *open_ns, now);
            while let Some(&buyer) = room.queue.front() {
                let id = buyer as usize;
                let has_live = room.held[id]
                    .iter()
                    .any(|&a| !self.attempts[a as usize].client_done);
                if !has_live {
                    room.queue.pop_front();
                    room.queued[id] = false;
                    room.waiting_count = room.waiting_count.saturating_sub(1);
                    room.wait_since[id] = u64::MAX;
                    room.held[id].clear();
                    continue;
                }
                if room.admitted_total >= budget || !room.dc_allows(buyer, cfg) {
                    break;
                }
                room.queue.pop_front();
                to_release.extend(Self::mark_room_admitted(
                    ctx, edge_ix, cfg, room, h, buyer, now,
                ));
            }
            if !room.queue.is_empty() && !room.tick_armed {
                room.tick_armed = true;
                ctx.schedule_in(
                    next_tick_delay(*open_ns, *tick_ns, now),
                    Event::RoomTick {
                        edge: edge_ix as u16,
                    },
                );
            }
            sync_room_gauges(ctx, cfg, room, h);
        }
        for a in to_release {
            self.release(ctx, a);
        }
    }

    pub(crate) fn handle_room_poll(&mut self, ctx: &mut Ctx<Event>, a: u32, tgen: u32) {
        let (done, cur_tgen, buyer, chain, hop_ix) = {
            let at = &self.attempts[a as usize];
            (
                at.client_done,
                at.tgen,
                at.buyer,
                usize::from(at.chain),
                usize::from(at.edge_hop),
            )
        };
        if done || cur_tgen != tgen {
            return;
        }
        let Some(&edge_ix) = self.topo.chains[chain].hops.get(hop_ix) else {
            return;
        };
        let EdgeHandles::WaitingRoom(h) = self.hd().edges[edge_ix] else {
            return;
        };
        let now = ctx.now().as_ns();
        let mut to_release = Vec::new();
        if let EdgeBox::WaitingRoom {
            cfg, open_ns, room, ..
        } = &mut self.edge.boxes[edge_ix]
        {
            let session_ns = u64::from(cfg.session_ms) * MS;
            if room.has_valid_session(buyer, now, session_ns) {
                to_release.push(a);
            } else {
                let budget = allowed(cfg.outflow_per_s, *open_ns, now);
                let dc_ok = room.dc_allows(buyer, cfg);
                let can_admit = now >= *open_ns
                    && dc_ok
                    && match cfg.mode {
                        RoomMode::FairTimestamp => u64::from(room.seq[buyer as usize]) < budget,
                        RoomMode::Random => room.admitted_total < budget,
                        RoomMode::Fifo | RoomMode::ShuffledPrequeue => false,
                    };
                if can_admit {
                    to_release = Self::mark_room_admitted(ctx, edge_ix, cfg, room, h, buyer, now);
                } else {
                    ctx.schedule_in(
                        u64::from(cfg.poll_ms) * MS,
                        Event::RoomPoll { attempt: a, tgen },
                    );
                }
            }
        }
        for h_a in to_release {
            self.release(ctx, h_a);
        }
    }

    pub(crate) fn handle_room_sync(&mut self, ctx: &mut Ctx<Event>, edge_ix: usize) {
        let EdgeHandles::WaitingRoom(h) = self.hd().edges[edge_ix] else {
            return;
        };
        if let EdgeBox::WaitingRoom { cfg, room, .. } = &mut self.edge.boxes[edge_ix] {
            room.sync_armed = false;
            room.dc.sync(room.active);
            if room.active > 0 || room.waiting_count > 0 || !room.queue.is_empty() {
                room.sync_armed = true;
                ctx.schedule_in(
                    u64::from(cfg.sync_ms) * MS,
                    Event::RoomSync {
                        edge: edge_ix as u16,
                    },
                );
            }
            sync_room_gauges(ctx, cfg, room, h);
        }
    }

    pub(crate) fn handle_session_expire(&mut self, ctx: &mut Ctx<Event>, id: u32, r_gen: u32) {
        let i = id as usize;
        for edge_ix in 0..self.edge.boxes.len() {
            let eh = self.hd().edges[edge_ix];
            if let (EdgeBox::WaitingRoom { cfg, room, .. }, EdgeHandles::WaitingRoom(h)) =
                (&mut self.edge.boxes[edge_ix], eh)
                && room.session_gen[i] == r_gen
                && room.admitted_ns[i] != u64::MAX
            {
                room.admitted_ns[i] = u64::MAX;
                room.session_gen[i] += 1;
                room.seq[i] = u32::MAX;
                room.active -= 1;
                ctx.metrics.inc(h.sessions_expired, 1);
                sync_room_gauges(ctx, cfg, room, h);
            }
        }
    }

    pub(crate) fn end_room_session(&mut self, ctx: &mut Ctx<Event>, buyer: u32) {
        let i = buyer as usize;
        for edge_ix in 0..self.edge.boxes.len() {
            let eh = self.hd().edges[edge_ix];
            if let (EdgeBox::WaitingRoom { cfg, room, .. }, EdgeHandles::WaitingRoom(h)) =
                (&mut self.edge.boxes[edge_ix], eh)
                && room.admitted_ns[i] != u64::MAX
            {
                room.admitted_ns[i] = u64::MAX;
                room.session_gen[i] += 1;
                room.active -= 1;
                sync_room_gauges(ctx, cfg, room, h);
            }
        }
    }

    pub(crate) fn room_on_abandon(&mut self, ctx: &mut Ctx<Event>, buyer: u32) {
        let i = buyer as usize;
        for edge_ix in 0..self.edge.boxes.len() {
            let eh = self.hd().edges[edge_ix];
            if let (EdgeBox::WaitingRoom { cfg, room, .. }, EdgeHandles::WaitingRoom(h)) =
                (&mut self.edge.boxes[edge_ix], eh)
                && matches!(cfg.mode, RoomMode::FairTimestamp | RoomMode::Random)
                && room.queued[i]
                && room.held[i]
                    .iter()
                    .all(|&a| self.attempts[a as usize].client_done)
            {
                room.queued[i] = false;
                room.waiting_count = room.waiting_count.saturating_sub(1);
                room.wait_since[i] = u64::MAX;
                room.held[i].clear();
                sync_room_gauges(ctx, cfg, room, h);
            }
        }
    }

    fn start_cdn_fetch(
        ctx: &mut Ctx<Event>,
        edge_ix: usize,
        cfg: &CdnConfig,
        origin: &mut Servers,
        h: crate::metrics::CdnHandles,
        stream: &mut Xoshiro256PlusPlus,
        fid: u32,
    ) {
        ctx.metrics.inc(h.origin_fetches, 1);
        if origin.acquire(fid) {
            let d = cfg.origin_time.sample_ns(stream);
            ctx.schedule_in(
                d,
                Event::OriginDone {
                    edge: edge_ix as u16,
                    fetch: fid,
                },
            );
        }
        ctx.metrics.set_gauge(h.queue_depth, origin.queued() as f64);
    }

    pub(crate) fn handle_origin_done(&mut self, ctx: &mut Ctx<Event>, edge_ix: usize, fid: u32) {
        let EdgeHandles::Cdn(h) = self.hd().edges[edge_ix] else {
            return;
        };
        let now = ctx.now().as_ns();
        let mut releases: Vec<(u32, u64)> = Vec::new();
        if let EdgeBox::Cdn {
            cfg,
            page,
            origin,
            fetches,
            stream,
        } = &mut self.edge.boxes[edge_ix]
        {
            let s = stream.as_mut().expect("cdn stream");
            let mut waiters = std::mem::take(&mut fetches.get_mut(fid).waiters);
            fetches.remove(fid);
            if let Some(next_fid) = origin.release() {
                let d = cfg.origin_time.sample_ns(s);
                ctx.schedule_in(
                    d,
                    Event::OriginDone {
                        edge: edge_ix as u16,
                        fetch: next_fid,
                    },
                );
            }
            if !cfg.cacheable && cfg.collapsing && !cfg.hit_for_miss {
                if let Some(w) = waiters.pop_front() {
                    let edge_ns = cfg.edge_time.sample_ns(s);
                    releases.push((w, edge_ns));
                }
                if !waiters.is_empty() {
                    let next_fid = fetches.insert(OriginFetch { waiters });
                    page.leader = Some(next_fid);
                    Self::start_cdn_fetch(ctx, edge_ix, cfg, origin, h, s, next_fid);
                } else if page.leader == Some(fid) {
                    page.leader = None;
                }
            } else {
                if cfg.cacheable {
                    page.on_fetched(cfg, now);
                } else if page.leader == Some(fid) {
                    page.leader = None;
                }
                for w in waiters {
                    let edge_ns = cfg.edge_time.sample_ns(s);
                    releases.push((w, edge_ns));
                }
            }
            ctx.metrics.set_gauge(h.queue_depth, origin.queued() as f64);
        }
        for (a, edge_ns) in releases {
            self.release_after(ctx, a, edge_ns);
        }
    }

    pub(crate) fn handle_lottery_draw(&mut self, ctx: &mut Ctx<Event>, edge_ix: usize) {
        let EdgeHandles::Lottery(h) = self.hd().edges[edge_ix] else {
            return;
        };
        let now = ctx.now().as_ns();
        let (winners, loser_count, notify_dist) = {
            let EdgeBox::Lottery {
                cfg,
                lottery,
                stream,
            } = &mut self.edge.boxes[edge_ix]
            else {
                return;
            };
            lottery.drawn = true;
            let k = draw(
                &mut lottery.entries,
                cfg.tokens as usize,
                stream.as_mut().expect("lottery stream"),
            );
            let mut winners = Vec::with_capacity(k);
            for &id in &lottery.entries[..k] {
                if lottery.token_ns[id as usize] == u64::MAX {
                    lottery.token_ns[id as usize] = now;
                    winners.push(id);
                }
            }
            (winners, lottery.entries.len() - k, cfg.notify.clone())
        };
        for id in winners {
            let is_bot = self.buyers[id as usize].bot != NONE;
            ctx.metrics
                .inc(if is_bot { h.issued_bot } else { h.issued_human }, 1);
            let delay = notify_dist.sample_ns(&mut trait_rng(self.seed, id, TAG_NOTIFY));
            self.count_client(ctx.now().as_ns() + delay);
            ctx.schedule_in(delay, Event::TokenNotify { identity: id });
        }
        if loser_count > 0 {
            ctx.metrics.inc(h.losers, loser_count as u64);
        }
    }
}
