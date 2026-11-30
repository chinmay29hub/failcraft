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
    /// `UPDATE orders SET status = …`; the txn's kind says confirmed or cancelled.
    SetOrder,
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
