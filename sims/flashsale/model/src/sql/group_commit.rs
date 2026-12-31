//! D7: group commit, one coalescing writer per (store, SKU). A purchase's `GroupDecrement`
//! parks the txn (connection held) in the SKU's FIFO queue. An idle writer opens a window of
//! `max_wait_us` from the first queued member's arrival, closing early at `max_batch`. It then
//! takes the SKU row lock (FIFO with restores) as a pseudo-txn, runs one statement and one
//! commit on a store core, and judges the members in FIFO order at the commit: per-user unique
//! violators, then the first `min(remaining, row value)` get orders, the rest are sold out.

use std::collections::VecDeque;

use failcraft_engine_core::{Ctx, SampleNs, SimTime};
use failcraft_schema::{PerUserLimitCheck, RejectReason, StockStrategy};

use super::flavor::times;
use super::{End, settle_purchase};
use crate::entities::{EvKind, NONE, Outcome, Wait};
use crate::locks::LockMode;
use crate::model::{Event, FlashSale};
use crate::payment::Caller;

pub(crate) struct Coalescer {
    /// Parked purchase txns, FIFO.
    queue: VecDeque<u32 /*txn*/>,
    /// A window is open; its `BatchClose` carries `gen`.
    open: bool,
    r#gen: u32,
    /// The batch the writer runs; empty while it is idle.
    members: Vec<u32>,
    /// The batch statement is done: the writer's next core service is the commit.
    committing: bool,
    /// The members' fates at the batch commit (scratch).
    fates: Vec<Fate>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Fate {
    Unique,
    Order,
    SoldOut,
}

impl Coalescer {
    pub(crate) fn new(waiters: usize, max_batch: u32) -> Coalescer {
        // validation caps max_batch (4096)
        let batch = max_batch as usize;
        Coalescer {
            queue: VecDeque::with_capacity(waiters),
            open: false,
            r#gen: 0,
            members: Vec::with_capacity(batch),
            committing: false,
            fates: Vec::with_capacity(batch),
        }
    }
}

/// The writer's id in the row-lock and CPU queues: `NONE − 1 − sku`, never a slab id.
fn writer_id(sku: usize) -> u32 {
    NONE - 1 - sku as u32
}

impl FlashSale {
    /// The SKU whose writer `t` is, if `t` is a writer id.
    pub(super) fn writer_sku(&self, t: u32) -> Option<usize> {
        let k = NONE.wrapping_sub(1).wrapping_sub(t) as usize;
        (t != NONE && k < self.db.stock.truth.len()).then_some(k)
    }

    /// The store whose writer holds or awaits a row lock or core: every purchase runs on the
    /// stock store (D2), so only its writers ever run.
    pub(super) fn writer_store(&self) -> usize {
        self.topo.stock_store
    }

    /// `(max_batch, max_wait in ns)` of group-commit store `s`.
    fn batch_cfg(&self, s: usize) -> (usize, u64) {
        let StockStrategy::GroupCommit {
            max_batch,
            max_wait_us,
        } = *self.topo.stores[s].cfg.strategy()
        else {
            unreachable!("only group-commit programs park")
        };
        (max_batch as usize, u64::from(max_wait_us) * 1000)
    }

    /// `GroupDecrement`: park `t` in its SKU's queue under the db timeout, and poke the writer.
    pub(super) fn group_enqueue(&mut self, ctx: &mut Ctx<Event>, t: u32) {
        let (s, sku) = (self.store_of(t), self.row_of(t).1);
        debug_assert_eq!(
            s,
            self.writer_store(),
            "purchases run on the stock store (D2)"
        );
        let seq = self.next_seq();
        let txn = self.db.txns.get_mut(t);
        (txn.seq, txn.submitted_ns, txn.wait) = (seq, ctx.now().as_ns(), Wait::Batch);
        self.arm_wait_timeout(ctx, t, false);
        self.db.stores[s].batches[sku].queue.push_back(t);
        self.batch_poke(ctx, s, sku);
    }

    /// A queued member's db timeout passed: it leaves the queue (the caller aborts it).
    // shortcut: O(queue) like `RowLock::cancel`; index the queue if timeouts get frequent.
    pub(super) fn batch_leave(&mut self, t: u32) {
        let (s, sku) = (self.store_of(t), self.row_of(t).1);
        self.db.stores[s].batches[sku].queue.retain(|&m| m != t);
    }

    /// An idle writer with queued members opens a window from the first member's arrival; an
    /// open window holding `max_batch` members closes at once.
    fn batch_poke(&mut self, ctx: &mut Ctx<Event>, s: usize, sku: usize) {
        let (max_batch, wait_ns) = self.batch_cfg(s);
        let now = ctx.now().as_ns();
        let c = &mut self.db.stores[s].batches[sku];
        let Some(&first) = c.queue.front() else {
            return;
        };
        if !c.open && c.members.is_empty() {
            c.open = true;
            c.r#gen = c.r#gen.wrapping_add(1);
            let at = self.db.txns.get(first).submitted_ns.saturating_add(wait_ns);
            let (store, sku16, r#gen) = (s as u16, sku as u16, c.r#gen);
            ctx.schedule_at(
                SimTime(at.max(now)),
                Event::BatchClose {
                    store,
                    sku: sku16,
                    r#gen,
                },
            );
        }
        let c = &self.db.stores[s].batches[sku];
        if c.open && c.queue.len() >= max_batch {
            self.batch_close(ctx, s, sku, c.r#gen);
        }
    }

    /// The window closes: up to `max_batch` queued members form the batch (their timeouts go
    /// stale) and the writer requests the SKU row lock. Stale `gen` or no window: nothing.
    pub(crate) fn batch_close(&mut self, ctx: &mut Ctx<Event>, s: usize, sku: usize, r#gen: u32) {
        let max_batch = self.batch_cfg(s).0;
        let c = &mut self.db.stores[s].batches[sku];
        if !c.open || c.r#gen != r#gen {
            return;
        }
        c.open = false;
        let n = c.queue.len().min(max_batch);
        let mut members = std::mem::take(&mut c.members);
        members.extend(c.queue.drain(..n));
        for &m in &members {
            let seq = self.next_seq();
            let txn = self.db.txns.get_mut(m);
            (txn.seq, txn.wait) = (seq, Wait::None);
        }
        let empty = members.is_empty(); // every member timed out
        self.db.stores[s].batches[sku].members = members;
        if empty {
            return;
        }
        let (w, row) = (writer_id(sku), self.db.stock.rows_of(sku).start as usize);
        if self.db.stock.locks[row].try_grant(w, LockMode::Exclusive) {
            self.writer_cpu(ctx, w);
        } else {
            self.db.stock.locks[row].enqueue(w, LockMode::Exclusive);
        }
    }

    /// D8: the node of the SKU row the writer works on.
    fn writer_node(&self, sku: usize) -> usize {
        self.node_of(self.writer_store(), self.db.stock.rows_of(sku).start)
    }

    /// Writer `w` holds its row lock: a core now, or its row node's FIFO run queue.
    pub(super) fn writer_cpu(&mut self, ctx: &mut Ctx<Event>, w: u32) {
        let s = self.writer_store();
        let node = self.writer_node(self.writer_sku(w).expect("w is a writer id"));
        if self.db.stores[s].nodes[node].acquire(w) {
            self.start_service(ctx, w);
        }
        self.store_gauges(ctx, s);
    }

    /// The writer got a core: its statement (`stmt_time`) or its commit (`commit_time`).
    pub(super) fn writer_service(&mut self, ctx: &mut Ctx<Event>, sku: usize) {
        let s = self.writer_store();
        let (stmt_time, commit_time) = times(&self.topo.stores[s].cfg);
        let st = &mut self.db.stores[s];
        let (b, now) = (self.topo.stores[s].box_ix, ctx.now().as_ns());
        let paused = self.faults.pause_left(b, now);
        let d = if st.batches[sku].committing {
            commit_time
        } else {
            stmt_time
        }
        .sample_ns(&mut st.stream)
        .saturating_add(self.faults.extra_ns(b, now));
        let ev = Event::StmtDone {
            txn: writer_id(sku),
            seq: 0,
        };
        ctx.schedule_in(d, ev);
        let drain = self.sends_end_ns != u64::MAX;
        self.faults.hold(drain, ev, now, d, paused);
    }

    /// The writer's core service is over: after the statement, the commit takes a core; after
    /// the commit, the batch commits (on distributed SQL after the Raft wait, D8).
    pub(super) fn writer_done(&mut self, ctx: &mut Ctx<Event>, sku: usize) {
        let (s, node) = (self.writer_store(), self.writer_node(sku));
        if let Some(pause_len) = self
            .faults
            .pause_len(self.topo.stores[s].box_ix, ctx.now().as_ns())
        {
            let ev = Event::StmtDone {
                txn: writer_id(sku),
                seq: 0,
            };
            ctx.schedule_in(pause_len, ev);
            let drain = self.sends_end_ns != u64::MAX;
            self.faults
                .hold(drain, ev, ctx.now().as_ns(), pause_len, pause_len);
            return;
        }
        if let Some(next) = self.db.stores[s].nodes[node].release() {
            self.start_service(ctx, next);
        }
        self.store_gauges(ctx, s);
        let st = &mut self.db.stores[s];
        if st.batches[sku].committing {
            match &st.raft {
                Some(raft) => {
                    let d = raft.sample_ns(&mut st.stream);
                    let txn = writer_id(sku);
                    ctx.schedule_in(d, Event::RaftDone { txn, seq: 0 });
                }
                None => self.batch_commit(ctx, s, sku),
            }
        } else {
            let c = &mut st.batches[sku];
            c.committing = true;
            self.writer_cpu(ctx, writer_id(sku));
        }
    }

    /// The batch commits (D7): one `Read` and one `Write` of the SKU row, then each member's
    /// `OrderCreated` or `Rejected` in FIFO order, then `Commit`. The writer releases the row
    /// lock and goes idle, opening the next window if members are queued.
    pub(crate) fn batch_commit(&mut self, ctx: &mut Ctx<Event>, s: usize, sku: usize) {
        let now = ctx.now().as_ns();
        self.db.commit_seq += 1;
        let seq = self.db.commit_seq;
        let row = self.db.stock.rows_of(sku).start;
        let (value, version) = {
            let r = &self.db.stock.rows[row as usize];
            (r.value, r.version)
        };
        let c = &mut self.db.stores[s].batches[sku];
        let (members, mut fates) = (std::mem::take(&mut c.members), std::mem::take(&mut c.fates));
        // shortcut: O(batch²) sibling scan for the unique check (batch ≤ 4096); index buyers if
        // big batches with unique_constraint ever matter.
        let mut granted = 0i64;
        for (i, &m) in members.iter().enumerate() {
            let Caller::Attempt(a) = self.db.txns.get(m).owner else {
                unreachable!("only checkout attempts run group commit");
            };
            let buyer = self.attempts[a as usize].buyer;
            let unique = self.topo.checkouts[self.locate(a).0]
                .cfg
                .per_user_limit_check
                == PerUserLimitCheck::UniqueConstraint;
            // D9 per member: a live order, or an order this batch grants an earlier sibling
            let dup = unique
                && (self.unique_blocks(a, sku as u16)
                    || members[..i]
                        .iter()
                        .zip(&fates)
                        .any(|(&o, &f)| f == Fate::Order && self.buyer_of(o) == buyer));
            fates.push(if dup {
                Fate::Unique
            } else if granted < value {
                granted += 1;
                Fate::Order
            } else {
                Fate::SoldOut
            });
        }
        // the writer holds the row lock: never a lost update
        let first = members[0];
        let (store_box, first_buyer, first_attempt) = {
            let Caller::Attempt(a) = self.db.txns.get(first).owner else {
                unreachable!("only checkout attempts run group commit");
            };
            let pg = self.topo.stores[s].box_ix as u16;
            (pg, self.attempts[a as usize].buyer, a)
        };
        let k = sku as u16;
        let read = self.emit_db(now, first, EvKind::Read { sku: k, value });
        let wrote = value - granted;
        let write = self.emit_db(
            now,
            first,
            EvKind::Write {
                sku: k,
                value: wrote,
            },
        );
        self.db
            .stock
            .apply(row, wrote, version, seq, Some(read), Some(write));
        self.replicate_row(ctx, s, row); // D11
        let mut confirmed = 0;
        let mut bot_confirmed = 0;
        for (&m, &fate) in members.iter().zip(&fates) {
            let owner = self.db.txns.get(m).owner;
            let Caller::Attempt(a) = owner else {
                unreachable!("only checkout attempts run group commit");
            };
            match fate {
                Fate::Unique => self.unique_violation(ctx, m),
                Fate::Order => {
                    if self.topo.checkouts[self.locate(a).0].queue.is_some() {
                        self.db.stock.truth[sku].true_remaining -= 1;
                        self.attempts[a as usize].claim_row = row;
                    } else {
                        let id = self.insert_order(now, owner, row);
                        self.attempts[a as usize].order = id;
                        let o = &mut self.orders[id as usize];
                        if settle_purchase(o, &mut self.db.stock, seq, false) {
                            confirmed += 1;
                            if self.buyers[o.buyer as usize].bot != NONE {
                                bot_confirmed += 1;
                            }
                        }
                    }
                    self.release_gaps(ctx, m);
                    self.free(ctx, m, owner, End::Committed(Outcome::Ok));
                }
                Fate::SoldOut => {
                    let c = self.locate(a).0;
                    let (co, buyer) = (
                        self.topo.checkouts[c].box_ix as u16,
                        self.attempts[a as usize].buyer,
                    );
                    let kind = EvKind::Rejected(RejectReason::SoldOut);
                    let rejected = self.truth.emit(now, co, buyer, a, kind);
                    // truth after the batch's own claims: every unit was granted before
                    let truth = self.db.stock.truth[sku].true_remaining;
                    self.truth.sold_out(truth, read, rejected);
                    self.release_gaps(ctx, m);
                    self.free(ctx, m, owner, End::Committed(Outcome::SoldOut));
                }
            }
        }
        self.truth
            .emit(now, store_box, first_buyer, first_attempt, EvKind::Commit);
        let h = &self.hd();
        let (commit, batch_size, sku_h, bot_sku_h) = (
            h.stores[s].commit,
            h.stores[s].batch_size,
            h.skus[sku].confirmed,
            h.skus[sku].bot_confirmed,
        );
        ctx.metrics.inc(commit, 1);
        ctx.metrics.inc(sku_h, confirmed);
        if bot_confirmed > 0 {
            ctx.metrics.inc(bot_sku_h, bot_confirmed);
        }
        ctx.metrics.observe_ns(batch_size, members.len() as u64);
        self.sku_gauges(ctx, sku);
        let c = &mut self.db.stores[s].batches[sku];
        (c.members, c.fates, c.committing) = (members, fates, false);
        c.members.clear();
        c.fates.clear();
        self.pass_lock(ctx, row as usize, writer_id(sku));
        self.batch_poke(ctx, s, sku);
    }
}
