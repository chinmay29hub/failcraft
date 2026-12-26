//! D11: async read replicas of an SQL store. Every committed stock-row change reaches each
//! replica after a lag sample (`box/{store}/replica/{r}`), in commit order.

use failcraft_engine_core::{Ctx, SampleNs, SimTime, Xoshiro256PlusPlus};

use crate::model::{Event, FlashSale};
use crate::stock::StockTable;

pub(crate) struct Replicas {
    /// Per replica, per stock row: the applied value.
    copies: Vec<Vec<i64>>,
    /// Per replica, per SKU: the sum of its rows in `copies`, kept on every apply.
    sums: Vec<Vec<i64>>,
    /// Per replica: when its latest apply happens (or happened).
    last_apply_ns: Vec<u64>,
    /// Per replica: `box/{store}/replica/{r}`, the lag samples.
    streams: Vec<Xoshiro256PlusPlus>,
    /// The `stock_check` round robin over the replicas.
    rr: u32,
    /// Per replica: applies scheduled and not yet landed.
    pending: Vec<u32>,
    /// Per replica, per SKU: `pending` split by the SKU of the row each apply writes.
    pending_sku: Vec<Vec<u32>>,
    /// Per replica: how many of the next landing applies a failover made stale.
    stale: Vec<u32>,
}

impl Replicas {
    /// Every replica starts as a copy of the primary's stock rows.
    pub(crate) fn new(stock: &StockTable, streams: Vec<Xoshiro256PlusPlus>) -> Replicas {
        let rows: Vec<i64> = stock.rows.iter().map(|r| r.value).collect();
        let skus = stock.truth.len();
        let sums: Vec<i64> = (0..skus).map(|k| stock.row_sum(k)).collect();
        Replicas {
            copies: vec![rows; streams.len()],
            sums: vec![sums; streams.len()],
            last_apply_ns: vec![0; streams.len()],
            pending: vec![0; streams.len()],
            pending_sku: vec![vec![0; skus]; streams.len()],
            stale: vec![0; streams.len()],
            streams,
            rr: 0,
        }
    }

    /// A failover promotes replica 0: every replica becomes a copy of it, the applies still
    /// pending go stale. Returns replica 0's rows and, per SKU, the writes it had not applied (lost).
    // shortcut: a zero-lag apply queued for this very ns counts as lost; fine, lag 0 is a sync stand-in.
    fn fail_over(&mut self) -> (Vec<i64>, Vec<u64>) {
        let (rows, sums) = (self.copies[0].clone(), self.sums[0].clone());
        let lost = self.pending_sku[0].iter().map(|&n| u64::from(n)).collect();
        for r in 0..self.copies.len() {
            self.copies[r].clone_from(&rows);
            self.sums[r].clone_from(&sums);
            self.stale[r] = self.pending[r];
        }
        (rows, lost)
    }

    /// The next replica (round robin) answers its value of `sku`.
    pub(crate) fn read(&mut self, sku: usize) -> i64 {
        let r = self.rr as usize % self.copies.len();
        self.rr = self.rr.wrapping_add(1);
        self.sums[r][sku]
    }

    /// Replica `r` applies `value` to stock row `row` of SKU `sku`, keeping the SKU's sum.
    fn apply(&mut self, r: usize, row: u32, sku: usize, value: i64) {
        let copy = &mut self.copies[r][row as usize];
        self.sums[r][sku] += value - *copy;
        *copy = value;
    }
}

impl FlashSale {
    /// Replica `replica` of store `store`'s value of `sku`: the sum over the SKU's rows.
    pub fn replica_value(&self, store: usize, replica: usize, sku: usize) -> i64 {
        self.read_replicas[store]
            .as_ref()
            .map_or(0, |r| r.sums[replica][sku])
    }

    /// Stock row `row` of store `s` committed a change: each replica applies its new value at
    /// `max(now + lag, previous apply)`, so applies stay in order. A zero-lag apply with none
    /// pending lands at once (ruling P2b-7). Replica 0's delay is the `replica_lag_ns` gauge.
    pub(crate) fn replicate_row(&mut self, ctx: &mut Ctx<Event>, s: usize, row: u32) {
        let repl = self.topo.stores[s].cfg.replication();
        let Some((_, lag)) = repl.parts() else {
            return;
        };
        let sync = repl.is_sync();
        let gauge = self.hd().stores[s]
            .replica_lag
            .expect("replicated stores register replica_lag_ns");
        let (now, value) = (ctx.now().as_ns(), self.db.stock.rows[row as usize].value);
        let sku = self.db.stock.sku_of(row);
        let reps = self.read_replicas[s]
            .as_mut()
            .expect("replicated stores have replicas");
        for r in 0..reps.copies.len() {
            // sync: the commit already waited for the ack, so the replica holds the write at once
            let delay = if sync {
                0
            } else {
                lag.sample_ns(&mut reps.streams[r])
            };
            let last = reps.last_apply_ns[r];
            let at = now.saturating_add(delay).max(last);
            reps.last_apply_ns[r] = at;
            if r == 0 {
                ctx.metrics.set_gauge(gauge, (at - now) as f64);
            }
            if at == now && last < now {
                reps.apply(r, row, sku, value); // every earlier apply has landed
            } else {
                reps.pending[r] += 1;
                reps.pending_sku[r][sku] += 1;
                let (store, replica) = (s as u16, r as u16);
                ctx.schedule_at(
                    SimTime(at),
                    Event::ReplicaApply {
                        store,
                        replica,
                        row,
                        value,
                    },
                );
            }
        }
    }

    pub(crate) fn replica_apply(&mut self, s: usize, replica: usize, row: u32, value: i64) {
        let sku = self.db.stock.sku_of(row);
        if let Some(reps) = self.read_replicas[s].as_mut() {
            reps.pending[replica] -= 1;
            reps.pending_sku[replica][sku] -= 1;
            if reps.stale[replica] > 0 {
                reps.stale[replica] -= 1; // queued before a failover: the promoted copy wins
            } else {
                reps.apply(replica, row, sku, value);
            }
        }
    }

    /// A Postgres failover promotes replica 0. Async: the stock rows revert to what it had
    /// applied, every acked write after that is lost (lost updates, `Failover` event). Sync
    /// replicas already hold every acked write, so nothing is lost.
    pub(crate) fn pg_promote(&mut self, ctx: &mut Ctx<Event>, s: usize) {
        if self.topo.stores[s].cfg.replication().is_sync() {
            return;
        }
        let reps = self.read_replicas[s]
            .as_mut()
            .expect("failover validation requires replicas");
        let (rows, lost_by_sku) = reps.fail_over();
        self.db.stock.set_rows(&rows);
        for (t, &n) in self.db.stock.truth.iter_mut().zip(&lost_by_sku) {
            t.lost_updates += n;
        }
        let lost: u64 = lost_by_sku.iter().sum();
        if let Some(c) = self.hd().stores[s].lost_writes {
            ctx.metrics.inc(c, lost);
        }
        let now = ctx.now().as_ns();
        let kind = crate::entities::EvKind::Failover {
            lost: u32::try_from(lost).unwrap_or(u32::MAX),
        };
        let b = self.topo.stores[s].box_ix as u16;
        self.truth
            .emit(now, b, crate::entities::NONE, crate::entities::NONE, kind);
        for sku in 0..self.scenario.skus.len() {
            self.sku_gauges(ctx, sku);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stock::{Layout, StockTable};
    use failcraft_engine_core::RngStreams;
    use failcraft_schema::{Ident, Sku};

    /// The O(1) per-SKU sums track the sum of every replica's copies (row per unit).
    #[test]
    fn replica_sums_equal_the_sum_of_the_copies() {
        let sku = |id: &str, stock| Sku {
            id: Ident::try_from(id).unwrap(),
            stock,
            per_user_limit: None,
        };
        let stock = StockTable::new(&[sku("a", 3), sku("b", 2)], Layout::Units, 0);
        let streams = RngStreams::new(1);
        let mut reps = Replicas::new(&stock, vec![streams.stream("r0"), streams.stream("r1")]);
        for (r, row, value) in [(0, 0, 0), (0, 1, 0), (1, 4, 0), (0, 0, 1), (1, 3, 0)] {
            reps.apply(r, row, stock.sku_of(row), value);
        }
        for r in 0..2 {
            for k in 0..2 {
                let rows = stock.rows_of(k);
                let copies: i64 = reps.copies[r][rows.start as usize..rows.end as usize]
                    .iter()
                    .sum();
                assert_eq!(reps.sums[r][k], copies);
            }
        }
        assert_eq!((reps.sums[0][0], reps.sums[1][1]), (2, 0));
        assert_eq!((reps.read(0), reps.read(0)), (2, 3)); // round robin: replica 0, then 1
    }

    /// A failover's lost writes are counted by the SKU of the row each pending apply writes.
    #[test]
    fn failover_loses_pending_writes_per_sku() {
        let sku = |id: &str| Sku {
            id: Ident::try_from(id).unwrap(),
            stock: 3,
            per_user_limit: None,
        };
        let stock = StockTable::new(&[sku("a"), sku("b")], Layout::Units, 0);
        let streams = RngStreams::new(1);
        let mut reps = Replicas::new(&stock, vec![streams.stream("r0")]);
        for row in [0, 4, 5] {
            reps.pending[0] += 1;
            reps.pending_sku[0][stock.sku_of(row)] += 1;
        }
        assert_eq!(reps.fail_over().1, vec![1, 2]);
    }
}
