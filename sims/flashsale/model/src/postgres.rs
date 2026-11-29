//! Postgres stock store: the statement pipeline (row lock, CPU, statement snapshots), the
//! strategy programs, commit and abort. It owns the DB state and tells the request flow what to
//! do next through `Effect`s; `model.rs` never touches rows directly. READ COMMITTED gives each
//! statement its own snapshot. REPEATABLE READ and SERIALIZABLE (ruling P2a-3) keep the first
//! statement's snapshot and fail with 40001 when a row lock is granted on a row changed since.

use failcraft_engine_core::{Ctx, SampleNs, SimTime, Xoshiro256PlusPlus};
use failcraft_schema::{AbortReason, Isolation, PerUserLimitCheck, Sku, StockStrategy};

use crate::entities::{
    Ev, EvKind, NONE, Order, OrderStatus, Outcome, Slab, Snapshot, Txn, TxnKind,
};
use crate::locks::{Applied, Row, RowLock, apply_write, rr_conflict};
use crate::model::{Event, FlashSale, MS, StockView};
use crate::resources::Servers;

/// P2a: every buyer targets SKU 0.
const SKU: usize = 0;

/// What the request flow must do after a DB call.
#[derive(Clone, Copy)]
pub(crate) enum Effect {
    /// The txn's next step is `App`: spend `app_time` on the checkout thread, then `resume`.
    App { attempt: u32 },
    /// The txn is over and freed; its connection goes back to the pool.
    Done { attempt: u32, end: End },
    /// The gate refused a connection (`too_many_clients`); the attempt holds none. Deferred
    /// because a thread handoff calls `connect`: answering at once would recurse once per
    /// queued thread.
    TooManyClients { attempt: u32 },
}

#[derive(Clone, Copy)]
pub(crate) enum End {
    Committed(Outcome),
    Aborted(AbortReason),
}

/// One step of a transaction program. Update deltas apply to the value the txn read.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    /// `app_time` on the checkout thread; not a statement.
    App,
    CountUserOrders,
    Read,
    ReadForUpdate,
    /// `UPDATE … SET stock = <read value + delta>`
    UpdateLiteral(i64),
    /// `UPDATE … SET stock = <read value + delta> WHERE version = <read version>`
    UpdateIfVersion(i64),
    /// `UPDATE … SET stock = stock - 1 WHERE stock >= 1`
    UpdateDecrementIf,
    InsertOrder,
    Commit,
}

impl Step {
    fn locks_row(self) -> bool {
        matches!(
            self,
            Step::ReadForUpdate
                | Step::UpdateLiteral(_)
                | Step::UpdateIfVersion(_)
                | Step::UpdateDecrementIf
        )
    }
}

// Purchase programs. Step 0, the naive per-user count, runs only with
// `per_user_limit_check: naive`. A decrement of a stock <= 0 jumps to the final `Commit`
// without an order: sold out.
const NAIVE_RMW: &[Step] = &[
    Step::CountUserOrders,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::InsertOrder,
    Step::Commit,
];
const SELECT_FOR_UPDATE: &[Step] = &[
    Step::CountUserOrders,
    Step::ReadForUpdate,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::InsertOrder,
    Step::Commit,
];
const OPTIMISTIC: &[Step] = &[
    Step::CountUserOrders,
    Step::Read,
    Step::App,
    Step::UpdateIfVersion(-1),
    Step::InsertOrder,
    Step::Commit,
];
const CONDITIONAL_UPDATE: &[Step] = &[
    Step::CountUserOrders,
    Step::App,
    Step::UpdateDecrementIf,
    Step::InsertOrder,
    Step::Commit,
];

fn purchase(s: &StockStrategy) -> &'static [Step] {
    match s {
        StockStrategy::NaiveRmw {} => NAIVE_RMW,
        StockStrategy::SelectForUpdate {} => SELECT_FOR_UPDATE,
        StockStrategy::Optimistic { .. } => OPTIMISTIC,
        StockStrategy::ConditionalUpdate {} => CONDITIONAL_UPDATE,
    }
}

struct Store {
    /// `cpu_cores` FIFO servers; lock waits never hold one.
    cpu: Servers,
    /// `box/{id}/db`: statement and commit samples.
    stream: Xoshiro256PlusPlus,
}

struct SkuTruth {
    true_remaining: i64,
    orders_created: u64,
    confirmed: u64,
    lost_updates: u64,
}

/// DB state. Every store shares one logical stock table (rows, row locks, commit sequence);
/// each store has its own CPU and stream.
pub(crate) struct Db {
    stores: Vec<Store>,
    rows: Vec<Row>,
    locks: Vec<RowLock>,
    skus: Vec<SkuTruth>,
    commit_seq: u64,
    /// Statement counter shared by every txn, so an event for a freed and reused txn slot
    /// stays stale.
    stmt_seq: u32,
    txns: Slab<Txn>,
}

impl Db {
    pub(crate) fn new(skus: &[Sku], txns: usize, lock_waiters: usize) -> Db {
        // validation caps stock at 2^53 - 1, so it fits an i64
        Db {
            stores: Vec::new(),
            rows: skus
                .iter()
                .map(|s| Row {
                    value: s.stock as i64,
                    version: 0,
                    last_commit_seq: 0,
                    last_read: None,
                    last_write: None,
                })
                .collect(),
            locks: (0..skus.len())
                .map(|i| RowLock::new(if i == SKU { lock_waiters } else { 0 }))
                .collect(),
            skus: skus
                .iter()
                .map(|s| SkuTruth {
                    true_remaining: s.stock as i64,
                    orders_created: 0,
                    confirmed: 0,
                    lost_updates: 0,
                })
                .collect(),
            commit_seq: 0,
            stmt_seq: 0,
            txns: Slab::with_capacity(txns),
        }
    }

    /// Adds the next store (topology order).
    pub(crate) fn open_store(&mut self, cores: u32, stream: Xoshiro256PlusPlus, waiters: usize) {
        self.stores.push(Store {
            cpu: Servers::new(cores, waiters),
            stream,
        });
    }

    pub(crate) fn stock_view(&self, sku: usize) -> StockView {
        let (r, k) = (&self.rows[sku], &self.skus[sku]);
        StockView {
            row_value: r.value,
            version: r.version,
            orders_created: k.orders_created,
            confirmed: k.confirmed,
            true_remaining: k.true_remaining,
            lost_updates: k.lost_updates,
        }
    }
}

impl FlashSale {
    /// Starts a purchase transaction for an attempt that holds a connection.
    pub(crate) fn begin_purchase(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let (c, _) = self.locate(a);
        let naive = self.topo.checkouts[c].cfg.per_user_limit_check == PerUserLimitCheck::Naive;
        let t = self.db.txns.insert(Txn {
            attempt: a,
            kind: TxnKind::Purchase,
            step: u8::from(!naive),
            seq: 0,
            view: Snapshot {
                seq: 0,
                value: 0,
                version: 0,
                truth: 0,
            },
            snapshot: None,
            holds_lock: false,
            read: None,
            write: None,
            observed_truth: 0,
            order: NONE,
            submitted_ns: 0,
            in_service: false,
        });
        self.attempts[a as usize].txn = t;
        self.issue(ctx, t);
    }

    /// The attempt's `App` step is over: run the next step.
    pub(crate) fn resume(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let t = self.attempts[a as usize].txn;
        self.advance(ctx, t);
    }

    pub(crate) fn stmt_done(&mut self, ctx: &mut Ctx<Event>, t: u32, seq: u32) {
        if self.db.txns.get(t).seq != seq {
            return; // stale: the txn moved on or ended
        }
        let retired = self.next_seq();
        let txn = self.db.txns.get_mut(t);
        txn.seq = retired; // the statement is over: a WaitTimeout armed for it goes stale
        txn.in_service = false;
        let s = self.store_of(t);
        if let Some(next) = self.db.stores[s].cpu.release() {
            self.start_service(ctx, next);
        }
        self.apply(ctx, t);
    }

    /// A statement still waiting for the row lock or a core at its deadline aborts with
    /// `Timeout`. Stale (the statement completed or the txn ended) or in service: nothing.
    pub(crate) fn wait_timeout(&mut self, ctx: &mut Ctx<Event>, t: u32, seq: u32) {
        let txn = self.db.txns.get(t);
        if txn.seq != seq || txn.in_service {
            return;
        }
        if self.step_of(t).locks_row() && !txn.holds_lock {
            self.db.locks[SKU].cancel(t);
        } else {
            let s = self.store_of(t);
            self.db.stores[s].cpu.remove(t);
        }
        self.abort(ctx, t, AbortReason::Timeout);
    }

    fn store_of(&self, t: u32) -> usize {
        self.locate(self.db.txns.get(t).attempt).1
    }

    fn step_of(&self, t: u32) -> Step {
        let txn = self.db.txns.get(t);
        let s = self.locate(txn.attempt).1;
        purchase(&self.topo.stores[s].1.strategy)[usize::from(txn.step)]
    }

    /// `(value, version)` the txn read; programs read before they write.
    fn read_of(&self, t: u32) -> (i64, u64) {
        let (v, ver, _) = self
            .db
            .txns
            .get(t)
            .read
            .expect("programs read before they write");
        (v, ver)
    }

    fn next_seq(&mut self) -> u32 {
        self.db.stmt_seq = self.db.stmt_seq.wrapping_add(1);
        self.db.stmt_seq
    }

    /// A store-side domain event: box = the txn's postgres box.
    fn emit_db(&mut self, now: u64, t: u32, kind: EvKind) -> Ev {
        let a = self.db.txns.get(t).attempt;
        let pg = self.topo.stores[self.locate(a).1].0 as u16;
        let buyer = self.attempts[a as usize].buyer;
        self.emit(now, pg, buyer, a, kind)
    }

    fn advance(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        self.db.txns.get_mut(t).step += 1;
        self.issue(ctx, t);
    }

    /// Runs the step at `txn.step`.
    fn issue(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        match self.step_of(t) {
            Step::App => {
                let attempt = self.db.txns.get(t).attempt;
                self.effects.push_back(Effect::App { attempt });
            }
            Step::UpdateLiteral(d) | Step::UpdateIfVersion(d)
                if d < 0 && self.read_of(t).0 <= 0 =>
            {
                self.sold_out(ctx, t)
            }
            _ => self.submit(ctx, t),
        }
    }

    /// "→ SoldOut": issue the final `Commit` with no order.
    fn sold_out(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let s = self.store_of(t);
        let last = purchase(&self.topo.stores[s].1.strategy).len() - 1;
        self.db.txns.get_mut(t).step = last as u8;
        self.submit(ctx, t);
    }

    fn submit(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let now = ctx.now().as_ns();
        let step = self.step_of(t);
        let repeatable = self.topo.stores[self.store_of(t)].1.isolation != Isolation::ReadCommitted;
        let row = &self.db.rows[SKU];
        let view = Snapshot {
            seq: self.db.commit_seq,
            value: row.value,
            version: row.version,
            truth: self.db.skus[SKU].true_remaining,
        };
        let seq = self.next_seq();
        let txn = self.db.txns.get_mut(t);
        txn.seq = seq;
        txn.submitted_ns = now;
        txn.view = view; // READ COMMITTED: each statement sees what was committed before it
        if repeatable {
            // [RR] the txn keeps the snapshot of its first statement
            txn.view = *txn.snapshot.get_or_insert(view);
        }
        if step.locks_row() && !txn.holds_lock {
            if self.db.locks[SKU].request(t) {
                if !self.on_lock(ctx, t, false) {
                    self.pass_lock(ctx, t);
                }
            } else {
                self.emit_db(now, t, EvKind::LockWait { sku: SKU as u16 });
                self.arm_wait_timeout(ctx, t);
            }
        } else {
            self.request_cpu(ctx, t, false);
        }
    }

    /// The lock is granted at submit, or handed to a waiter (`armed`: its wait timeout already
    /// runs). Returns false when 40001 aborts `t` instead; the caller then passes the lock on.
    fn on_lock(&mut self, ctx: &mut Ctx<Event>, t: u32, armed: bool) -> bool {
        let now = ctx.now().as_ns();
        let txn = self.db.txns.get_mut(t);
        txn.holds_lock = true;
        self.counts.lock_waits += u64::from(now > txn.submitted_ns);
        let snapshot = txn.snapshot; // only REPEATABLE READ txns keep one
        self.emit_db(now, t, EvKind::LockAcquire { sku: SKU as u16 });
        // [RR] the row changed since the txn snapshot: 40001 (first updater wins)
        if let Some(snap) = snapshot
            && rr_conflict(&snap, &self.db.rows[SKU])
        {
            self.db.txns.get_mut(t).holds_lock = false; // the caller passes it on
            self.abort(ctx, t, AbortReason::SerializationFailure);
            return false;
        }
        self.request_cpu(ctx, t, armed);
        true
    }

    /// The pipeline's `to_cpu`: a core now, or the FIFO run queue under the wait timeout,
    /// unless it is already `armed` or the step is `Commit` (a COMMIT always completes).
    fn request_cpu(&mut self, ctx: &mut Ctx<Event>, t: u32, armed: bool) {
        let s = self.store_of(t);
        if self.db.stores[s].cpu.acquire(t) {
            self.start_service(ctx, t);
        } else if !armed && self.step_of(t) != Step::Commit {
            self.arm_wait_timeout(ctx, t);
        }
    }

    /// `WaitTimeout` at `submitted_ns + db_timeout_ms`; armed at most once per statement.
    fn arm_wait_timeout(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let txn = self.db.txns.get(t);
        let ms = self.topo.checkouts[self.locate(txn.attempt).0]
            .cfg
            .db_timeout_ms;
        let at = txn.submitted_ns.saturating_add(u64::from(ms) * MS);
        ctx.schedule_at(
            SimTime(at),
            Event::WaitTimeout {
                txn: t,
                seq: txn.seq,
            },
        );
    }

    fn start_service(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let (s, commit) = (self.store_of(t), self.step_of(t) == Step::Commit);
        let cfg = &self.topo.stores[s].1;
        let dist = if commit {
            &cfg.commit_time
        } else {
            &cfg.stmt_time
        };
        let d = dist.sample_ns(&mut self.db.stores[s].stream);
        let txn = self.db.txns.get_mut(t);
        txn.in_service = true;
        ctx.schedule_in(
            d,
            Event::StmtDone {
                txn: t,
                seq: txn.seq,
            },
        );
    }

    /// The statement finished its service: apply it, then run the next step.
    fn apply(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let now = ctx.now().as_ns();
        let sku = SKU as u16;
        match self.step_of(t) {
            Step::App => unreachable!("App is not a statement"),
            Step::CountUserOrders => {} // Task 9: compare the buyer's visible orders with the limit
            Step::Read => {
                let view = self.db.txns.get(t).view;
                let ev = self.emit_db(
                    now,
                    t,
                    EvKind::Read {
                        sku,
                        value: view.value,
                    },
                );
                let txn = self.db.txns.get_mut(t);
                txn.read = Some((view.value, view.version, ev));
                txn.observed_truth = view.truth;
            }
            Step::ReadForUpdate => {
                let (value, version) = (self.db.rows[SKU].value, self.db.rows[SKU].version);
                let ev = self.emit_db(now, t, EvKind::Read { sku, value });
                let truth = self.db.skus[SKU].true_remaining;
                let txn = self.db.txns.get_mut(t);
                txn.read = Some((value, version, ev));
                txn.observed_truth = truth;
            }
            Step::UpdateLiteral(d) => {
                let (v, ver) = self.read_of(t);
                let ev = self.emit_db(now, t, EvKind::Write { sku, value: v + d });
                self.db.txns.get_mut(t).write = Some((v + d, ver, ev));
            }
            Step::UpdateIfVersion(d) => {
                let (v, ver) = self.read_of(t);
                if self.db.rows[SKU].version != ver {
                    // 0 rows: the checkout re-runs the transaction
                    self.abort(ctx, t, AbortReason::OptimisticConflict);
                    return;
                }
                let ev = self.emit_db(now, t, EvKind::Write { sku, value: v + d });
                self.db.txns.get_mut(t).write = Some((v + d, ver, ev));
            }
            Step::UpdateDecrementIf => {
                // READ COMMITTED re-evaluates the WHERE on the latest committed row
                let (v, ver) = (self.db.rows[SKU].value, self.db.rows[SKU].version);
                let ev = self.emit_db(now, t, EvKind::Read { sku, value: v });
                let truth = self.db.skus[SKU].true_remaining;
                let txn = self.db.txns.get_mut(t);
                txn.read = Some((v, ver, ev));
                txn.observed_truth = truth;
                if v < 1 {
                    // 0 rows: the lock goes at once
                    self.release_lock(ctx, t);
                    self.sold_out(ctx, t);
                    return;
                }
                let ev = self.emit_db(now, t, EvKind::Write { sku, value: v - 1 });
                self.db.txns.get_mut(t).write = Some((v - 1, ver, ev));
            }
            Step::InsertOrder => {
                // Task 9: the unique_constraint check runs here.
                let a = self.db.txns.get(t).attempt;
                let co = &self.topo.checkouts[self.locate(a).0];
                let (checkout_box, needs_payment) = (co.box_ix as u16, co.payment.is_some());
                let buyer = self.attempts[a as usize].buyer;
                let id = self.orders.len() as u32;
                let created_ev = self.emit(now, checkout_box, buyer, a, EvKind::OrderCreated(id));
                let b = &mut self.buyers[buyer as usize];
                self.orders.push(Order {
                    buyer,
                    key: buyer, // idempotency key (buyer, intent 0)
                    sku,
                    status: OrderStatus::Uncommitted,
                    needs_payment,
                    commit_seq: 0,
                    created_ev,
                    capture_ev: None,
                    captures: 0,
                    next_for_buyer: b.first_order,
                });
                b.first_order = id;
                self.db.txns.get_mut(t).order = id;
            }
            Step::Commit => {
                self.commit(ctx, t);
                return;
            }
        }
        self.advance(ctx, t);
    }

    /// Releases `t`'s row lock; the next waiter (FIFO) gets it.
    fn release_lock(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        self.db.txns.get_mut(t).holds_lock = false;
        self.pass_lock(ctx, t);
    }

    /// Hands the lock `t` held down the FIFO queue. A grantee that 40001 aborts passes it
    /// straight on: a loop, not recursion, because a hot row can queue thousands of them.
    fn pass_lock(&mut self, ctx: &mut Ctx<Event>, mut t: u32) {
        while let Some(next) = self.db.locks[SKU].release(t) {
            if self.on_lock(ctx, next, true) {
                return;
            }
            t = next;
        }
    }

    fn commit(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let now = ctx.now().as_ns();
        self.db.commit_seq += 1;
        let seq = self.db.commit_seq;
        let txn = self.db.txns.get(t);
        let (a, write, read_ev, order, holds) = (
            txn.attempt,
            txn.write,
            txn.read.map(|r| r.2),
            txn.order,
            txn.holds_lock,
        );
        if let Some((value, read_version, write_ev)) = write
            && let Applied::LostUpdate { .. } = apply_write(
                &mut self.db.rows[SKU],
                value,
                read_version,
                seq,
                read_ev,
                Some(write_ev),
            )
        {
            // Task 10: truth.lost_update([overwritten[0], read_ev, overwritten[1], Some(write_ev)])
            self.db.skus[SKU].lost_updates += 1;
        }
        if order != NONE {
            let o = &mut self.orders[order as usize];
            let truth = &mut self.db.skus[usize::from(o.sku)];
            o.commit_seq = seq;
            truth.true_remaining -= 1;
            truth.orders_created += 1;
            if o.needs_payment {
                o.status = OrderStatus::Pending;
            } else {
                o.status = OrderStatus::Confirmed;
                truth.confirmed += 1;
            }
        }
        self.emit_db(now, t, EvKind::Commit);
        if holds {
            self.release_lock(ctx, t);
        }
        let outcome = if order == NONE {
            Outcome::SoldOut // Task 9: or LimitExceeded
        } else {
            Outcome::Ok
        };
        self.free(t, a, End::Committed(outcome));
    }

    /// Ends `t` without committing; a held row lock goes to the next waiter. `t` waits in no
    /// queue here: `wait_timeout` takes it out of the lock or CPU queue first.
    fn abort(&mut self, ctx: &mut Ctx<Event>, t: u32, reason: AbortReason) {
        let now = ctx.now().as_ns();
        let seq = self.next_seq();
        let txn = self.db.txns.get_mut(t);
        txn.seq = seq; // pending StmtDone / WaitTimeout events go stale
        let (a, holds, order) = (txn.attempt, txn.holds_lock, txn.order);
        if order != NONE {
            self.orders[order as usize].status = OrderStatus::Aborted;
        }
        self.emit_db(now, t, EvKind::Abort(reason));
        self.free(t, a, End::Aborted(reason));
        if holds {
            self.pass_lock(ctx, t); // only the id is used: the slot is free now
        }
    }

    fn free(&mut self, t: u32, a: u32, end: End) {
        self.db.txns.remove(t);
        self.attempts[a as usize].txn = NONE;
        self.effects.push_back(Effect::Done { attempt: a, end });
    }
}
