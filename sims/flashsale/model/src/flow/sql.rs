//! Store-specific rules for the Flow transaction and lock stations.

use failcraft_engine_flow::station::{Station, Wait};
use failcraft_schema::{Isolation, StockStrategy};

use super::race::{self, Race};
use crate::sql::{LOCK_MAX_DEPTH, rules};
use crate::validate::StoreCfg;

pub(super) fn race_for(cfg: &StoreCfg) -> Race {
    let rules = rules(cfg);
    if matches!(cfg.strategy(), StockStrategy::GroupCommit { .. }) {
        // The writer decides each batch under the row lock, using the current stock.
        Race::None
    } else if rules.shared_plain_reads {
        // The single row station holds serializable MySQL reads through commit.
        Race::None
    } else if rules.rr_conflict_aborts {
        race::race(cfg.strategy(), cfg.isolation())
    } else {
        // InnoDB locking statements see the current row, even under REPEATABLE READ.
        race::race(cfg.strategy(), Isolation::ReadCommitted)
    }
}

/// F15 removes the share above InnoDB's search depth after service and timeout.
pub(super) fn trim_deadlocks(lock: &mut Station, wait: &mut Wait) -> f64 {
    let limit = LOCK_MAX_DEPTH as f64;
    let deadlocks = (lock.backlog - limit).max(0.0);
    if deadlocks > 0.0 {
        wait.fluid_s *= limit / lock.backlog;
        lock.backlog = limit;
    }
    deadlocks
}

pub(super) struct GroupCommit {
    pub max_batch: f64,
    pub max_wait_s: f64,
}

impl GroupCommit {
    /// Approximate the next batch from the members already waiting and those
    /// arriving during the collection window. With sustained inflow, some
    /// work also accumulates while the previous batch holds the writer.
    pub(super) fn batch(&self, queued: f64, rate: f64, writer_s: f64) -> (f64, f64) {
        let ready = (1.0 + queued.max(rate * writer_s)).min(self.max_batch);
        let window_s = if ready >= self.max_batch {
            0.0
        } else if rate > 0.0 {
            self.max_wait_s.min((self.max_batch - ready) / rate)
        } else {
            self.max_wait_s
        };
        ((ready + rate * window_s).min(self.max_batch), window_s)
    }
}
