//! D19: transactional outbox relay (polling and CDC), feeding `OrderCreated` messages to a queue.

use std::collections::VecDeque;

use failcraft_engine_core::{Ctx, SampleNs, Xoshiro256PlusPlus, unit_f64};
use failcraft_schema::OutboxMode;

use crate::entities::NONE;
use crate::model::{Event, FlashSale, MS};
use crate::payment::Caller;
use crate::queue::{MsgKind, Producer};
use crate::resources::{Pool, PoolGrant};
use crate::sql::End;

pub(crate) struct Relay {
    pub unsent: VecDeque<u32 /*order*/>,
    pub sending: Vec<u32>,
    pub up: bool,
    pub r#gen: u32,
    pub crash: Xoshiro256PlusPlus,
    pub lag: Xoshiro256PlusPlus,
    pub pool: Pool,
    pub conn: u32,
    pub published: u64,
    pub republished: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct RelayView {
    pub unsent: u32,
    pub published: u64,
    pub republished: u64,
}

impl Relay {
    pub(crate) fn new(crash: Xoshiro256PlusPlus, lag: Xoshiro256PlusPlus, reserve: usize) -> Relay {
        Relay {
            unsent: VecDeque::with_capacity(reserve),
            sending: Vec::new(),
            up: true,
            r#gen: 0,
            crash,
            lag,
            pool: Pool::new(1, 1),
            conn: NONE,
            published: 0,
            republished: 0,
        }
    }
}

impl FlashSale {
    pub fn relay_view(&self, r: usize) -> RelayView {
        let rl = &self.relays[r];
        RelayView {
            unsent: (rl.unsent.len() + rl.sending.len()) as u32,
            published: rl.published,
            republished: rl.republished,
        }
    }

    pub(crate) fn relay_by_box(&self, box_ix: u16) -> Option<usize> {
        self.topo
            .relays
            .iter()
            .position(|r| r.box_ix == usize::from(box_ix))
    }

    pub(crate) fn store_has_relay(&self, store: usize) -> bool {
        self.topo.relays.iter().any(|r| r.source == store)
    }

    pub(crate) fn store_relay_worker_pays(&self, store: usize) -> bool {
        self.topo.relays.iter().any(|r| {
            r.source == store
                && self
                    .topo
                    .workers
                    .iter()
                    .any(|w| w.queue == r.queue && w.payment.is_some())
        })
    }

    pub(crate) fn relay_gauges(&self, ctx: &mut Ctx<Event>, r: usize) {
        let rl = &self.relays[r];
        let pending = (rl.unsent.len() + rl.sending.len()) as f64;
        let h = &self.hd().relays[r];
        ctx.metrics.set_gauge(h.outbox_pending, pending);
        if let Some(wal) = h.wal_retained_rows {
            ctx.metrics.set_gauge(wal, pending);
        }
    }

    /// D19: called when an order commits on `store`; queues it for polling or schedules CDC lag.
    pub(crate) fn outbox_enqueue(&mut self, ctx: &mut Ctx<Event>, store: usize, order: u32) {
        for r in 0..self.topo.relays.len() {
            if self.topo.relays[r].source != store {
                continue;
            }
            self.relays[r].unsent.push_back(order);
            self.relay_gauges(ctx, r);
            if let OutboxMode::Cdc { lag } = &self.topo.relays[r].cfg.mode {
                let d = lag.sample_ns(&mut self.relays[r].lag);
                let r#gen = self.relays[r].r#gen;
                ctx.schedule_in(
                    d,
                    Event::RelayTick {
                        relay: r as u16,
                        r#gen,
                    },
                );
            }
        }
    }

    pub(crate) fn relay_tick(&mut self, ctx: &mut Ctx<Event>, r: usize, r#gen: u32) {
        let rl = &self.relays[r];
        if !rl.up || rl.r#gen != r#gen {
            return;
        }
        match &self.topo.relays[r].cfg.mode {
            OutboxMode::Polling { interval_ms, .. } => {
                if rl.conn != NONE {
                    return;
                }
                let s = self.topo.relays[r].source;
                let box_ix = self.topo.relays[r].box_ix as u16;
                let d = u64::from(*interval_ms) * MS;
                match self.relays[r].pool.acquire(0, &mut self.gates[s]) {
                    PoolGrant::Granted(conn) => {
                        self.relays[r].conn = conn;
                        self.store_gauges(ctx, s);
                        self.begin_txn_for(ctx, Caller::System(box_ix));
                    }
                    PoolGrant::TooManyClients | PoolGrant::Queued => {
                        self.store_gauges(ctx, s);
                        ctx.schedule_in(
                            d,
                            Event::RelayTick {
                                relay: r as u16,
                                r#gen,
                            },
                        );
                    }
                }
            }
            OutboxMode::Cdc { .. } => {
                if let Some(order) = self.relays[r].unsent.pop_front() {
                    self.relays[r].sending.push(order);
                    self.relay_publish(ctx, r, order, false);
                    self.relay_gauges(ctx, r);
                    self.maybe_crash_relay(ctx, r);
                }
            }
        }
    }

    pub(crate) fn relay_poll_done(&mut self, ctx: &mut Ctx<Event>, r: usize, end: End) {
        let conn = self.relays[r].conn;
        self.relays[r].conn = NONE;
        if conn != NONE {
            let _ = self.relays[r].pool.release(conn);
        }
        if !self.relays[r].up {
            return;
        }
        let OutboxMode::Polling { interval_ms, batch } = self.topo.relays[r].cfg.mode else {
            return;
        };
        let mut crashed = false;
        if matches!(end, End::Committed(_)) {
            let mut count = 0u32;
            while count < batch
                && let Some(order) = self.relays[r].unsent.pop_front()
            {
                self.relays[r].sending.push(order);
                self.relay_publish(ctx, r, order, false);
                count += 1;
            }
            self.relay_gauges(ctx, r);
            if count > 0 {
                crashed = self.maybe_crash_relay(ctx, r);
            }
        }
        if !crashed {
            let r#gen = self.relays[r].r#gen;
            ctx.schedule_in(
                u64::from(interval_ms) * MS,
                Event::RelayTick {
                    relay: r as u16,
                    r#gen,
                },
            );
        }
    }

    fn relay_publish(&mut self, ctx: &mut Ctx<Event>, r: usize, order: u32, republish: bool) {
        let q = self.topo.relays[r].queue;
        let (sku, buyer, attempt) = {
            let o = &self.orders[order as usize];
            (o.sku, o.buyer, o.created_ev.attempt)
        };
        let rl = &mut self.relays[r];
        if republish {
            rl.republished += 1;
        } else {
            rl.published += 1;
        }
        ctx.metrics.inc(self.hd().relays[r].published, 1);
        self.publish(
            ctx,
            q,
            Producer::Relay(r as u16),
            MsgKind::OrderCreated,
            order,
            NONE,
            sku,
            buyer,
            attempt,
        );
    }

    fn maybe_crash_relay(&mut self, ctx: &mut Ctx<Event>, r: usize) -> bool {
        let cfg = &self.topo.relays[r].cfg;
        if cfg.crash_prob > 0.0 && unit_f64(&mut self.relays[r].crash) < cfg.crash_prob {
            let rl = &mut self.relays[r];
            rl.up = false;
            rl.r#gen += 1;
            let r#gen = rl.r#gen;
            let d = u64::from(cfg.restart_ms) * MS;
            ctx.schedule_in(
                d,
                Event::RelayRestart {
                    relay: r as u16,
                    r#gen,
                },
            );
            true
        } else {
            false
        }
    }

    pub(crate) fn relay_publish_ack(&mut self, ctx: &mut Ctx<Event>, r: usize, msg_id: u32) {
        if !self.relays[r].up {
            return;
        }
        let q = self.topo.relays[r].queue;
        let order = self.queues[q].msgs[msg_id as usize].order;
        if let Some(pos) = self.relays[r].sending.iter().position(|&o| o == order) {
            self.relays[r].sending.swap_remove(pos);
            self.relay_gauges(ctx, r);
        }
    }

    pub(crate) fn relay_restart(&mut self, ctx: &mut Ctx<Event>, r: usize, r#gen: u32) {
        if self.relays[r].r#gen != r#gen || self.relays[r].up {
            return;
        }
        self.relays[r].up = true;
        let sending = self.relays[r].sending.clone();
        for order in sending {
            self.relay_publish(ctx, r, order, true);
        }
        self.relay_gauges(ctx, r);
        match self.topo.relays[r].cfg.mode {
            OutboxMode::Polling { interval_ms, .. } => {
                ctx.schedule_in(
                    u64::from(interval_ms) * MS,
                    Event::RelayTick {
                        relay: r as u16,
                        r#gen,
                    },
                );
            }
            OutboxMode::Cdc { .. } => {
                for _ in 0..self.relays[r].unsent.len() {
                    ctx.schedule_in(
                        0,
                        Event::RelayTick {
                            relay: r as u16,
                            r#gen,
                        },
                    );
                }
            }
        }
    }
}
