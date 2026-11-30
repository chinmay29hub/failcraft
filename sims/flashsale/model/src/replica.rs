//! D11: async read replicas of an SQL store. Every committed stock-row change reaches each
//! replica after a lag sample (`box/{store}/replica/{r}`), in commit order.

use failcraft_engine_core::{Ctx, SampleNs, SimTime, Xoshiro256PlusPlus};
use failcraft_schema::Replication;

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
            streams,
            rr: 0,
        }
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
        let Replication::Async { lag, .. } = self.topo.stores[s].cfg.replication() else {
            return;
        };
        let gauge = self.hd().stores[s]
            .replica_lag
            .expect("replicated stores register replica_lag_ns");
        let (now, value) = (ctx.now().as_ns(), self.db.stock.rows[row as usize].value);
        let sku = self.db.stock.sku_of(row);
        let reps = self.read_replicas[s]
            .as_mut()
            .expect("replicated stores have replicas");
        for r in 0..reps.copies.len() {
            let delay = lag.sample_ns(&mut reps.streams[r]);
            let last = reps.last_apply_ns[r];
            let at = now.saturating_add(delay).max(last);
            reps.last_apply_ns[r] = at;
            if r == 0 {
                ctx.metrics.set_gauge(gauge, (at - now) as f64);
            }
            if at == now && last < now {
                reps.apply(r, row, sku, value); // every earlier apply has landed
            } else {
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
            reps.apply(replica, row, sku, value);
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
}
