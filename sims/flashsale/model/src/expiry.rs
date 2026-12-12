//! D20: reservation TTL and background expiry job (`reservation_expiry`).

use failcraft_engine_core::Ctx;

use crate::entities::{EvKind, NONE, OrderStatus, TxnKind};
use crate::kv::KvOp;
use crate::model::{Event, FlashSale, MS};
use crate::payment::Caller;
use crate::resources::{Pool, PoolGrant};
use crate::sql::{End, rules};
use crate::stock::{Layout, UnitStatus};

pub(crate) struct Expiry {
    pub pool: Pool,
    pub conn: u32,
    pub pending: Vec<u32>,
}

impl Expiry {
    pub(crate) fn new(batch: u32) -> Expiry {
        Expiry {
            pool: Pool::new(1, 1),
            conn: NONE,
            pending: Vec::with_capacity(batch as usize),
        }
    }
}

impl FlashSale {
    pub(crate) fn expiry_by_box(&self, box_ix: u16) -> bool {
        self.topo
            .expiry
            .as_ref()
            .is_some_and(|e| e.box_ix == usize::from(box_ix))
    }

    pub(crate) fn expiry_tick(&mut self, ctx: &mut Ctx<Event>) {
        let Some(et) = &self.topo.expiry else {
            return;
        };
        let (box_ix, s, d) = (
            et.box_ix as u16,
            et.order_store,
            u64::from(et.cfg.interval_ms) * MS,
        );
        ctx.schedule_in(d, Event::ExpiryTick);
        let Some(exp) = &mut self.expiry else {
            return;
        };
        if exp.conn != NONE {
            return;
        }
        match exp.pool.acquire(0, &mut self.gates[s]) {
            PoolGrant::Granted(conn) => {
                exp.conn = conn;
                self.store_gauges(ctx, s);
                self.begin_txn_for(ctx, Caller::System(box_ix));
            }
            PoolGrant::TooManyClients | PoolGrant::Queued => {
                self.store_gauges(ctx, s);
            }
        }
    }

    pub(crate) fn expiry_done(&mut self, ctx: &mut Ctx<Event>, _end: End) {
        let Some(exp) = &mut self.expiry else {
            return;
        };
        let conn = exp.conn;
        exp.conn = NONE;
        if conn != NONE {
            let _ = exp.pool.release(conn);
        }
        if !exp.pending.is_empty() {
            exp.pending.clear();
        }
        let s = self
            .topo
            .expiry
            .as_ref()
            .expect("expiry exists")
            .order_store;
        self.store_gauges(ctx, s);
    }

    pub(crate) fn select_expired(&mut self, now: u64) {
        let (batch, Some(exp)) = (
            self.topo
                .expiry
                .as_ref()
                .map_or(0, |e| e.cfg.batch as usize),
            self.expiry.as_mut(),
        ) else {
            return;
        };
        exp.pending.clear();
        for (id, o) in self.orders.iter().enumerate() {
            if exp.pending.len() >= batch {
                break;
            }
            if o.status == OrderStatus::Pending
                && o.settling.is_none()
                && o.needs_payment
                && o.expires_ns <= now
            {
                exp.pending.push(id as u32);
            }
        }
    }

    pub(crate) fn commit_expiry(&mut self, ctx: &mut Ctx<Event>, now: u64) {
        let orders = self
            .expiry
            .as_mut()
            .map(|e| std::mem::take(&mut e.pending))
            .unwrap_or_default();
        let (exp_box, s_stock, s_order) = {
            let et = self.topo.expiry.as_ref().expect("expiry exists");
            (et.box_ix as u16, et.stock_store, et.order_store)
        };
        let kv = self.kv_stock();
        let autocommit = !kv && rules(&self.topo.stores[s_stock].cfg).autocommit;
        let stock_box = self.topo.stores[s_stock].box_ix as u16;
        let _ = s_order;
        for order in orders {
            let o = &mut self.orders[order as usize];
            if o.status != OrderStatus::Pending || o.settling.is_some() {
                continue;
            }
            o.status = OrderStatus::Cancelled;
            o.settling = Some(TxnKind::Restore);
            let (sku, row, buyer, attempt, needs_refund) = (
                o.sku,
                o.row as usize,
                o.buyer,
                o.created_ev.attempt,
                o.captures > o.refunds,
            );
            let ix = usize::from(sku);
            if !kv {
                if self.db.stock.layout == Layout::Units {
                    self.db.stock.set_unit(row as u32, UnitStatus::Free);
                    self.db.stock.rows[row].value = 1;
                } else {
                    self.db.stock.rows[row].value += 1;
                }
                self.db.stock.rows[row].version += 1;
                if !autocommit {
                    self.db.stock.release(ix);
                }
                self.replicate_row(ctx, s_stock, row as u32);
            } else {
                if !autocommit {
                    self.db.stock.release(ix);
                }
                let kv_store = self.topo.stock_store;
                self.kv_send(ctx, kv_store, NONE, KvOp::Incr { sku });
            }
            self.sku_gauges(ctx, ix);
            self.truth
                .emit(now, exp_box, buyer, attempt, EvKind::Expired { order });
            let value = self.stock_value(ix);
            self.truth.emit(
                now,
                stock_box,
                buyer,
                attempt,
                EvKind::Restored { sku, value },
            );
            if let Some(h) = self.hd().expiry {
                ctx.metrics.inc(h, 1);
            }
            if needs_refund {
                self.pay.expired_refunds += 1;
                self.refund(ctx, order);
            }
        }
    }
}
