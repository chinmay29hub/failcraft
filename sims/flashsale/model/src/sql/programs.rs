//! Transaction programs: the statement steps each (strategy, txn kind) runs.

use failcraft_schema::{LockScope, StockStrategy};

use crate::entities::TxnKind;
use crate::validate::StoreCfg;

/// One step of a transaction program. Update deltas apply to the value the txn read.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step {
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
    /// `UPDATE … SET stock = stock + 1`
    UpdateIncrement,
    InsertOrder,
    /// D18: `INSERT INTO orders … ON CONFLICT (key) DO NOTHING`.
    InsertOrderIdempotent,
    /// D19: `INSERT INTO outbox …` in the same txn when the store has a relay.
    InsertOutbox,
    /// `UPDATE orders SET status = …`; the txn's kind says confirmed or cancelled.
    SetOrder,
    /// D20: `UPDATE orders SET status = 'confirmed' WHERE id = … AND status = 'pending'`.
    SetOrderGuarded,
    /// D20: `SELECT id FROM orders WHERE status = 'pending' AND expires_at <= now LIMIT batch`.
    SelectExpired,
    /// D20: cancel the expired orders and restore their stock holds.
    CancelAndRestore,
    /// D5: `SELECT id … WHERE status = 'free' ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED`; the
    /// claimed unit becomes `txn.row`. No unit: sold out.
    ClaimSkipLocked,
    /// D5: `UPDATE units SET status = 'reserved'` on the claimed unit.
    MarkReserved,
    /// D5: `UPDATE units SET status = 'free'` on the order's unit.
    MarkFree,
    /// D6: `UPDATE … SET stock = stock - 1 WHERE stock >= 1` on the probed bucket (`txn.row`);
    /// 0 rows releases the lock and probes the next bucket, up to `probes`.
    ProbeDecrement,
    /// D7: park in the SKU's group-commit queue (connection held); the coalescing writer
    /// decrements, commits and ends the txn. Locks no row itself: the writer does.
    GroupDecrement,
    /// D9: `PutItem stock = <read value + delta>`, unconditional.
    PutLiteral(i64),
    /// D9: `PutItem stock = <read value + delta>` if the item's version is still the read one.
    PutIfVersion(i64),
    /// D9: `UpdateItem stock = stock - 1` if `stock >= 1`.
    PutDecrementIf,
    /// D9: `PutDecrementIf` on the probed bucket item (`txn.row`); a failed condition probes
    /// the next bucket, up to `probes`.
    PutProbe,
    /// D9: `UpdateItem stock = stock + 1`.
    PutIncrement,
    /// D9: put the order item; with `unique_constraint`, conditional on the buyer having none.
    PutOrder,
    /// D12: `SET lock:<sku> <token> NX PX ttl` on the checkout's kv; not a statement. A taken
    /// lock retries after the checkout backoff, up to `retry.max_attempts` tries.
    AcquireKvLock,
    /// D12: `SELECT pg_advisory[_xact]_lock(sku)`: the SKU's FIFO advisory lock.
    AdvisoryLock,
    Commit,
    /// D12, after `Commit`: the compare-and-delete script on the kv; not a statement.
    ReleaseKvLock,
    /// D12, after `Commit`: `SELECT pg_advisory_unlock(sku)`, a new transaction. It frees the
    /// lock only on the server connection that took it.
    AdvisoryUnlock,
}

impl Step {
    pub(crate) fn locks_row(self) -> bool {
        matches!(
            self,
            Step::ReadForUpdate
                | Step::UpdateLiteral(_)
                | Step::UpdateIfVersion(_)
                | Step::UpdateDecrementIf
                | Step::UpdateIncrement
                | Step::ClaimSkipLocked
                | Step::MarkReserved
                | Step::MarkFree
                | Step::ProbeDecrement
        )
    }

    /// D9: a NoSQL write to a stock item, applied FIFO per item.
    pub(crate) fn puts_stock(self) -> bool {
        matches!(
            self,
            Step::PutLiteral(_)
                | Step::PutIfVersion(_)
                | Step::PutDecrementIf
                | Step::PutProbe
                | Step::PutIncrement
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
const ROW_PER_UNIT: &[Step] = &[
    Step::CountUserOrders,
    Step::ClaimSkipLocked,
    Step::App,
    Step::MarkReserved,
    Step::InsertOrder,
    Step::Commit,
];
const BUCKETED: &[Step] = &[
    Step::CountUserOrders,
    Step::App,
    Step::ProbeDecrement,
    Step::InsertOrder,
    Step::Commit,
];
const GROUP_COMMIT: &[Step] = &[Step::CountUserOrders, Step::App, Step::GroupDecrement];
// D12: the naive RMW program under a lock.
const REDIS_LOCK: &[Step] = &[
    Step::CountUserOrders,
    Step::AcquireKvLock,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::InsertOrder,
    Step::Commit,
    Step::ReleaseKvLock,
];
const ADVISORY_XACT: &[Step] = &[
    Step::CountUserOrders,
    Step::AdvisoryLock,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::InsertOrder,
    Step::Commit,
];
const ADVISORY_SESSION: &[Step] = &[
    Step::CountUserOrders,
    Step::AdvisoryLock,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::InsertOrder,
    Step::Commit,
    Step::AdvisoryUnlock,
];

// Restore (cancel + give the unit back) mirrors each purchase; the optimistic one re-runs on a
// version conflict without a cap (D7).
const RESTORE_NAIVE_RMW: &[Step] = &[
    Step::Read,
    Step::App,
    Step::UpdateLiteral(1),
    Step::SetOrder,
    Step::Commit,
];
const RESTORE_SELECT_FOR_UPDATE: &[Step] = &[
    Step::ReadForUpdate,
    Step::App,
    Step::UpdateLiteral(1),
    Step::SetOrder,
    Step::Commit,
];
const RESTORE_OPTIMISTIC: &[Step] = &[
    Step::Read,
    Step::App,
    Step::UpdateIfVersion(1),
    Step::SetOrder,
    Step::Commit,
];
const RESTORE_CONDITIONAL_UPDATE: &[Step] = &[Step::UpdateIncrement, Step::SetOrder, Step::Commit];
const RESTORE_ROW_PER_UNIT: &[Step] = &[Step::MarkFree, Step::SetOrder, Step::Commit];
/// A row-per-unit confirm also marks the unit sold, at commit: its value stays 0.
const CONFIRM: &[Step] = &[Step::SetOrder, Step::Commit];
/// D20: when expiry exists, confirm only if still pending.
const CONFIRM_GUARDED: &[Step] = &[Step::SetOrderGuarded, Step::Commit];
/// D20: reservation expiry sweeps expired pending orders and restores stock.
const EXPIRE: &[Step] = &[Step::SelectExpired, Step::CancelAndRestore, Step::Commit];

// D9 NoSQL programs: every step is its own operation and the program ends without a `Commit`
// step. A purchase decrement that finds no stock ends the txn as sold out.
const NOSQL_NAIVE_RMW: &[Step] = &[Step::Read, Step::App, Step::PutLiteral(-1), Step::PutOrder];
const NOSQL_OPTIMISTIC: &[Step] = &[
    Step::Read,
    Step::App,
    Step::PutIfVersion(-1),
    Step::PutOrder,
];
const NOSQL_CONDITIONAL_UPDATE: &[Step] = &[Step::App, Step::PutDecrementIf, Step::PutOrder];
const NOSQL_BUCKETED: &[Step] = &[Step::App, Step::PutProbe, Step::PutOrder];
/// Also the compensating increment after a failed order put (`txn.order` NONE).
const NOSQL_RESTORE: &[Step] = &[Step::PutIncrement, Step::SetOrder];
const NOSQL_CONFIRM: &[Step] = &[Step::SetOrder];
const NOSQL_CONFIRM_GUARDED: &[Step] = &[Step::SetOrderGuarded];
const NOSQL_EXPIRE: &[Step] = &[Step::SelectExpired, Step::CancelAndRestore];

// D13: with kv stock the order store only writes the order; the kv holds the stock.
const ORDER_ONLY: &[Step] = &[Step::InsertOrder, Step::Commit];
const ORDER_ONLY_IDEMPOTENT: &[Step] = &[Step::InsertOrderIdempotent, Step::Commit];
const RESTORE_ORDER_ONLY: &[Step] = &[Step::SetOrder, Step::Commit];

// D17: direct async path purchase programs (stock decision without InsertOrder / PutOrder).
const DIRECT_NAIVE_RMW: &[Step] = &[
    Step::CountUserOrders,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::Commit,
];
const DIRECT_SELECT_FOR_UPDATE: &[Step] = &[
    Step::CountUserOrders,
    Step::ReadForUpdate,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::Commit,
];
const DIRECT_OPTIMISTIC: &[Step] = &[
    Step::CountUserOrders,
    Step::Read,
    Step::App,
    Step::UpdateIfVersion(-1),
    Step::Commit,
];
const DIRECT_CONDITIONAL_UPDATE: &[Step] = &[
    Step::CountUserOrders,
    Step::App,
    Step::UpdateDecrementIf,
    Step::Commit,
];
const DIRECT_ROW_PER_UNIT: &[Step] = &[
    Step::CountUserOrders,
    Step::ClaimSkipLocked,
    Step::App,
    Step::MarkReserved,
    Step::Commit,
];
const DIRECT_BUCKETED: &[Step] = &[
    Step::CountUserOrders,
    Step::App,
    Step::ProbeDecrement,
    Step::Commit,
];
const DIRECT_REDIS_LOCK: &[Step] = &[
    Step::CountUserOrders,
    Step::AcquireKvLock,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::Commit,
    Step::ReleaseKvLock,
];
const DIRECT_ADVISORY_XACT: &[Step] = &[
    Step::CountUserOrders,
    Step::AdvisoryLock,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::Commit,
];
const DIRECT_ADVISORY_SESSION: &[Step] = &[
    Step::CountUserOrders,
    Step::AdvisoryLock,
    Step::Read,
    Step::App,
    Step::UpdateLiteral(-1),
    Step::Commit,
    Step::AdvisoryUnlock,
];
const DIRECT_NOSQL_NAIVE_RMW: &[Step] = &[Step::Read, Step::App, Step::PutLiteral(-1)];
const DIRECT_NOSQL_OPTIMISTIC: &[Step] = &[Step::Read, Step::App, Step::PutIfVersion(-1)];
const DIRECT_NOSQL_CONDITIONAL_UPDATE: &[Step] = &[Step::App, Step::PutDecrementIf];
const DIRECT_NOSQL_BUCKETED: &[Step] = &[Step::App, Step::PutProbe];

/// D13/D18: the order store's program for a txn of `kind` with a kv stock store or worker.
pub(crate) fn order_only(kind: TxnKind, idempotent: bool) -> &'static [Step] {
    match kind {
        TxnKind::Purchase if idempotent => ORDER_ONLY_IDEMPOTENT,
        TxnKind::Purchase => ORDER_ONLY,
        TxnKind::Confirm => CONFIRM,
        TxnKind::Restore => RESTORE_ORDER_ONLY,
    }
}

/// D19: one-statement read used by a polling outbox relay.
const SYSTEM_READ: &[Step] = &[Step::Read, Step::Commit];
const SYSTEM_NOSQL_READ: &[Step] = &[Step::Read];

pub(crate) fn system_read(cfg: &StoreCfg) -> &'static [Step] {
    if matches!(cfg, StoreCfg::Nosql(_)) {
        SYSTEM_NOSQL_READ
    } else {
        SYSTEM_READ
    }
}

pub(crate) fn confirm(cfg: &StoreCfg, guarded: bool) -> &'static [Step] {
    match (matches!(cfg, StoreCfg::Nosql(_)), guarded) {
        (true, true) => NOSQL_CONFIRM_GUARDED,
        (true, false) => NOSQL_CONFIRM,
        (false, true) => CONFIRM_GUARDED,
        (false, false) => CONFIRM,
    }
}

pub(crate) fn expire(cfg: &StoreCfg) -> &'static [Step] {
    if matches!(cfg, StoreCfg::Nosql(_)) {
        NOSQL_EXPIRE
    } else {
        EXPIRE
    }
}

/// D17: the direct async path's purchase program on store `cfg` (no `InsertOrder`/`PutOrder`).
pub(crate) fn program_of_direct(cfg: &StoreCfg) -> &'static [Step] {
    if let StoreCfg::Nosql(c) = cfg {
        return match c.strategy {
            StockStrategy::NaiveRmw {} => DIRECT_NOSQL_NAIVE_RMW,
            StockStrategy::Optimistic { .. } => DIRECT_NOSQL_OPTIMISTIC,
            StockStrategy::ConditionalUpdate {} => DIRECT_NOSQL_CONDITIONAL_UPDATE,
            StockStrategy::Bucketed { .. } => DIRECT_NOSQL_BUCKETED,
            _ => unreachable!("validation refuses this strategy"),
        };
    }
    match cfg.strategy() {
        StockStrategy::NaiveRmw {} => DIRECT_NAIVE_RMW,
        StockStrategy::SelectForUpdate {} => DIRECT_SELECT_FOR_UPDATE,
        StockStrategy::Optimistic { .. } => DIRECT_OPTIMISTIC,
        StockStrategy::ConditionalUpdate {} => DIRECT_CONDITIONAL_UPDATE,
        StockStrategy::RowPerUnit { .. } => DIRECT_ROW_PER_UNIT,
        StockStrategy::Bucketed { .. } => DIRECT_BUCKETED,
        StockStrategy::GroupCommit { .. } => GROUP_COMMIT,
        StockStrategy::RedisLock { .. } => DIRECT_REDIS_LOCK,
        StockStrategy::AdvisoryLock {
            scope: LockScope::Transaction,
        } => DIRECT_ADVISORY_XACT,
        StockStrategy::AdvisoryLock {
            scope: LockScope::Session,
        } => DIRECT_ADVISORY_SESSION,
        _ => unreachable!("validation refuses this strategy"),
    }
}

/// The program a txn of `kind` runs on store `cfg`.
pub(crate) fn program_of(cfg: &StoreCfg, kind: TxnKind) -> &'static [Step] {
    let StoreCfg::Nosql(c) = cfg else {
        return program(cfg.strategy(), kind);
    };
    match (kind, &c.strategy) {
        (TxnKind::Confirm, _) => NOSQL_CONFIRM,
        (TxnKind::Restore, _) => NOSQL_RESTORE,
        (TxnKind::Purchase, StockStrategy::NaiveRmw {}) => NOSQL_NAIVE_RMW,
        (TxnKind::Purchase, StockStrategy::Optimistic { .. }) => NOSQL_OPTIMISTIC,
        (TxnKind::Purchase, StockStrategy::ConditionalUpdate {}) => NOSQL_CONDITIONAL_UPDATE,
        (TxnKind::Purchase, StockStrategy::Bucketed { .. }) => NOSQL_BUCKETED,
        // the capability matrix admits these four NoSQL strategies only
        _ => unreachable!("validation refuses this strategy"),
    }
}

pub(crate) fn program(s: &StockStrategy, kind: TxnKind) -> &'static [Step] {
    match (kind, s) {
        (TxnKind::Confirm, _) => CONFIRM,
        (TxnKind::Purchase, StockStrategy::NaiveRmw {}) => NAIVE_RMW,
        (TxnKind::Purchase, StockStrategy::SelectForUpdate {}) => SELECT_FOR_UPDATE,
        (TxnKind::Purchase, StockStrategy::Optimistic { .. }) => OPTIMISTIC,
        (TxnKind::Purchase, StockStrategy::ConditionalUpdate {}) => CONDITIONAL_UPDATE,
        (TxnKind::Purchase, StockStrategy::RowPerUnit { .. }) => ROW_PER_UNIT,
        (TxnKind::Purchase, StockStrategy::Bucketed { .. }) => BUCKETED,
        (TxnKind::Purchase, StockStrategy::GroupCommit { .. }) => GROUP_COMMIT,
        (TxnKind::Purchase, StockStrategy::RedisLock { .. }) => REDIS_LOCK,
        (
            TxnKind::Purchase,
            StockStrategy::AdvisoryLock {
                scope: LockScope::Transaction,
            },
        ) => ADVISORY_XACT,
        (
            TxnKind::Purchase,
            StockStrategy::AdvisoryLock {
                scope: LockScope::Session,
            },
        ) => ADVISORY_SESSION,
        (TxnKind::Restore, StockStrategy::NaiveRmw {}) => RESTORE_NAIVE_RMW,
        (TxnKind::Restore, StockStrategy::SelectForUpdate {}) => RESTORE_SELECT_FOR_UPDATE,
        (TxnKind::Restore, StockStrategy::Optimistic { .. }) => RESTORE_OPTIMISTIC,
        // D6: a bucketed restore increments the order's own bucket (`order.row`); D7: a
        // group-commit restore queues FIFO with the writer on the SKU row lock; D12: a restore
        // takes no lock, it increments in place
        (
            TxnKind::Restore,
            StockStrategy::ConditionalUpdate {}
            | StockStrategy::Bucketed { .. }
            | StockStrategy::GroupCommit { .. }
            | StockStrategy::RedisLock { .. }
            | StockStrategy::AdvisoryLock { .. },
        ) => RESTORE_CONDITIONAL_UPDATE,
        (TxnKind::Restore, StockStrategy::RowPerUnit { .. }) => RESTORE_ROW_PER_UNIT,
        // check_modelled() (MODELLED_STRATEGIES) rejects every other strategy until its own
        // task lands.
        _ => unreachable!("validation refuses this strategy"),
    }
}
