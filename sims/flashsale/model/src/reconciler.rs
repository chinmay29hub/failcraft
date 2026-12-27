//! D13/D15/D20: background stock & payment reconciler (`reconciler`).

use std::collections::VecDeque;

use failcraft_engine_core::Ctx;

use crate::entities::{EvKind, NONE, OrderStatus, TxnKind};
use crate::fakepay::PayStatus;
use crate::kv::KvOp;
use crate::metrics;
use crate::model::{Event, FlashSale, MS};
use crate::payment::Caller;
use crate::resources::{Pool, PoolGrant};
use crate::sql::End;

pub(crate) struct Reconciler {
    pub pool: Pool,
    pub conn: u32,
    pub actions: VecDeque<(u32, TxnKind)>,
    pub active_op: Option<(u32, TxnKind)>,
    pub scanned_live: Vec<i64>,
}

impl Reconciler {
    pub(crate) fn new(skus: usize) -> Reconciler {
        Reconciler {
            pool: Pool::new(1, 1),
            conn: NONE,
            actions: VecDeque::new(),
            active_op: None,
            scanned_live: vec![0; skus],
        }
    }
}

impl FlashSale {
    pub(crate) fn reconciler_read(&mut self, r: usize) {
        if self.reconcilers[r].active_op.is_some() {
            return;
        }
        for sku in 0..self.scenario.skus.len() {
            let live = self
                .orders
                .iter()
                .filter(|o| {
                    usize::from(o.sku) == sku
                        && matches!(o.status, OrderStatus::Pending | OrderStatus::Confirmed)
                })
                .count() as i64;
            self.reconcilers[r].scanned_live[sku] = live;
        }
    }

    pub(crate) fn reconciler_by_box(&self, box_ix: u16) -> Option<usize> {
        self.topo
            .reconcilers
            .iter()
            .position(|r| r.box_ix == usize::from(box_ix))
    }

    pub(crate) fn reconcile_tick(&mut self, ctx: &mut Ctx<Event>, r: usize) {
        let rt = &self.topo.reconcilers[r];
        let d = u64::from(rt.cfg.interval_ms) * MS;
        ctx.schedule_in(
            d,
            Event::ReconcileTick {
                reconciler: r as u16,
            },
        );
        if (!rt.cfg.repair_stock && !rt.cfg.repair_payments) || self.reconcilers[r].conn != NONE {
            return;
        }
        let Some(s_order) = rt.order_store else {
            return;
        };
        let box_ix = rt.box_ix as u16;
        match self.reconcilers[r]
            .pool
            .acquire(0, &mut self.gates[s_order])
        {
            PoolGrant::Granted(conn) => {
                self.reconcilers[r].conn = conn;
                self.reconcilers[r].active_op = None;
                self.store_gauges(ctx, s_order);
                self.begin_txn_for(ctx, Caller::System(box_ix));
            }
            PoolGrant::TooManyClients | PoolGrant::Queued => {
                self.store_gauges(ctx, s_order);
            }
        }
    }

    pub(crate) fn reconciler_done(&mut self, ctx: &mut Ctx<Event>, r: usize, end: End) {
        let conn = self.reconcilers[r].conn;
        self.reconcilers[r].conn = NONE;
        if conn != NONE {
            let _ = self.reconcilers[r].pool.release(conn);
        }
        let s_order = self.topo.reconcilers[r]
            .order_store
            .expect("reconciler running txn has order_store");
        self.store_gauges(ctx, s_order);

        if let Some((_, kind)) = self.reconcilers[r].active_op.take() {
            if matches!(end, End::Committed(_)) {
                let code = match kind {
                    TxnKind::Confirm => metrics::RECON_CONFIRM,
                    TxnKind::Restore | TxnKind::Purchase => metrics::RECON_CANCEL,
                };
                ctx.metrics.inc(self.hd().reconcilers[r][code], 1);
            }
            self.start_next_reconcile_action(ctx, r);
            return;
        }
        if !matches!(end, End::Committed(_)) {
            return;
        }

        let now = ctx.now().as_ns();
        let (box_ix, repair_stock, repair_payments, settle_after_ns, kv_opt, pay_opt) = {
            let rt = &self.topo.reconcilers[r];
            (
                rt.box_ix as u16,
                rt.cfg.repair_stock,
                rt.cfg.repair_payments,
                u64::from(rt.cfg.settle_after_ms) * MS,
                rt.stock_store,
                rt.payment,
            )
        };

        if repair_stock && let Some(kv) = kv_opt {
            for sku in 0..self.scenario.skus.len() {
                let live = self.reconcilers[r].scanned_live[sku];
                let target = self.scenario.skus[sku].stock as i64 - live;
                let cur = self.kvs[kv].as_ref().expect("kv stock store").values[sku];
                if cur != target {
                    self.kv_send(
                        ctx,
                        kv,
                        NONE,
                        KvOp::SetStock {
                            sku: sku as u16,
                            value: target,
                        },
                    );
                    self.truth.emit(
                        now,
                        box_ix,
                        NONE,
                        NONE,
                        EvKind::Reconciled {
                            sku: sku as u16,
                            value: target,
                        },
                    );
                    ctx.metrics
                        .inc(self.hd().reconcilers[r][metrics::RECON_STOCK], 1);
                }
            }
        }

        if repair_payments && let Some(pay) = pay_opt {
            for id in 0..self.orders.len() {
                let (status, settling, needs_payment, captures, refunds, created_ns) = {
                    let o = &self.orders[id];
                    (
                        o.status,
                        o.settling,
                        o.needs_payment,
                        o.captures,
                        o.refunds,
                        o.created_ev.t_ns,
                    )
                };
                if status == OrderStatus::Cancelled && captures > refunds {
                    self.refund(ctx, id as u32);
                    ctx.metrics
                        .inc(self.hd().reconcilers[r][metrics::RECON_REFUND], 1);
                } else if status == OrderStatus::Pending
                    && settling.is_none()
                    && needs_payment
                    && now.saturating_sub(created_ns) >= settle_after_ns
                {
                    let oid = id as u32;
                    let provider = &self.pay_boxes[pay].provider;
                    let kind = match provider.status(oid) {
                        Some(PayStatus::Captured | PayStatus::Authorized) => Some(TxnKind::Confirm),
                        Some(PayStatus::Declined | PayStatus::Failed) => Some(TxnKind::Restore),
                        None if !provider.contains(oid) => Some(TxnKind::Restore),
                        _ => None,
                    };
                    if let Some(kind) = kind {
                        self.orders[id].settling = Some(kind);
                        self.reconcilers[r].actions.push_back((oid, kind));
                    }
                }
            }
            self.start_next_reconcile_action(ctx, r);
        }
    }

    fn start_next_reconcile_action(&mut self, ctx: &mut Ctx<Event>, r: usize) {
        let Some((order, kind)) = self.reconcilers[r].actions.pop_front() else {
            return;
        };
        let rt = &self.topo.reconcilers[r];
        let s_order = rt.order_store.expect("reconciler action has order_store");
        let box_ix = rt.box_ix as u16;
        match self.reconcilers[r]
            .pool
            .acquire(0, &mut self.gates[s_order])
        {
            PoolGrant::Granted(conn) => {
                self.reconcilers[r].conn = conn;
                self.reconcilers[r].active_op = Some((order, kind));
                self.store_gauges(ctx, s_order);
                self.begin_txn_for(ctx, Caller::System(box_ix));
            }
            PoolGrant::TooManyClients | PoolGrant::Queued => {
                // Restore settling so a future tick can retry.
                self.orders[order as usize].settling = None;
                self.reconcilers[r].actions.clear();
                self.store_gauges(ctx, s_order);
            }
        }
    }
}
