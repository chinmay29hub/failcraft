//! Read, lock and conflict rules per SQL store kind and isolation.

use failcraft_schema::{Dist, DistributedSqlConfig, DsqlFlavor, Isolation, NosqlFlavor};

use crate::validate::StoreCfg;

pub(crate) struct Rules {
    /// Plain reads see the txn's first-statement snapshot instead of a fresh one.
    pub snapshot_reads: bool,
    /// A row lock granted on a row changed since the snapshot fails with 40001.
    pub rr_conflict_aborts: bool,
    /// `per_user_limit_check: locking_read` takes gap locks (D4).
    pub gap_locks: bool,
    /// Plain reads take a shared row lock.
    pub shared_plain_reads: bool,
    /// D9 (NoSQL): every statement is its own operation. No row locks and no `Commit` step;
    /// a write's effect (and claim) applies when its statement completes.
    pub autocommit: bool,
    /// Aurora DSQL: optimistic concurrency. No row locks; statements run on the snapshot and a
    /// write conflicts at commit if its row committed since (40001).
    pub occ: bool,
}

pub(crate) fn rules(cfg: &StoreCfg) -> Rules {
    let rule = |snapshot_reads, rr_conflict_aborts, gap_locks, shared| Rules {
        snapshot_reads,
        rr_conflict_aborts,
        gap_locks,
        shared_plain_reads: shared,
        autocommit: false,
        occ: false,
    };
    if let StoreCfg::Nosql(_) = cfg {
        // D9: every read and conditional check sees the latest applied item
        return Rules {
            autocommit: true,
            ..rule(false, false, false, false)
        };
    }
    // D8: Yugabyte takes the Postgres rows (`isolation()` maps its RC to RR unless
    // `read_committed_enabled`), TiDB MySQL's (the capability matrix rejects its SERIALIZABLE)
    let mysql = match cfg {
        StoreCfg::Postgres(_) => false,
        StoreCfg::Mysql(_) => true,
        StoreCfg::DistributedSql(c) => {
            matches!(c.flavor, DsqlFlavor::Tidb { .. } | DsqlFlavor::Vitess {})
        }
        _ => unreachable!("check_modelled admits SQL stores only"),
    };
    if let StoreCfg::DistributedSql(c) = cfg
        && matches!(c.flavor, DsqlFlavor::AuroraDsql {})
    {
        return Rules {
            occ: true,
            ..rule(true, false, false, false)
        };
    }
    match (mysql, cfg.isolation()) {
        (false, Isolation::ReadCommitted) => rule(false, false, false, false),
        (false, _) => rule(true, true, false, false),
        // D4: InnoDB never fails with 40001; RR's locking statements read the latest row
        (true, Isolation::ReadCommitted) => rule(false, false, false, false),
        (true, Isolation::RepeatableRead) => rule(true, false, true, false),
        (true, Isolation::Serializable) => rule(false, false, true, true),
    }
}

/// `(stmt_time, commit_time)` of a SQL store.
pub(crate) fn times(cfg: &StoreCfg) -> (&Dist, &Dist) {
    match cfg {
        StoreCfg::Postgres(c) => (&c.stmt_time, &c.commit_time),
        StoreCfg::Mysql(c) => (&c.stmt_time, &c.commit_time),
        StoreCfg::DistributedSql(c) => (&c.stmt_time, &c.commit_time),
        // D9: no commit statement; every operation takes `op_time`
        StoreCfg::Nosql(c) => (&c.op_time, &c.op_time),
        _ => unreachable!("check_modelled admits SQL and NoSQL stores only"),
    }
}

/// D8: `(nodes, cores per node)` of a SQL store; Postgres and MySQL are one node.
pub(crate) fn nodes(cfg: &StoreCfg) -> (u32, u32) {
    match cfg {
        StoreCfg::Postgres(c) => (1, c.cpu_cores),
        StoreCfg::Mysql(c) => (1, c.cpu_cores),
        StoreCfg::DistributedSql(c) => (c.nodes, c.cores_per_node),
        // D9: operations off the stock rows never queue; stock writes queue per row instead
        StoreCfg::Nosql(_) => (1, u32::MAX),
        // D13: the kv's single core lives in `kv::Kv`; its `Db` store runs no statements
        StoreCfg::CacheKv(_) => (1, 1),
    }
}

/// D8: TiDB's PD timestamp service time.
pub(crate) fn tso_time(cfg: &StoreCfg) -> Option<&Dist> {
    match cfg {
        StoreCfg::DistributedSql(DistributedSqlConfig {
            flavor: DsqlFlavor::Tidb { tso_time },
            ..
        }) => Some(tso_time),
        _ => None,
    }
}

/// D4: `deadlock_check_ns` when the store detects deadlocks (MySQL `deadlock_detect`).
pub(crate) fn deadlock_check_ns(cfg: &StoreCfg) -> Option<u32> {
    match cfg {
        StoreCfg::Mysql(c) if c.deadlock_detect => Some(c.deadlock_check_ns),
        _ => None,
    }
}

/// D4: MySQL's `innodb_lock_wait_timeout`, in ms.
pub(crate) fn lock_wait_timeout_ms(cfg: &StoreCfg) -> Option<u32> {
    match cfg {
        StoreCfg::Mysql(c) => Some(c.lock_wait_timeout_ms),
        _ => None,
    }
}

/// D9: DynamoDB's `item_wcu`.
pub(crate) fn item_wcu(cfg: &StoreCfg) -> Option<u32> {
    match cfg {
        StoreCfg::Nosql(c) => match c.flavor {
            NosqlFlavor::Dynamodb { item_wcu } => Some(item_wcu),
            NosqlFlavor::CassandraLwt { .. } | NosqlFlavor::AerospikeAp {} => None,
        },
        _ => None,
    }
}

/// D9: Cassandra LWT's `(rounds, rtt, cas_timeout_ms)`.
pub(crate) fn lwt(cfg: &StoreCfg) -> Option<(u32, &Dist, u32)> {
    match cfg {
        StoreCfg::Nosql(c) => match &c.flavor {
            NosqlFlavor::CassandraLwt {
                rounds,
                rtt,
                cas_timeout_ms,
            } => Some((*rounds, rtt, *cas_timeout_ms)),
            NosqlFlavor::Dynamodb { .. } | NosqlFlavor::AerospikeAp {} => None,
        },
        _ => None,
    }
}

/// Vitess's tablet hot-row protection: transactions allowed per row (holder plus waiters).
/// Source: Vitess `--hot-row-protection-*` defaults (5 concurrent + 20 queued).
pub(crate) const VITESS_HOT_ROW_LIMIT: usize = 25;

/// Vitess's tablet-wide cap on transactions waiting in hot-row queues, over every row.
pub(crate) const VITESS_HOT_ROW_TOTAL: usize = 1000;

/// A lock request that cannot be granted is refused when its row already has 25 transactions
/// (holders plus waiters) or 1,000 wait in total.
pub(crate) fn hot_row_rejects(holders: usize, waiters: usize, total_waiters: usize) -> bool {
    holders + waiters >= VITESS_HOT_ROW_LIMIT || total_waiters >= VITESS_HOT_ROW_TOTAL
}

pub(crate) fn hot_row_gate(cfg: &StoreCfg) -> bool {
    matches!(
        cfg,
        StoreCfg::DistributedSql(DistributedSqlConfig {
            flavor: DsqlFlavor::Vitess {},
            ..
        })
    )
}

/// Spanner's extra lock hold after the commit round trip.
pub(crate) fn commit_wait(cfg: &StoreCfg) -> Option<&Dist> {
    match cfg {
        StoreCfg::DistributedSql(DistributedSqlConfig {
            flavor: DsqlFlavor::Spanner { commit_wait },
            ..
        }) => Some(commit_wait),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hot_row_gate_caps_per_row_and_in_total() {
        assert!(!hot_row_rejects(1, 23, 23)); // 24 on the row: room for one more
        assert!(hot_row_rejects(5, 20, 20)); // the row is full: 5 running + 20 queued
        assert!(!hot_row_rejects(1, 5, 999));
        assert!(hot_row_rejects(1, 5, 1000)); // 1,000 wait in total
    }
}
