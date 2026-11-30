//! SQL stock stores: the statement pipeline (row lock, CPU, statement snapshots), commit and
//! abort. It owns the DB state and tells the request flow what to do next through `Effect`s;
//! `model.rs` never touches rows directly. The store's `flavor::Rules` decide what reads see:
//! Postgres READ COMMITTED gives each statement its own snapshot; REPEATABLE READ and
//! SERIALIZABLE (ruling P2a-3) keep the first statement's snapshot and fail with 40001 when a
//! row lock is granted on a row changed since. Every row access goes through `txn.row`.
//! MySQL (D4) adds SERIALIZABLE shared reads, gap locks, deadlock victims and the detection
//! cost; Postgres never takes those paths. Row per unit (D5) claims a unit row with
//! `SKIP LOCKED` instead of locking a fixed row; bucketed stock (D6) probes buckets from a
//! drawn start bucket, one statement and row lock per probe. Group commit (D7) parks purchases
//! for one coalescing writer per SKU (`group_commit.rs`). Distributed SQL (D8) runs each
//! statement on its row's (or order's) node, holds the row lock through a `RaftDone` wait after
//! every commit's core time, and makes a TiDB txn wait for one PD timestamp (`TsoDone`) before
//! its first statement. NoSQL (D9) autocommits every operation: no row locks, stock writes
//! apply FIFO per item (`nosql::LwtQueue`) behind DynamoDB's token buckets or as Cassandra
//! CAS rounds, and each write's effect and claim apply when it completes. Lock strategies
//! (D12) wrap the naive RMW program: a Redis lock taken on the checkout's kv before it and
//! released after the commit (with fencing, its token rides on the stock statements), or the
//! SKU's FIFO advisory lock, held by a store session until the commit (transaction scope) or
//! a post-commit unlock (session scope).

mod flavor;
mod group_commit;
pub(crate) mod programs;

use failcraft_engine_core::rand_core::Rng;
use failcraft_engine_core::{Ctx, SampleNs, SimTime, Xoshiro256PlusPlus};
use std::collections::VecDeque;

use failcraft_schema::{
    AbortReason, Dist, LockScope, OnEmpty, PerUserLimitCheck, RejectReason, Sku, StockStrategy,
};

use crate::entities::{
    Ev, EvKind, NONE, Order, OrderStatus, Outcome, Slab, Snapshot, Txn, TxnKind, Wait,
};
use crate::kv::{KvOp, KvReply};
use crate::locks::{Applied, GapLocks, LockMode, rr_conflict};
use crate::metrics;
use crate::model::{Event, FlashSale, MS, StockView};
use crate::nosql::{ItemBuckets, LwtQueue};
use crate::resources::Servers;
use crate::stock::{Layout, StockTable, UnitStatus};
use crate::validate::StoreCfg;
pub(crate) use flavor::times;
use flavor::{deadlock_check_ns, item_wcu, lock_wait_timeout_ms, lwt, nodes, rules, tso_time};
use group_commit::Coalescer;
use programs::{Step, program_of};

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
    /// D8: the idempotency key holds a finished outcome; answer it without running. Deferred
    /// for the same reason as `TooManyClients`.
    Replay { attempt: u32, outcome: Outcome },
    /// D13: the kv answered a command the attempt sent.
    KvReply { attempt: u32, reply: KvReply },
}

/// InnoDB's `LOCK_MAX_DEPTH_IN_DEADLOCK_CHECK`: a request that finds this many txns already
/// waiting on the lock is treated as a deadlock (D4).
const LOCK_MAX_DEPTH: usize = 200;

#[derive(Clone, Copy)]
pub(crate) enum End {
    Committed(Outcome),
    Aborted(AbortReason),
}

struct Store {
    /// D8: one FIFO server pool per node (`cores_per_node`; Postgres and MySQL are one node of
    /// `cpu_cores`). Lock waits never hold a core.
    nodes: Vec<Servers>,
    /// D8, TiDB only: the single shared PD timestamp server.
    tso: Option<Servers>,
    /// D8, distributed SQL only: the wait after every commit's core time.
    raft: Option<Dist>,
    /// `box/{id}/db`: statement and commit samples.
    stream: Xoshiro256PlusPlus,
    /// D6, bucketed stores only: `box/{id}/bucket`, the purchases' start buckets.
    bucket: Option<Xoshiro256PlusPlus>,
    /// D7, group-commit stores only: one coalescing writer per SKU.
    batches: Vec<Coalescer>,
    /// D9, NoSQL stores only: the per-item FIFO of stock writes.
    items: Option<LwtQueue>,
    /// D9, DynamoDB only: the per-item write token buckets.
    buckets: Option<ItemBuckets>,
}

/// D12: a SKU's advisory lock: the session holding it (`NONE`: free) and its FIFO waiters.
struct AdvisoryLock {
    owner: u32,
    waiters: VecDeque<u32>,
}

/// DB state. Every store shares one logical stock table (rows, row locks, commit sequence);
/// each store has its own CPU and stream.
pub(crate) struct Db {
    stores: Vec<Store>,
    pub(crate) stock: StockTable,
    commit_seq: u64,
    /// Statement counter shared by every txn, so an event for a freed and reused txn slot
    /// stays stale.
    stmt_seq: u32,
    pub(crate) txns: Slab<Txn>,
    gaps: GapLocks,
    /// D4: txns whose `InsertOrder` waits for other txns' gap locks, in arrival order.
    gap_waits: Vec<u32>,
    /// D12: per SKU, its advisory lock (used by `advisory_lock` stores only).
    advisory: Vec<AdvisoryLock>,
}

impl Db {
    /// The stock store's strategy picks the layout: one row per unit for `row_per_unit`,
    /// `buckets` rows for `bucketed`.
    pub(crate) fn new(skus: &[Sku], s: &StockStrategy, txns: usize, lock_waiters: usize) -> Db {
        let layout = match *s {
            StockStrategy::RowPerUnit { .. } => Layout::Units,
            StockStrategy::Bucketed { buckets, .. } => Layout::Buckets(buckets),
            _ => Layout::Single,
        };
        Db {
            stores: Vec::new(),
            stock: StockTable::new(skus, layout, lock_waiters),
            commit_seq: 0,
            stmt_seq: 0,
            txns: Slab::with_capacity(txns),
            gaps: GapLocks::new(txns),
            gap_waits: Vec::with_capacity(txns),
            advisory: skus
                .iter()
                .map(|_| AdvisoryLock {
                    owner: NONE,
                    waiters: VecDeque::new(),
                })
                .collect(),
        }
    }

    /// Adds the next store (topology order); `bucket` only for a bucketed store.
    pub(crate) fn open_store(
        &mut self,
        cfg: &StoreCfg,
        stream: Xoshiro256PlusPlus,
        bucket: Option<Xoshiro256PlusPlus>,
        waiters: usize,
    ) {
        let skus = self.stock.truth.len();
        let batches = match *cfg.strategy() {
            StockStrategy::GroupCommit { max_batch, .. } => (0..skus)
                .map(|_| Coalescer::new(waiters, max_batch))
                .collect(),
            _ => Vec::new(),
        };
        let (n, cores) = nodes(cfg);
        let raft = match cfg {
            StoreCfg::DistributedSql(c) => Some(c.raft_rtt.clone()),
            _ => None,
        };
        let rows = self.stock.rows.len();
        let items = matches!(cfg, StoreCfg::Nosql(_)).then(|| LwtQueue::new(rows, waiters));
        self.stores.push(Store {
            nodes: (0..n)
                .map(|_| Servers::new(cores, waiters.div_ceil(n as usize)))
                .collect(),
            tso: tso_time(cfg).map(|_| Servers::new(1, waiters)),
            raft,
            stream,
            bucket,
            batches,
            items,
            buckets: item_wcu(cfg).map(|rate| ItemBuckets::new(rows, rate)),
        });
    }

    pub(crate) fn stock_view(&self, sku: usize) -> StockView {
        let (rows, k) = (self.stock.rows_of(sku), &self.stock.truth[sku]);
        StockView {
            row_value: self.stock.row_sum(sku),
            version: self.stock.rows[rows.start as usize..rows.end as usize]
                .iter()
                .map(|r| r.version)
                .sum(),
            orders_created: k.orders_created,
            confirmed: k.confirmed,
            true_remaining: k.true_remaining,
            lost_updates: k.lost_updates,
        }
    }

    /// D5: the lowest free unit of `sku` no txn holds locked.
    pub(crate) fn first_free_unlocked(&self, sku: usize) -> Option<u32> {
        self.first_free(sku, false)
    }

    /// D5: the lowest free unit of `sku` a txn holds locked.
    pub(crate) fn first_free_locked(&self, sku: usize) -> Option<u32> {
        self.first_free(sku, true)
    }

    fn first_free(&self, sku: usize, locked: bool) -> Option<u32> {
        let st = &self.stock;
        st.units_from(sku).find(|&u| {
            st.rows[u as usize].value == 1 && st.locks[u as usize].holders().is_empty() != locked
        })
    }

    /// D5: how many free units of `sku` no txn holds locked. A txn holds at most one row lock
    /// (`txn.row`), and a free unit's holder is the txn claiming it.
    fn free_unlocked(&self, sku: usize) -> i64 {
        let rows = self.stock.rows_of(sku);
        let held = self
            .txns
            .iter()
            .filter(|x| {
                x.holds_lock && rows.contains(&x.row) && self.stock.rows[x.row as usize].value == 1
            })
            .count();
        self.stock.row_sum(sku) - held as i64
    }
}

impl FlashSale {
    /// Starts the attempt's current transaction (`phase`) on the connection it holds. Only the
    /// purchase has the `CountUserOrders` step, and only for the naive and locking-read checks.
    pub(crate) fn begin_txn(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let (c, s) = self.locate(a);
        let counts = matches!(
            self.topo.checkouts[c].cfg.per_user_limit_check,
            PerUserLimitCheck::Naive | PerUserLimitCheck::LockingRead
        );
        let kind = self.attempts[a as usize].phase;
        let first = program_of(&self.topo.stores[s].cfg, kind)[0];
        // confirm and restore work on the order the purchase committed
        let order = if kind == TxnKind::Purchase {
            NONE
        } else {
            self.attempts[a as usize].order
        };
        let row = if order != NONE {
            self.orders[order as usize].row
        } else if let Some(stream) = &mut self.db.stores[s].bucket {
            // D6: the start bucket, a system draw
            let n = self.db.stock.rows_of(0).len() as u64;
            self.db.stock.rows_of(0).start + (stream.next_u64() % n) as u32
        } else {
            self.db.stock.rows_of(0).start // P2a: every buyer buys SKU 0's single row
        };
        let t = self.db.txns.insert(Txn {
            attempt: a,
            store: s as u16,
            row,
            kind,
            step: u8::from(first == Step::CountUserOrders && !counts),
            seq: 0,
            view: Snapshot {
                seq: 0,
                value: 0,
                version: 0,
                truth: 0,
            },
            snapshot: None,
            holds_lock: false,
            shared: false,
            wait: Wait::None,
            read: None,
            write: None,
            observed_truth: 0,
            order,
            submitted_ns: 0,
            in_service: false,
            limit_exceeded: false,
            probe: 0,
            node: 0,
            orphan: false,
            server: NONE,
            token: 0,
            advisory: false,
            committed: None,
        });
        self.attempts[a as usize].txn = t;
        // D10: behind a pooler, the txn first takes a server connection
        if self.topo.checkouts[c].pooler.is_none() || self.server_acquire(ctx, t) {
            self.start_txn(ctx, t);
        }
    }

    /// Runs `t`'s first step, after its TiDB start timestamp if the store needs one.
    pub(crate) fn start_txn(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        if self.db.stores[self.store_of(t)].tso.is_some() {
            self.tso_request(ctx, t);
        } else {
            self.issue(ctx, t);
        }
    }

    /// D8 (TiDB): the txn queues FIFO on the store's PD server for its start timestamp before
    /// its first statement. The wait counts against no timeout.
    fn tso_request(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let (s, seq) = (self.store_of(t), self.next_seq());
        self.db.txns.get_mut(t).seq = seq;
        let tso = self.db.stores[s]
            .tso
            .as_mut()
            .expect("TiDB stores have a PD server");
        if tso.acquire(t) {
            self.tso_service(ctx, t);
        }
    }

    /// The PD server serves `t`: `TsoDone` after one `tso_time` sample.
    fn tso_service(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let s = self.store_of(t);
        let d = tso_time(&self.topo.stores[s].cfg)
            .expect("TiDB stores have a tso_time")
            .sample_ns(&mut self.db.stores[s].stream);
        let seq = self.db.txns.get(t).seq;
        ctx.schedule_in(d, Event::TsoDone { txn: t, seq });
    }

    /// `t` has its timestamp: the PD server takes the next waiter and `t` runs its first step.
    pub(crate) fn tso_done(&mut self, ctx: &mut Ctx<Event>, t: u32, seq: u32) {
        if self.db.txns.get(t).seq != seq {
            return; // defensive: a txn waiting for its timestamp cannot end
        }
        let s = self.store_of(t);
        let tso = self.db.stores[s]
            .tso
            .as_mut()
            .expect("TiDB stores have a PD server");
        if let Some(next) = tso.release() {
            self.tso_service(ctx, next);
        }
        self.issue(ctx, t);
    }

    /// D8: a commit's core time is over. Distributed SQL waits `raft_rtt` (no core, the row
    /// lock still held) before the commit becomes visible; other stores commit at once.
    fn replicate_commit(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let s = self.store_of(t);
        let st = &mut self.db.stores[s];
        let Some(raft) = &st.raft else {
            self.commit(ctx, t);
            return;
        };
        let d = raft.sample_ns(&mut st.stream);
        let seq = self.next_seq();
        self.db.txns.get_mut(t).seq = seq;
        ctx.schedule_in(d, Event::RaftDone { txn: t, seq });
    }

    /// D8: the Raft round trip is over: the commit (or a group-commit batch) becomes visible.
    pub(crate) fn raft_done(&mut self, ctx: &mut Ctx<Event>, t: u32, seq: u32) {
        if let Some(sku) = self.writer_sku(t) {
            self.batch_commit(ctx, self.writer_store(), sku);
        } else if self.db.txns.get(t).seq == seq {
            self.commit(ctx, t);
        }
    }

    /// D8: the node of row or order `row_or_order` on store `s` (`id % nodes`).
    pub(crate) fn node_of(&self, s: usize, row_or_order: u32) -> usize {
        row_or_order as usize % self.db.stores[s].nodes.len()
    }

    /// D8: the node `t`'s current step runs on: order statements on the order's node (one not
    /// inserted yet takes the next order id), every other statement on its stock row's.
    fn step_node(&self, t: u32) -> usize {
        let txn = self.db.txns.get(t);
        let key = match self.step_of(t) {
            Step::CountUserOrders | Step::InsertOrder | Step::SetOrder if txn.order != NONE => {
                txn.order
            }
            Step::CountUserOrders | Step::InsertOrder | Step::SetOrder => self.orders.len() as u32,
            _ => txn.row,
        };
        self.node_of(usize::from(txn.store), key)
    }

    /// The attempt's `App` step is over: run the next step.
    pub(crate) fn resume(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let t = self.attempts[a as usize].txn;
        self.advance(ctx, t);
    }

    pub(crate) fn stmt_done(&mut self, ctx: &mut Ctx<Event>, t: u32, seq: u32) {
        if let Some(sku) = self.writer_sku(t) {
            self.writer_done(ctx, sku);
            return;
        }
        if self.db.txns.get(t).seq != seq {
            return; // stale: the txn moved on or ended
        }
        let retired = self.next_seq();
        let txn = self.db.txns.get_mut(t);
        txn.seq = retired; // the statement is over: a WaitTimeout armed for it goes stale
        txn.in_service = false;
        let checked = matches!(txn.wait, Wait::Check(_));
        txn.wait = Wait::None;
        let node = usize::from(txn.node);
        let s = self.store_of(t);
        let next = match self.item_row(t) {
            Some(row) => self.items_mut(s).pop(row), // D9: the item's next write starts
            None => self.db.stores[s].nodes[node].release(),
        };
        if let Some(next) = next {
            self.start_service(ctx, next);
        }
        self.store_gauges(ctx, s);
        if self.db.txns.get(t).orphan {
            self.orphan_apply(ctx, t);
        } else if checked {
            self.acquire(ctx, t, true); // D4: the deadlock check is over; request again
        } else {
            self.apply(ctx, t);
        }
    }

    /// A statement still waiting for a lock or a core at its deadline aborts with `Timeout`.
    /// Stale (the statement completed or the txn ended) or in service: nothing.
    pub(crate) fn wait_timeout(&mut self, ctx: &mut Ctx<Event>, t: u32, seq: u32) {
        let txn = self.db.txns.get(t);
        if txn.seq != seq || txn.in_service {
            return;
        }
        let (wait, row, node) = (txn.wait, txn.row as usize, usize::from(txn.node));
        match wait {
            Wait::Row => {
                self.db.stock.locks[row].cancel(t);
            }
            Wait::Gap => self.db.gap_waits.retain(|&w| w != t),
            Wait::Batch => self.batch_leave(t),
            Wait::Advisory => {
                let sku = self.row_of(t).1;
                self.db.advisory[sku].waiters.retain(|&w| w != t);
            }
            Wait::Item => {
                let s = self.store_of(t);
                if lwt(&self.topo.stores[s].cfg).is_some() {
                    self.orphan(ctx, t); // D9: the proposal stays queued
                    return;
                }
                self.items_mut(s).remove(row as u32, t);
                self.store_gauges(ctx, s);
            }
            Wait::None | Wait::Check(_) => {
                let s = self.store_of(t);
                self.db.stores[s].nodes[node].remove(t);
                self.store_gauges(ctx, s);
            }
        }
        self.abort(ctx, t, AbortReason::Timeout);
        if wait == Wait::Row {
            // shared waiters queued behind a cancelled request may fit now
            let next = self.db.stock.locks[row].grant();
            self.hand_over(ctx, row, next);
        }
    }

    /// `queue_depth` (CPU run queues), `db_connections` (open) and `cpu_busy` of store `s`, over
    /// its nodes.
    pub(crate) fn store_gauges(&self, ctx: &mut Ctx<Event>, s: usize) {
        let (nodes, h) = (&self.db.stores[s].nodes, &self.hd().stores[s]);
        let items = self.db.stores[s].items.as_ref().map_or(0, LwtQueue::queued);
        let queued: usize = nodes.iter().map(Servers::queued).sum::<usize>() + items;
        let busy: u32 = nodes.iter().map(Servers::busy).sum();
        ctx.metrics.set_gauge(h.queue_depth, queued as f64);
        ctx.metrics
            .set_gauge(h.db_connections, f64::from(self.gates[s].open()));
        ctx.metrics.set_gauge(h.cpu_busy, f64::from(busy));
    }

    /// The SKU's row value, truth and oversold units.
    pub(crate) fn sku_gauges(&self, ctx: &mut Ctx<Event>, sku: usize) {
        let (truth, h) = (&self.db.stock.truth[sku], &self.hd().skus[sku]);
        let oversold = truth
            .confirmed
            .saturating_sub(self.scenario.skus[sku].stock);
        ctx.metrics
            .set_gauge(h.stock_remaining, self.db.stock.row_sum(sku) as f64);
        ctx.metrics
            .set_gauge(h.stock_true, truth.true_remaining as f64);
        ctx.metrics.set_gauge(h.oversold, oversold as f64);
    }

    fn store_of(&self, t: u32) -> usize {
        usize::from(self.db.txns.get(t).store)
    }

    /// `(row, sku)` the txn works on.
    fn row_of(&self, t: u32) -> (usize, usize) {
        let row = self.db.txns.get(t).row;
        (row as usize, self.db.stock.sku_of(row))
    }

    fn step_of(&self, t: u32) -> Step {
        self.program(t)[usize::from(self.db.txns.get(t).step)]
    }

    fn program(&self, t: u32) -> &'static [Step] {
        let txn = self.db.txns.get(t);
        program_of(&self.topo.stores[usize::from(txn.store)].cfg, txn.kind)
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

    fn buyer_of(&self, t: u32) -> u32 {
        self.attempts[self.db.txns.get(t).attempt as usize].buyer
    }

    fn next_seq(&mut self) -> u32 {
        self.db.stmt_seq = self.db.stmt_seq.wrapping_add(1);
        self.db.stmt_seq
    }

    /// A store-side domain event: box = the txn's postgres box.
    fn emit_db(&mut self, now: u64, t: u32, kind: EvKind) -> Ev {
        let (a, s) = (self.db.txns.get(t).attempt, self.store_of(t));
        let pg = self.topo.stores[s].box_ix as u16;
        let buyer = self.attempts[a as usize].buyer;
        self.truth.emit(now, pg, buyer, a, kind)
    }

    /// Runs the next step; a program without a `Commit` step (D9) commits after its last.
    fn advance(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        self.db.txns.get_mut(t).step += 1;
        if usize::from(self.db.txns.get(t).step) == self.program(t).len() {
            self.commit(ctx, t);
            return;
        }
        self.issue(ctx, t);
    }

    /// Runs the step at `txn.step`.
    fn issue(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        match self.step_of(t) {
            Step::App => {
                let attempt = self.db.txns.get(t).attempt;
                self.effects.push_back(Effect::App { attempt });
            }
            Step::UpdateLiteral(d)
            | Step::UpdateIfVersion(d)
            | Step::PutLiteral(d)
            | Step::PutIfVersion(d)
                if d < 0 && self.read_of(t).0 <= 0 =>
            {
                self.skip_to_commit(ctx, t)
            }
            Step::GroupDecrement => self.group_enqueue(ctx, t),
            Step::AcquireKvLock | Step::ReleaseKvLock => self.kv_lock_send(ctx, t),
            _ => self.submit(ctx, t),
        }
    }

    /// "→ SoldOut" / "→ LimitExceeded": issue the `Commit` with no order.
    fn skip_to_commit(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let Some(at) = self.program(t).iter().position(|&s| s == Step::Commit) else {
            // D7, D9: no commit step of its own; the read-only txn commits at once (outside a
            // batch for group commit)
            self.commit(ctx, t);
            return;
        };
        self.db.txns.get_mut(t).step = at as u8;
        self.submit(ctx, t);
    }

    fn submit(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let now = ctx.now().as_ns();
        let snapshot_reads = rules(&self.topo.stores[self.store_of(t)].cfg).snapshot_reads;
        let (r, sku) = self.row_of(t);
        let row = &self.db.stock.rows[r];
        let view = Snapshot {
            seq: self.db.commit_seq,
            value: row.value,
            version: row.version,
            truth: self.db.stock.truth[sku].true_remaining,
        };
        let seq = self.next_seq();
        let txn = self.db.txns.get_mut(t);
        txn.seq = seq;
        txn.submitted_ns = now;
        txn.view = view; // READ COMMITTED: each statement sees what was committed before it
        if snapshot_reads {
            // [RR] the txn keeps the snapshot of its first statement
            txn.view = *txn.snapshot.get_or_insert(view);
        }
        self.acquire(ctx, t, false);
    }

    /// Takes the lock the step needs, then a core: the row lock (exclusive for locking steps,
    /// shared for SERIALIZABLE plain reads), or for a MySQL `InsertOrder` no other txn's gap
    /// lock on the buyer. `checked`: the D4 deadlock check already ran for this request.
    fn acquire(&mut self, ctx: &mut Ctx<Event>, t: u32, checked: bool) {
        let step = self.step_of(t);
        if rules(&self.topo.stores[self.store_of(t)].cfg).autocommit {
            self.item_submit(ctx, t);
            return;
        }
        if step == Step::ClaimSkipLocked {
            self.claim_unit(ctx, t, checked, false);
            return;
        }
        if step == Step::AdvisoryLock {
            self.advisory_lock(ctx, t);
            return;
        }
        let txn = self.db.txns.get(t);
        let rules = rules(&self.topo.stores[usize::from(txn.store)].cfg);
        let mode = if step.locks_row() {
            Some(LockMode::Exclusive)
        } else if step == Step::Read && rules.shared_plain_reads {
            Some(LockMode::Shared)
        } else {
            None
        };
        match mode {
            Some(m) if !(txn.holds_lock && (m == LockMode::Shared || !txn.shared)) => {
                self.lock_row(ctx, t, m, checked)
            }
            None if step == Step::InsertOrder && rules.gap_locks => {
                self.gap_insert(ctx, t, checked)
            }
            _ => self.request_cpu(ctx, t, false),
        }
    }

    fn lock_row(&mut self, ctx: &mut Ctx<Event>, t: u32, mode: LockMode, checked: bool) {
        let (r, sku) = self.row_of(t);
        if self.db.stock.locks[r].try_grant(t, mode) {
            if !self.on_lock(ctx, t, false) {
                self.pass_lock(ctx, r, t);
            }
            return;
        }
        let waiters = self.db.stock.locks[r].waiters();
        if self.start_check(ctx, t, waiters, checked) {
            return;
        }
        let lock = &self.db.stock.locks[r];
        if deadlock_check_ns(&self.topo.stores[self.store_of(t)].cfg).is_some()
            && (lock.waiters() >= LOCK_MAX_DEPTH
                || lock
                    .holders()
                    .iter()
                    .any(|&h| h != t && self.waits_on(h, t)))
        {
            self.abort(ctx, t, AbortReason::Deadlock);
            return;
        }
        self.db.stock.locks[r].enqueue(t, mode);
        self.db.txns.get_mut(t).wait = Wait::Row;
        self.emit_db(ctx.now().as_ns(), t, EvKind::LockWait { sku: sku as u16 });
        self.arm_wait_timeout(ctx, t, true);
    }

    /// D5: claims the lowest free unit no txn holds locked, with no wait. With none,
    /// `wait_locked` waits on the lowest free unit another txn holds (`on_lock` scans again
    /// once granted); otherwise the statement runs, finds nothing and the txn is sold out. The
    /// statement's view records what the scan saw: the free units it found unlocked and truth.
    fn claim_unit(&mut self, ctx: &mut Ctx<Event>, t: u32, checked: bool, armed: bool) {
        let sku = self.row_of(t).1;
        let (seen, truth) = (
            self.db.free_unlocked(sku),
            self.db.stock.truth[sku].true_remaining,
        );
        let view = &mut self.db.txns.get_mut(t).view;
        (view.value, view.truth) = (seen, truth);
        if let Some(u) = self.db.first_free_unlocked(sku) {
            self.db.txns.get_mut(t).row = u;
            let granted = self.db.stock.locks[u as usize].try_grant(t, LockMode::Exclusive);
            debug_assert!(granted, "an unlocked unit has no queue");
            if !self.on_lock(ctx, t, armed) {
                self.pass_lock(ctx, u as usize, t);
            }
            return;
        }
        let wait = matches!(
            self.topo.stores[self.store_of(t)].cfg.strategy(),
            StockStrategy::RowPerUnit {
                on_empty: OnEmpty::WaitLocked
            }
        );
        match self.db.first_free_locked(sku) {
            Some(u) if wait => {
                self.db.txns.get_mut(t).row = u;
                self.lock_row(ctx, t, LockMode::Exclusive, checked);
            }
            _ => self.request_cpu(ctx, t, armed),
        }
    }

    /// D4: an insert-intention lock waits while another txn holds a gap lock on the buyer.
    fn gap_insert(&mut self, ctx: &mut Ctx<Event>, t: u32, checked: bool) {
        let buyer = self.buyer_of(t);
        if self.db.gaps.others(buyer, t).next().is_none() {
            self.request_cpu(ctx, t, false);
            return;
        }
        let waiters = self
            .db
            .gap_waits
            .iter()
            .filter(|&&w| self.buyer_of(w) == buyer)
            .count();
        if self.start_check(ctx, t, waiters, checked) {
            return;
        }
        if deadlock_check_ns(&self.topo.stores[self.store_of(t)].cfg).is_some()
            && self.db.gaps.others(buyer, t).any(|h| self.waits_on(h, t))
        {
            self.abort(ctx, t, AbortReason::Deadlock);
            return;
        }
        self.db.gap_waits.push(t);
        self.db.txns.get_mut(t).wait = Wait::Gap;
        let sku = self.row_of(t).1 as u16;
        self.emit_db(ctx.now().as_ns(), t, EvKind::LockWait { sku });
        self.arm_wait_timeout(ctx, t, true);
    }

    /// D4: a lock request that must wait first holds a store core for `deadlock_check_ns ×
    /// waiters` ns, then requests again (`checked`). True when that check now runs.
    fn start_check(&mut self, ctx: &mut Ctx<Event>, t: u32, waiters: usize, checked: bool) -> bool {
        let cost = match deadlock_check_ns(&self.topo.stores[self.store_of(t)].cfg) {
            Some(ns) if !checked => u64::from(ns) * waiters as u64,
            _ => 0,
        };
        if cost == 0 {
            return false;
        }
        self.db.txns.get_mut(t).wait = Wait::Check(cost);
        self.request_cpu(ctx, t, false);
        true
    }

    /// D4: whether `h` waits for a lock `t` holds. Asked when `t` must wait for `h`: then the
    /// two wait for each other and `t`, the requester, is the deadlock victim.
    // ponytail: two-txn cycles only (D4's upgrade and gap cases); a longer cycle ends at the
    // wait timeout. Walk the wait-for graph if a model ever builds one.
    fn waits_on(&self, h: u32, t: u32) -> bool {
        if self.writer_sku(h).is_some() {
            return false; // D7: the writer holds the row only to run its batch
        }
        let txn = self.db.txns.get(h);
        match txn.wait {
            Wait::Row => self.db.stock.locks[txn.row as usize].holders().contains(&t),
            Wait::Gap => self.db.gaps.others(self.buyer_of(h), h).any(|x| x == t),
            Wait::None | Wait::Check(_) | Wait::Batch | Wait::Item | Wait::Advisory => false,
        }
    }

    /// `t`'s gap locks go; every waiting insert no longer blocked takes its core.
    fn release_gaps(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        if !self.db.gaps.release_txn(t) {
            return;
        }
        let mut i = 0;
        while i < self.db.gap_waits.len() {
            let w = self.db.gap_waits[i];
            if self.db.gaps.others(self.buyer_of(w), w).next().is_some() {
                i += 1;
                continue;
            }
            self.db.gap_waits.remove(i);
            self.db.txns.get_mut(w).wait = Wait::None;
            self.lock_acquired(ctx, w);
            self.request_cpu(ctx, w, true);
        }
    }

    /// The wait metrics and `LockAcquire` of a granted lock.
    fn lock_acquired(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let now = ctx.now().as_ns();
        let waited = now - self.db.txns.get(t).submitted_ns;
        self.counts.lock_waits += u64::from(waited > 0);
        let ((_, sku), s) = (self.row_of(t), self.store_of(t));
        let h = &self.hd().stores[s];
        let (lock_waits, lock_wait) = (h.lock_waits, h.lock_wait[sku]);
        ctx.metrics.inc(lock_waits, u64::from(waited > 0));
        ctx.metrics.observe_ns(lock_wait, waited);
        self.emit_db(now, t, EvKind::LockAcquire { sku: sku as u16 });
    }

    /// The row lock is granted at submit, or handed to a waiter (`armed`: its wait timeout
    /// already runs). Returns false when 40001 aborts `t` instead, or when a D5 claim finds its
    /// unit taken and scans again; the caller then passes the lock on.
    fn on_lock(&mut self, ctx: &mut Ctx<Event>, t: u32, armed: bool) -> bool {
        let shared = !self.step_of(t).locks_row(); // a SERIALIZABLE plain read
        let txn = self.db.txns.get_mut(t);
        txn.holds_lock = true;
        txn.shared = shared;
        txn.wait = Wait::None;
        let snapshot = txn.snapshot; // only snapshot-read (REPEATABLE READ) txns keep one
        self.lock_acquired(ctx, t);
        let (r, s) = (self.row_of(t).0, self.store_of(t));
        // [RR] the row changed since the txn snapshot: 40001 (first updater wins)
        if let Some(snap) = snapshot
            && rules(&self.topo.stores[s].cfg).rr_conflict_aborts
            && rr_conflict(&snap, &self.db.stock.rows[r])
        {
            self.db.txns.get_mut(t).holds_lock = false; // the caller passes it on
            self.abort(ctx, t, AbortReason::SerializationFailure);
            return false;
        }
        if self.step_of(t) == Step::ClaimSkipLocked && self.db.stock.rows[r].value != 1 {
            // D5 wait_locked: the holder took the unit. Scan again; it no longer sees this row.
            self.db.txns.get_mut(t).holds_lock = false;
            self.claim_unit(ctx, t, false, armed);
            return false;
        }
        self.request_cpu(ctx, t, armed);
        true
    }

    /// The pipeline's `to_cpu`: a core now, or the FIFO run queue under the wait timeout,
    /// unless it is already `armed` or the step is `Commit` or the post-commit `AdvisoryUnlock`
    /// (they always complete).
    fn request_cpu(&mut self, ctx: &mut Ctx<Event>, t: u32, armed: bool) {
        let (s, node) = (self.store_of(t), self.step_node(t));
        self.db.txns.get_mut(t).node = node as u16;
        if self.db.stores[s].nodes[node].acquire(t) {
            self.start_service(ctx, t);
        } else if !armed && !matches!(self.step_of(t), Step::Commit | Step::AdvisoryUnlock) {
            self.arm_wait_timeout(ctx, t, false);
        }
        self.store_gauges(ctx, s); // a grant raises cpu_busy, a queued statement queue_depth
    }

    /// `WaitTimeout` at `submitted_ns + db_timeout_ms`, or for a `lock` wait on MySQL at
    /// `submitted_ns + min(db_timeout_ms, lock_wait_timeout_ms)`, or for a Cassandra CAS
    /// queued on its row (also a `lock` wait) at `submitted_ns + cas_timeout_ms`; armed at most
    /// once per statement.
    fn arm_wait_timeout(&mut self, ctx: &mut Ctx<Event>, t: u32, lock: bool) {
        let txn = self.db.txns.get(t);
        let mut ms = self.topo.checkouts[self.locate(txn.attempt).0]
            .cfg
            .db_timeout_ms;
        let cfg = &self.topo.stores[self.store_of(t)].cfg;
        if lock && let Some((_, _, cas_timeout_ms)) = lwt(cfg) {
            ms = cas_timeout_ms;
        } else if lock && let Some(l) = lock_wait_timeout_ms(cfg) {
            ms = ms.min(l);
        }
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
        if let Some(sku) = self.writer_sku(t) {
            self.writer_service(ctx, sku);
            return;
        }
        let (s, commit) = (self.store_of(t), self.step_of(t) == Step::Commit);
        let (wait, item) = (self.db.txns.get(t).wait, self.item_row(t));
        let st = &mut self.db.stores[s];
        let contenders = match (&st.items, item) {
            (Some(q), Some(row)) => q.contenders(row),
            _ => 0,
        };
        let (cfg, stream) = (&self.topo.stores[s].cfg, &mut st.stream);
        let (stmt_time, commit_time) = times(cfg);
        let d = match (wait, lwt(cfg), item) {
            (Wait::Check(ns), ..) => ns, // D4: the deadlock check draws nothing
            // D9: a CAS takes `rounds` round trips plus one per other queued proposal
            (_, Some((rounds, rtt, _)), Some(_)) => rtt
                .sample_ns(stream)
                .saturating_mul(u64::from(rounds) + u64::from(contenders)),
            _ if commit => commit_time.sample_ns(stream),
            _ => stmt_time.sample_ns(stream),
        };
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
        let (r, k) = self.row_of(t);
        let sku = k as u16;
        let step = self.step_of(t);
        if matches!(step, Step::Read | Step::UpdateLiteral(_)) && !self.fenced(ctx, t) {
            return;
        }
        match step {
            Step::App => unreachable!("App is not a statement"),
            Step::AcquireKvLock | Step::ReleaseKvLock => unreachable!("kv commands"),
            Step::AdvisoryLock => {} // granted at submit
            Step::AdvisoryUnlock => {
                // D12: frees the lock only on the session holding it; on any other it returns
                // false and the lock stays held
                let session = self.session_of(t);
                self.advisory_release(ctx, k, session);
                let txn = self.db.txns.get(t);
                let (a, o) = (txn.attempt, txn.committed.expect("the unlock follows the commit"));
                self.free(ctx, t, a, End::Committed(o));
                return;
            }
            Step::CountUserOrders => {
                // D9: committed live orders visible to this statement; racy by design
                let txn = self.db.txns.get(t);
                let (buyer, mut seen) = (self.attempts[txn.attempt as usize].buyer, txn.view.seq);
                // D4: MySQL RR/SERIALIZABLE run `locking_read` as SELECT … FOR UPDATE: a
                // current read that takes a gap lock when the buyer has no live order
                let gap = self.topo.checkouts[self.locate(txn.attempt).0]
                    .cfg
                    .per_user_limit_check
                    == PerUserLimitCheck::LockingRead
                    && rules(&self.topo.stores[self.store_of(t)].cfg).gap_locks;
                if gap {
                    seen = self.db.commit_seq;
                }
                if let Some(limit) = self.scenario.skus[k].per_user_limit {
                    // ponytail: a locking read counts an in-flight insert instead of waiting
                    // on its record lock; wait for the inserter's end if that ever matters.
                    let n = self
                        .orders_of(buyer)
                        .filter(|o| {
                            o.sku == sku
                                && (matches!(
                                    o.status,
                                    OrderStatus::Pending | OrderStatus::Confirmed
                                ) && o.commit_seq <= seen
                                    || gap && o.status == OrderStatus::Uncommitted)
                        })
                        .count();
                    if n >= limit as usize {
                        self.db.txns.get_mut(t).limit_exceeded = true;
                        self.skip_to_commit(ctx, t);
                        return;
                    }
                    if gap && n == 0 {
                        self.db.gaps.take(buyer, t);
                    }
                }
            }
            Step::Read if !self.db.txns.get(t).holds_lock => {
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
            // a SERIALIZABLE plain read holds its shared lock: a current read, as FOR SHARE
            Step::Read | Step::ReadForUpdate => {
                let (value, version) = (self.db.stock.rows[r].value, self.db.stock.rows[r].version);
                let ev = self.emit_db(now, t, EvKind::Read { sku, value });
                let truth = self.db.stock.truth[k].true_remaining;
                let txn = self.db.txns.get_mut(t);
                txn.read = Some((value, version, ev));
                txn.observed_truth = truth;
            }
            Step::UpdateLiteral(d) | Step::PutLiteral(d) => {
                let (v, ver) = self.read_of(t);
                let ev = self.emit_db(now, t, EvKind::Write { sku, value: v + d });
                self.db.txns.get_mut(t).write = Some((v + d, ver, ev));
            }
            Step::UpdateIfVersion(d) | Step::PutIfVersion(d) => {
                let (v, ver) = self.read_of(t);
                if self.db.stock.rows[r].version != ver {
                    // 0 rows: the checkout re-runs the transaction
                    self.abort(ctx, t, AbortReason::OptimisticConflict);
                    return;
                }
                let ev = self.emit_db(now, t, EvKind::Write { sku, value: v + d });
                self.db.txns.get_mut(t).write = Some((v + d, ver, ev));
            }
            Step::UpdateDecrementIf
            | Step::ProbeDecrement
            | Step::PutDecrementIf
            | Step::PutProbe => {
                // READ COMMITTED re-evaluates the WHERE on the latest committed row
                let (v, ver) = (self.db.stock.rows[r].value, self.db.stock.rows[r].version);
                let ev = self.emit_db(now, t, EvKind::Read { sku, value: v });
                let truth = self.db.stock.truth[k].true_remaining;
                let txn = self.db.txns.get_mut(t);
                txn.read = Some((v, ver, ev));
                txn.observed_truth = truth;
                if v < 1 {
                    // 0 rows: the lock goes at once (D9 holds none)
                    if self.db.txns.get(t).holds_lock {
                        self.release_lock(ctx, t);
                    }
                    if matches!(step, Step::ProbeDecrement | Step::PutProbe) && self.next_probe(t) {
                        self.submit(ctx, t); // D6: the same step on the next bucket
                    } else {
                        // sold out; observed_truth is the SKU truth at the last probe
                        self.skip_to_commit(ctx, t);
                    }
                    return;
                }
                let ev = self.emit_db(now, t, EvKind::Write { sku, value: v - 1 });
                self.db.txns.get_mut(t).write = Some((v - 1, ver, ev));
            }
            Step::UpdateIncrement | Step::PutIncrement => {
                let (v, ver) = (self.db.stock.rows[r].value, self.db.stock.rows[r].version);
                let ev = self.emit_db(now, t, EvKind::Write { sku, value: v + 1 });
                self.db.txns.get_mut(t).write = Some((v + 1, ver, ev));
            }
            Step::ClaimSkipLocked => {
                let txn = self.db.txns.get(t);
                let (view, claimed) = (txn.view, txn.holds_lock);
                let ev = self.emit_db(
                    now,
                    t,
                    EvKind::Read {
                        sku,
                        value: view.value,
                    },
                );
                let version = self.db.stock.rows[r].version;
                let txn = self.db.txns.get_mut(t);
                txn.read = Some((view.value, version, ev));
                txn.observed_truth = view.truth;
                if !claimed {
                    self.skip_to_commit(ctx, t); // no free unit: sold out
                    return;
                }
            }
            Step::MarkReserved | Step::MarkFree => {
                let value = i64::from(self.step_of(t) == Step::MarkFree);
                let version = self.db.stock.rows[r].version; // the txn holds the unit's lock
                let ev = self.emit_db(now, t, EvKind::Write { sku, value });
                self.db.txns.get_mut(t).write = Some((value, version, ev));
            }
            Step::SetOrder => {} // applied at commit
            Step::InsertOrder | Step::PutOrder => {
                let a = self.db.txns.get(t).attempt;
                if self.unique_blocks(a, sku) && step == Step::PutOrder {
                    self.compensate_put(ctx, t);
                    return;
                }
                if self.unique_blocks(a, sku) {
                    self.unique_violation(ctx, t);
                    return;
                }
                let id = self.insert_order(now, a, r as u32);
                self.db.txns.get_mut(t).order = id;
            }
            Step::GroupDecrement => unreachable!("the coalescing writer runs the batch"),
            Step::Commit => {
                self.replicate_commit(ctx, t);
                return;
            }
        }
        if step.puts_stock() && !self.put_applied(ctx, t) {
            return;
        }
        self.advance(ctx, t);
    }

    /// D9: the row a NoSQL stock write of `t`'s current step queues on.
    fn item_row(&self, t: u32) -> Option<u32> {
        let txn = self.db.txns.get(t);
        (self.db.stores[usize::from(txn.store)].items.is_some() && self.step_of(t).puts_stock())
            .then_some(txn.row)
    }

    fn items_mut(&mut self, s: usize) -> &mut LwtQueue {
        self.db.stores[s]
            .items
            .as_mut()
            .expect("NoSQL stores queue their stock writes")
    }

    /// D9: the compensating increment after a failed order put: a restore with no order.
    fn compensating(&self, t: u32) -> bool {
        let txn = self.db.txns.get(t);
        txn.kind == TxnKind::Restore && txn.order == NONE
    }

    /// D9: a NoSQL statement takes no lock. Off the stock rows it runs at once; a stock write
    /// first takes a DynamoDB token (none: `throttled` at once), then queues FIFO on its item
    /// under the wait timeout (`cas_timeout_ms` for Cassandra). The compensating increment is
    /// never throttled or timed out.
    // ponytail: a compensation retries without cap, so it is modelled as always admitted;
    // model the SDK's throttle backoff if compensation latency matters.
    fn item_submit(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let Some(row) = self.item_row(t) else {
            self.request_cpu(ctx, t, false);
            return;
        };
        let (s, now, compensating) = (self.store_of(t), ctx.now().as_ns(), self.compensating(t));
        if !compensating
            && let Some(b) = &mut self.db.stores[s].buckets
            && !b.take(row, now)
        {
            self.abort(ctx, t, AbortReason::Throttled);
            return;
        }
        if self.items_mut(s).push(row, t) {
            self.start_service(ctx, t);
        } else {
            self.db.txns.get_mut(t).wait = Wait::Item;
            if !compensating {
                self.arm_wait_timeout(ctx, t, true);
            }
        }
        self.store_gauges(ctx, s);
    }

    /// D9: a NoSQL stock write applies when its statement completes, with its claim: a
    /// purchase's decrement claims a unit, a restore's increment releases one. A compensating
    /// increment then ends the txn with `unique_violation` (false: do not advance).
    fn put_applied(&mut self, ctx: &mut Ctx<Event>, t: u32) -> bool {
        self.db.commit_seq += 1;
        let seq = self.db.commit_seq;
        self.write_through(t, seq);
        let k = self.row_of(t).1;
        match self.db.txns.get(t).kind {
            TxnKind::Purchase => self.db.stock.truth[k].true_remaining -= 1,
            TxnKind::Restore => self.db.stock.release(k),
            TxnKind::Confirm => unreachable!("a confirm writes no stock"),
        }
        self.sku_gauges(ctx, k);
        if self.compensating(t) {
            self.unique_violation(ctx, t);
            return false;
        }
        true
    }

    /// D9: the order put failed its unique condition after the decrement applied: the txn
    /// gives the unit back with a compensating increment (`NOSQL_RESTORE` with no order).
    fn compensate_put(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let txn = self.db.txns.get_mut(t);
        txn.kind = TxnKind::Restore;
        txn.step = 0;
        self.issue(ctx, t);
    }

    /// D9: a CAS still queued at `cas_timeout_ms`: its client gets `cas_timeout` (unknown
    /// outcome) and the attempt goes on, but the proposal stays queued as an orphan.
    fn orphan(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let (now, seq) = (ctx.now().as_ns(), self.next_seq());
        let txn = self.db.txns.get_mut(t);
        txn.seq = seq;
        txn.orphan = true;
        let a = txn.attempt;
        self.emit_db(now, t, EvKind::Abort(AbortReason::CasTimeout));
        let abort = self.hd().stores[self.store_of(t)].abort;
        ctx.metrics.inc(abort, 1);
        self.attempts[a as usize].txn = NONE;
        let end = End::Aborted(AbortReason::CasTimeout);
        self.effects.push_back(Effect::Done { attempt: a, end });
    }

    /// D9: an orphan reached its row's head and its CAS ran: the write applies if its
    /// condition holds, with no claim (D3), so a decrement leaks its unit. Then it is freed.
    fn orphan_apply(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let (r, k) = self.row_of(t);
        let (value, version) = (self.db.stock.rows[r].value, self.db.stock.rows[r].version);
        let txn = self.db.txns.get(t);
        let read = txn.read.map(|(v, ver, _)| (v, ver));
        let write = match (self.step_of(t), read) {
            (Step::PutDecrementIf | Step::PutProbe, _) if value >= 1 => Some(value - 1),
            (Step::PutIncrement, _) => Some(value + 1),
            (Step::PutLiteral(d), Some((v, _))) => Some(v + d),
            (Step::PutIfVersion(d), Some((v, ver))) if ver == version => Some(v + d),
            _ => None,
        };
        if let Some(w) = write {
            let ev = self.emit_db(
                ctx.now().as_ns(),
                t,
                EvKind::Write {
                    sku: k as u16,
                    value: w,
                },
            );
            let read_version = read.map_or(version, |(_, ver)| ver);
            self.db.txns.get_mut(t).write = Some((w, read_version, ev));
            self.db.commit_seq += 1;
            self.write_through(t, self.db.commit_seq);
            self.sku_gauges(ctx, k);
        }
        self.db.txns.remove(t);
    }

    /// D6: moves `t` to the next bucket (mod `buckets`) unless it has done `probes` probes.
    fn next_probe(&mut self, t: u32) -> bool {
        let StockStrategy::Bucketed { probes, .. } =
            *self.topo.stores[self.store_of(t)].cfg.strategy()
        else {
            unreachable!("only bucketed programs probe")
        };
        let rows = self.db.stock.rows_of(0);
        let txn = self.db.txns.get_mut(t);
        txn.probe += 1;
        if u32::from(txn.probe) >= probes {
            return false;
        }
        txn.row = rows.start + (txn.row - rows.start + 1) % rows.len() as u32;
        true
    }

    /// D9: with `unique_constraint`, any live order of the attempt's buyer for `sku`, committed
    /// or in flight, violates the index.
    fn unique_blocks(&self, a: u32, sku: u16) -> bool {
        let co = &self.topo.checkouts[self.locate(a).0];
        co.cfg.per_user_limit_check == PerUserLimitCheck::UniqueConstraint
            && self.orders_of(self.attempts[a as usize].buyer).any(|o| {
                o.sku == sku
                    && matches!(
                        o.status,
                        OrderStatus::Uncommitted | OrderStatus::Pending | OrderStatus::Confirmed
                    )
            })
    }

    /// `t` aborts with `unique_violation` (never retried).
    fn unique_violation(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        self.counts.unique_violations += 1;
        let c = self.locate(self.db.txns.get(t).attempt).0;
        let unique = self.hd().checkouts[c].errors[metrics::UNIQUE_VIOLATION];
        ctx.metrics.inc(unique, 1);
        self.abort(ctx, t, AbortReason::UniqueViolation);
    }

    /// A new uncommitted order of attempt `a` on stock row `row` (`OrderCreated`); its id.
    fn insert_order(&mut self, now: u64, a: u32, row: u32) -> u32 {
        let co = &self.topo.checkouts[self.locate(a).0];
        let (checkout_box, needs_payment) = (co.box_ix as u16, co.payment.is_some());
        let buyer = self.attempts[a as usize].buyer;
        let sku = self.db.stock.sku_of(row) as u16;
        let id = self.orders.len() as u32;
        let created_ev = self
            .truth
            .emit(now, checkout_box, buyer, a, EvKind::OrderCreated(id));
        let b = &mut self.buyers[buyer as usize];
        self.orders.push(Order {
            buyer,
            key: buyer, // idempotency key (buyer, intent 0)
            sku,
            row,
            status: OrderStatus::Uncommitted,
            needs_payment,
            commit_seq: 0,
            created_ev,
            capture_ev: None,
            captures: 0,
            refunds: 0,
            next_for_buyer: b.first_order,
        });
        b.first_order = id;
        id
    }

    /// Releases `t`'s row lock; the next waiter (FIFO) gets it.
    fn release_lock(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let txn = self.db.txns.get_mut(t);
        txn.holds_lock = false;
        let row = txn.row as usize;
        self.pass_lock(ctx, row, t);
    }

    /// Hands the lock `t` held down the FIFO queue.
    fn pass_lock(&mut self, ctx: &mut Ctx<Event>, row: usize, t: u32) {
        let next = self.db.stock.locks[row].release(t);
        self.hand_over(ctx, row, next);
    }

    /// Runs `on_lock` for `next` and every further waiter that fits (shared waiters share). A
    /// grantee that 40001 aborts passes it straight on: a loop, not recursion, because a hot
    /// row can queue thousands of them.
    fn hand_over(&mut self, ctx: &mut Ctx<Event>, row: usize, mut next: Option<u32>) {
        while let Some(n) = next {
            next = if self.writer_sku(n).is_some() {
                self.writer_cpu(ctx, n); // D7: the writer runs its batch
                self.db.stock.locks[row].grant()
            } else if self.on_lock(ctx, n, true) {
                self.db.stock.locks[row].grant()
            } else {
                self.db.stock.locks[row].release(n)
            };
        }
    }

    fn commit(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let now = ctx.now().as_ns();
        self.db.commit_seq += 1;
        let seq = self.db.commit_seq;
        let ((r, k), s) = (self.row_of(t), self.store_of(t));
        let wrote = self.db.txns.get(t).write.is_some();
        self.write_through(t, seq);
        if wrote {
            self.replicate_row(ctx, s, r as u32); // D11
        }
        let txn = self.db.txns.get(t);
        let (a, kind, read_ev, observed_truth, order, holds, limited) = (
            txn.attempt,
            txn.kind,
            txn.read.map(|r| r.2),
            txn.observed_truth,
            txn.order,
            txn.holds_lock,
            txn.limit_exceeded,
        );
        // D9: a NoSQL write claimed or released its unit when it applied
        let autocommit = rules(&self.topo.stores[self.store_of(t)].cfg).autocommit;
        let mut confirmed = false;
        if order != NONE {
            let o = &mut self.orders[order as usize];
            let sku = o.sku;
            let stock = &mut self.db.stock;
            let ix = usize::from(sku);
            if stock.layout == Layout::Units {
                // D5: the unit row follows its order (written above for reserve and free)
                let status = match kind {
                    TxnKind::Purchase => UnitStatus::Reserved,
                    TxnKind::Confirm => UnitStatus::Sold,
                    TxnKind::Restore => UnitStatus::Free,
                };
                stock.set_unit(o.row, status);
            }
            match kind {
                TxnKind::Purchase => {
                    self.attempts[a as usize].order = order;
                    confirmed = settle_purchase(o, stock, seq, autocommit);
                }
                TxnKind::Confirm => {
                    o.status = OrderStatus::Confirmed;
                    stock.truth[ix].confirmed += 1;
                    confirmed = true;
                }
                TxnKind::Restore => {
                    o.status = OrderStatus::Cancelled;
                    if !autocommit {
                        stock.release(ix);
                    }
                    let value = stock.row_sum(ix);
                    self.emit_db(now, t, EvKind::Restored { sku, value });
                }
            }
        }
        self.emit_db(now, t, EvKind::Commit);
        let h = &self.hd();
        let (commit, sku_h) = (h.stores[self.store_of(t)].commit, h.skus[k].confirmed);
        ctx.metrics.inc(commit, 1);
        if confirmed {
            ctx.metrics.inc(sku_h, 1);
        }
        self.sku_gauges(ctx, k);
        if holds {
            self.release_lock(ctx, t);
        }
        self.release_gaps(ctx, t);
        let outcome = match kind {
            TxnKind::Purchase if order == NONE && limited => Outcome::LimitExceeded,
            TxnKind::Purchase if order == NONE => {
                let co = self.topo.checkouts[self.locate(a).0].box_ix as u16;
                let buyer = self.attempts[a as usize].buyer;
                let kind = EvKind::Rejected(RejectReason::SoldOut);
                let rejected = self.truth.emit(now, co, buyer, a, kind);
                // every sold-out path decided on a read
                if let Some(read) = read_ev {
                    self.truth.sold_out(observed_truth, read, rejected);
                }
                Outcome::SoldOut
            }
            TxnKind::Restore => Outcome::PaymentFailed,
            _ => Outcome::Ok,
        };
        let next = self.program(t).get(usize::from(self.db.txns.get(t).step) + 1);
        if matches!(next, Some(Step::ReleaseKvLock | Step::AdvisoryUnlock)) {
            self.after_commit(ctx, t, outcome);
        } else {
            self.free(ctx, t, a, End::Committed(outcome));
        }
    }

    /// D12: `t` committed with `outcome`, which the client gets after its post-commit step:
    /// the kv release, or the session unlock. Behind a pooler the unlock is a new transaction:
    /// the server connection goes back, and the unlock takes whichever it gets next.
    fn after_commit(&mut self, ctx: &mut Ctx<Event>, t: u32, outcome: Outcome) {
        let txn = self.db.txns.get_mut(t);
        txn.committed = Some(outcome);
        txn.step += 1;
        if txn.server != NONE && self.step_of(t) == Step::AdvisoryUnlock {
            self.server_release(ctx, t);
            if !self.server_acquire(ctx, t) {
                return;
            }
        }
        self.issue(ctx, t);
    }

    /// How `t` ends on `reason`: aborted, or, once committed (D12, a post-commit step that
    /// cannot run), with its commit's outcome.
    pub(crate) fn end_of(&self, t: u32, reason: AbortReason) -> End {
        match self.db.txns.get(t).committed {
            Some(o) => End::Committed(o),
            None => End::Aborted(reason),
        }
    }

    /// D12: the store session `t` runs on: its pooler server connection, else its attempt's
    /// pool connection. Both are slots on the store's gate, so they never collide.
    fn session_of(&self, t: u32) -> u32 {
        let txn = self.db.txns.get(t);
        if txn.server != NONE {
            txn.server
        } else {
            self.attempts[txn.attempt as usize].conn
        }
    }

    /// D12: takes the SKU's advisory lock for `t`'s session at submit, or waits FIFO under the
    /// wait timeout. Not re-entrant (D12): a leaked lock blocks its own session too.
    fn advisory_lock(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let (sku, session) = (self.row_of(t).1, self.session_of(t));
        let lock = &mut self.db.advisory[sku];
        if lock.owner == NONE {
            lock.owner = session;
            self.db.txns.get_mut(t).advisory = true;
            self.lock_acquired(ctx, t);
            self.request_cpu(ctx, t, false);
            return;
        }
        lock.waiters.push_back(t);
        self.db.txns.get_mut(t).wait = Wait::Advisory;
        let sku = sku as u16;
        self.emit_db(ctx.now().as_ns(), t, EvKind::LockWait { sku });
        self.arm_wait_timeout(ctx, t, true);
    }

    /// D12: `session` frees the SKU's advisory lock if it holds it; the next waiter takes it.
    fn advisory_release(&mut self, ctx: &mut Ctx<Event>, sku: usize, session: u32) {
        let lock = &mut self.db.advisory[sku];
        if lock.owner != session {
            return;
        }
        lock.owner = NONE;
        let Some(w) = lock.waiters.pop_front() else {
            return;
        };
        self.db.advisory[sku].owner = self.session_of(w);
        let txn = self.db.txns.get_mut(w);
        txn.advisory = true;
        txn.wait = Wait::None;
        self.lock_acquired(ctx, w);
        self.request_cpu(ctx, w, true);
    }

    /// D12 fencing: a stock statement carries `t`'s kv token. One below the row's highest token
    /// aborts with `fencing` (false); otherwise it raises the row's highest. The read carries
    /// it too, so a holder whose lock expired loses to a newer holder that already read.
    fn fenced(&mut self, ctx: &mut Ctx<Event>, t: u32) -> bool {
        let strategy = self.topo.stores[self.store_of(t)].cfg.strategy();
        if !matches!(strategy, StockStrategy::RedisLock { fencing: true, .. }) {
            return true;
        }
        let (r, token) = (self.row_of(t).0, self.db.txns.get(t).token);
        let row = &mut self.db.stock.rows[r];
        if token < row.max_token {
            self.abort(ctx, t, AbortReason::Fencing);
            return false;
        }
        row.max_token = token;
        true
    }

    /// D12: `t`'s lock step sends its kv command: `SET NX` with the TTL, or the
    /// compare-and-delete of its token.
    fn kv_lock_send(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let (a, token) = (self.db.txns.get(t).attempt, self.db.txns.get(t).token);
        let sku = self.row_of(t).1 as u16;
        let op = match (self.step_of(t), self.topo.stores[self.store_of(t)].cfg.strategy()) {
            (Step::AcquireKvLock, &StockStrategy::RedisLock { ttl_ms, .. }) => KvOp::SetNx {
                sku,
                ttl_ns: u64::from(ttl_ms) * MS,
            },
            _ => KvOp::CompareDel { sku, token },
        };
        let kv = self.lock_backend(a);
        self.kv_send(ctx, kv, a, op);
    }

    /// The kv (an index into `topo.stores`) holding attempt `a`'s locks.
    fn lock_backend(&self, a: u32) -> usize {
        self.topo.checkouts[self.locate(a).0]
            .lock_backend
            .expect("validation gives redis_lock a lock_backend link")
    }

    /// D12: the kv answered attempt `a`'s lock step. A granted lock goes on to the read; a
    /// taken one tries again; the release ends the txn with its commit's outcome.
    pub(crate) fn kv_reply(&mut self, ctx: &mut Ctx<Event>, a: u32, reply: KvReply) {
        let t = self.attempts[a as usize].txn;
        match (self.step_of(t), reply) {
            (Step::AcquireKvLock, KvReply::Ok(token)) => {
                self.db.txns.get_mut(t).token = token as u32;
                self.advance(ctx, t);
            }
            (Step::AcquireKvLock, KvReply::Busy) => self.kv_lock_busy(ctx, t),
            (Step::ReleaseKvLock, _) => {
                let o = self.db.txns.get(t).committed;
                self.free(ctx, t, a, End::Committed(o.expect("the release follows the commit")));
            }
            _ => unreachable!("only the lock steps wait for the kv"),
        }
    }

    /// D12: the lock is taken. `SET NX` again after the checkout backoff, up to
    /// `retry.max_attempts` tries in all; then the attempt answers `error`.
    fn kv_lock_busy(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let a = self.db.txns.get(t).attempt;
        let c = self.locate(a).0;
        let txn = self.db.txns.get_mut(t);
        txn.probe = txn.probe.saturating_add(1);
        let tries = u32::from(txn.probe);
        if tries >= self.topo.checkouts[c].cfg.retry.max_attempts {
            self.release_gaps(ctx, t);
            self.free(ctx, t, a, End::Committed(Outcome::Error));
            return;
        }
        txn.step -= 1; // `resume` advances back onto AcquireKvLock
        let d = self.retry_backoff_ns(c, tries);
        let r#gen = self.attempts[a as usize].r#gen;
        ctx.schedule_in(d, Event::AppDone { attempt: a, r#gen });
    }

    /// Applies `t`'s pending write (taken) at commit `seq`, recording a lost update.
    fn write_through(&mut self, t: u32, seq: u64) {
        let r = self.row_of(t).0;
        let txn = self.db.txns.get_mut(t);
        let read_ev = txn.read.map(|r| r.2);
        let Some((value, read_version, write_ev)) = txn.write.take() else {
            return;
        };
        let applied =
            self.db
                .stock
                .apply(r as u32, value, read_version, seq, read_ev, Some(write_ev));
        if let Applied::LostUpdate { overwritten } = applied {
            // [read_A, read_B, write_A, write_B]: A is the writer whose update was lost. Only a
            // lost decrement is oversold evidence; a lost restore undersells (ruling P2a-33).
            let value = |e: Option<Ev>| match e.map(|e| e.kind) {
                Some(EvKind::Read { value, .. } | EvKind::Write { value, .. }) => Some(value),
                _ => None,
            };
            if let (Some(read), Some(wrote)) = (value(overwritten[0]), value(overwritten[1]))
                && wrote < read
            {
                let w = [overwritten[0], read_ev, overwritten[1], Some(write_ev)];
                self.truth.lost_update(w);
            }
            let k = self.db.stock.sku_of(r as u32);
            self.db.stock.truth[k].lost_updates += 1;
        }
    }

    /// Ends `t` without committing; a held row lock goes to the next waiter. `t` waits in no
    /// queue here: `wait_timeout` takes it out of the lock or CPU queue first.
    fn abort(&mut self, ctx: &mut Ctx<Event>, t: u32, reason: AbortReason) {
        let now = ctx.now().as_ns();
        let seq = self.next_seq();
        let txn = self.db.txns.get_mut(t);
        txn.seq = seq; // pending StmtDone / WaitTimeout events go stale
        let (a, holds, order, kind, row, token) = (
            txn.attempt,
            txn.holds_lock,
            txn.order,
            txn.kind,
            txn.row as usize,
            txn.token,
        );
        if token != 0 {
            // D12: the app's error path releases its kv lock; nobody waits for the reply
            let sku = self.db.stock.sku_of(row as u32) as u16;
            let kv = self.lock_backend(a);
            self.kv_send(ctx, kv, NONE, KvOp::CompareDel { sku, token });
        }
        if order != NONE && kind == TxnKind::Purchase {
            self.orders[order as usize].status = OrderStatus::Aborted;
        }
        self.emit_db(now, t, EvKind::Abort(reason));
        let abort = self.hd().stores[self.store_of(t)].abort;
        ctx.metrics.inc(abort, 1);
        self.free(ctx, t, a, End::Aborted(reason));
        if holds {
            self.pass_lock(ctx, row, t); // only the id is used: the slot is free now
        }
        self.release_gaps(ctx, t);
    }

    /// Frees `t` at commit or abort. Its advisory lock goes first (D12: transaction scope, or an
    /// aborted session-scope holder), then a pooler server connection it holds (D10).
    pub(crate) fn free(&mut self, ctx: &mut Ctx<Event>, t: u32, a: u32, end: End) {
        let txn = self.db.txns.get(t);
        let xact = matches!(
            self.topo.stores[self.store_of(t)].cfg.strategy(),
            StockStrategy::AdvisoryLock {
                scope: LockScope::Transaction
            }
        );
        // ponytail: an aborted session-scope holder unlocks at once on its own connection (the
        // app's error path); model that unlock as a statement if its cost matters
        if txn.advisory && (xact || txn.committed.is_none()) {
            let (sku, session) = (self.row_of(t).1, self.session_of(t));
            self.advisory_release(ctx, sku, session);
        }
        self.server_release(ctx, t);
        self.db.txns.remove(t);
        self.attempts[a as usize].txn = NONE;
        self.effects.push_back(Effect::Done { attempt: a, end });
    }
}

/// A purchase's order commits: it claims its unit (D3; `claimed`: a NoSQL decrement already
/// did) and waits for payment or is confirmed (returned).
fn settle_purchase(o: &mut Order, stock: &mut StockTable, seq: u64, claimed: bool) -> bool {
    let ix = usize::from(o.sku);
    o.commit_seq = seq;
    if claimed {
        stock.truth[ix].orders_created += 1;
    } else {
        stock.claim(ix);
    }
    if o.needs_payment {
        o.status = OrderStatus::Pending;
        false
    } else {
        o.status = OrderStatus::Confirmed;
        stock.truth[ix].confirmed += 1;
        true
    }
}
