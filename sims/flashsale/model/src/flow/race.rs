//! Race windows (F8): how stale reads turn into lost updates, 40001 aborts or optimistic
//! re-runs. A txn's window runs from the snapshot its decision rests on to its lock grant;
//! `m = λ_c · w` committed row writes land inside it on average.

use failcraft_schema::{Isolation, StockStrategy};

/// What a stale read does at lock outflow.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Race {
    /// The decision re-checks the latest row: no window.
    None,
    /// READ COMMITTED `naive_rmw`: the stale write overwrites the versions it missed.
    LostUpdate,
    /// REPEATABLE READ / SERIALIZABLE: the stale share aborts with 40001.
    Abort,
    /// READ COMMITTED `optimistic`: the stale share gets 0 rows and re-runs.
    Rerun,
}

pub(crate) fn race(strategy: &StockStrategy, iso: Isolation) -> Race {
    match (iso, strategy) {
        (Isolation::RepeatableRead | Isolation::Serializable, _) => Race::Abort,
        (Isolation::ReadCommitted, StockStrategy::NaiveRmw {}) => Race::LostUpdate,
        (Isolation::ReadCommitted, StockStrategy::Optimistic { .. }) => Race::Rerun,
        // the other strategies never reach the flow server: kind_flow_arm rejects them
        (
            Isolation::ReadCommitted,
            StockStrategy::SelectForUpdate {}
            | StockStrategy::ConditionalUpdate {}
            | StockStrategy::GroupCommit { .. }
            | StockStrategy::RowPerUnit { .. }
            | StockStrategy::Bucketed { .. }
            | StockStrategy::LuaReservation {}
            | StockStrategy::KvDecr { .. }
            | StockStrategy::RedisLock { .. }
            | StockStrategy::AdvisoryLock { .. },
        ) => Race::None,
    }
}

/// The race window `w` (s). `pre_snapshot_s`: the time from the txn's snapshot (its first
/// statement) to the submit of its locking statement; 0 when that statement is the first.
/// `hold_s`: the mean time from the write's submit to the commit. Aurora DSQL's optimistic txns
/// have no lock, so their window runs on to the commit; a lost update's write lands at the
/// commit. 0 otherwise.
pub(crate) fn window_s(
    race: Race,
    stmt_s: f64,
    app_mean_s: f64,
    cpu_wait_s: f64,
    lock_wait_s: f64,
    pre_snapshot_s: f64,
    hold_s: f64,
) -> f64 {
    match race {
        Race::None => 0.0,
        // from the `Read` to the lock grant
        Race::Rerun => app_mean_s + cpu_wait_s + lock_wait_s,
        // a read committed snapshot is per statement and the write lands at the commit: from the
        // `Read`'s submit through the whole locked section
        Race::LostUpdate => stmt_s + cpu_wait_s + app_mean_s + lock_wait_s + hold_s,
        // from the first statement's snapshot to the lock grant
        Race::Abort => pre_snapshot_s + lock_wait_s + hold_s,
    }
}

/// The stale fraction `q = 1 − e^(−m)`: at least one commit lands in the window (Poisson).
pub(crate) fn stale(m: f64) -> f64 {
    1.0 - libm::exp(-m)
}

/// The row's rate of change under lost updates: `net / (1 + commit_rate·window)`.
pub(crate) fn row_rate(net_rate: f64, commit_rate: f64, window_s: f64) -> f64 {
    net_rate / (1.0 + commit_rate * window_s)
}

/// The stale fraction this tick's own commits cause (`λ_c` of this tick): the root of
/// `q = stale(a · (min((1 − q)·out, stock) + (1 − q)·restores))`, with `out` the purchase lock
/// outflow (mass), `restores` the restore lock outflow, `stock` the row left and `a = w / dt`.
/// The right side falls as `q` rises, so the root is unique; a lagged `λ_c` instead flips `q`
/// between 0 and 1 on alternate ticks.
pub(crate) fn stale_in_tick(out: f64, stock: f64, a: f64, restores: f64) -> f64 {
    let commits = |q: f64| ((1.0 - q) * out).min(stock.max(0.0)) + (1.0 - q) * restores;
    if a * commits(0.0) <= 0.0 {
        return 0.0;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..48 {
        let mid = 0.5 * (lo + hi);
        if mid < stale(a * commits(mid)) {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// READ COMMITTED lost updates within a tick: how many of `out` decrements commit an order
/// while the row (`row` left) falls by `s / (1 + a·s)`, i.e. `row_rate` with `λ_c = s / dt`
/// and `a = w / dt`. Capped so the row stops at 0.
pub(crate) fn lost_update_orders(out: f64, row: f64, a: f64) -> f64 {
    let row = row.max(0.0);
    if out / (1.0 + a * out) <= row {
        out
    } else {
        // row < out / (1 + a·out) < 1 / a, so the denominator is positive
        row / (1.0 - a * row)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RC: Isolation = Isolation::ReadCommitted;
    const RR: Isolation = Isolation::RepeatableRead;

    #[test]
    fn row_rate_formula() {
        assert_eq!(row_rate(-100.0, 100.0, 0.01), -50.0);
        assert_eq!(row_rate(-100.0, 100.0, 0.0), -100.0);
    }

    #[test]
    fn stale_formula() {
        assert_eq!(stale(0.0), 0.0);
        assert_eq!(stale(1.0), 0.6321205588285577);
    }

    #[test]
    fn windows_by_strategy() {
        let cu = StockStrategy::ConditionalUpdate {};
        let sfu = StockStrategy::SelectForUpdate {};
        let naive = StockStrategy::NaiveRmw {};
        let w = |strategy, iso, pre, hold| {
            window_s(race(strategy, iso), 0.0003, 0.002, 0.0001, 0.003, pre, hold)
        };
        assert_eq!(w(&cu, RC, 0.001, 0.0), 0.0);
        assert_eq!(w(&sfu, RC, 0.001, 0.0), 0.0);
        // read to commit: both statements' share, app, lock wait and the locked section
        assert!((w(&naive, RC, 0.0, 0.0016) - 0.007).abs() < 1e-12);
        // snapshot at the UPDATE: the lock wait only
        assert!((w(&cu, RR, 0.0, 0.0) - 0.003).abs() < 1e-12);
        // optimistic (DSQL): the window runs to the commit, the hold adds
        assert!((w(&cu, RR, 0.001, 0.004) - 0.008).abs() < 1e-12);
    }

    #[test]
    fn stale_in_tick_is_its_own_cause() {
        assert_eq!(stale_in_tick(0.0, 500.0, 10.0, 0.0), 0.0);
        assert_eq!(stale_in_tick(1.0, 500.0, 0.0, 1.0), 0.0);
        assert_eq!(stale_in_tick(1.0, 0.0, 10.0, 0.0), 0.0);
        // restores commit with no stock left
        assert!(stale_in_tick(1.0, 0.0, 10.0, 0.5) > 0.0);
        for (out, stock, a, r) in [
            (0.6, 500.0, 25.0, 0.0),
            (0.6, 500.0, 0.5, 0.0),
            (2.0, 0.3, 4.0, 0.0),
            (2.0, 0.3, 4.0, 0.2),
        ] {
            let q = stale_in_tick(out, stock, a, r);
            let back = stale(a * (((1.0 - q) * out).min(stock) + (1.0 - q) * r));
            assert!(
                q > 0.0 && q < 1.0 && (q - back).abs() <= 1e-12,
                "{q} vs {back}"
            );
        }
    }

    #[test]
    fn lost_updates_stop_the_row_at_zero() {
        // ample stock: every decrement orders; the row falls by s / (1 + a·s)
        assert_eq!(lost_update_orders(2.0, 100.0, 0.5), 2.0);
        // 1 unit left: s / (1 + a·s) == 1, so s = 1 / (1 − a) = 2 orders of 3
        let s = lost_update_orders(3.0, 1.0, 0.5);
        assert!((s - 2.0).abs() <= 1e-12, "{s}");
        assert_eq!(lost_update_orders(3.0, 0.0, 0.5), 0.0);
        assert_eq!(lost_update_orders(3.0, 1.0, 0.0), 1.0);
    }

    #[test]
    fn races_by_strategy_and_isolation() {
        let opt = StockStrategy::Optimistic { max_retries: 5 };
        assert_eq!(race(&StockStrategy::NaiveRmw {}, RC), Race::LostUpdate);
        assert_eq!(race(&opt, RC), Race::Rerun);
        assert_eq!(race(&StockStrategy::ConditionalUpdate {}, RC), Race::None);
        assert_eq!(race(&StockStrategy::SelectForUpdate {}, RC), Race::None);
        for iso in [RR, Isolation::Serializable] {
            assert_eq!(race(&opt, iso), Race::Abort);
            assert_eq!(race(&StockStrategy::ConditionalUpdate {}, iso), Race::Abort);
        }
    }
}
