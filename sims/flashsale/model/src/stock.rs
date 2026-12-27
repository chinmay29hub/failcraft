//! The stock table: every SKU's rows in one of the layouts, their row locks and the truth.

use std::ops::Range;

use failcraft_schema::Sku;

use crate::entities::Ev;
use crate::locks::{Applied, Row, RowLock, apply_write};

/// How a SKU's stock spreads over rows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// One row holding the whole stock.
    Single,
    /// One row per unit, each holding 1.
    Units,
    /// `n` rows; the stock splits evenly, the first rows take the remainder.
    Buckets(u32),
}

/// D5: a unit row's status. Its `value` is 1 when free, else 0.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum UnitStatus {
    Free,
    Reserved,
    Sold,
}

pub(crate) struct SkuTruth {
    pub true_remaining: i64,
    pub orders_created: u64,
    pub confirmed: u64,
    pub lost_updates: u64,
}

/// Every SKU's rows, back to back in SKU order, with one lock per row.
pub(crate) struct StockTable {
    pub layout: Layout,
    pub rows: Vec<Row>,
    pub locks: Vec<RowLock>,
    sku_first: Vec<u32>,
    sku_len: Vec<u32>,
    /// Every SKU's row sum, kept as rows are written.
    sums: Vec<i64>,
    /// `Units` only (else empty): every unit's status.
    units: Vec<UnitStatus>,
    /// `Units` only: per SKU, no unit below this row is free.
    free_from: Vec<u32>,
    pub truth: Vec<SkuTruth>,
}

impl StockTable {
    /// Row 0's lock reserves `lock_waiters` (P2a's hot row); every other lock grows on demand.
    pub fn new(skus: &[Sku], layout: Layout, lock_waiters: usize) -> Self {
        let (mut rows, mut sku_first, mut sku_len) = (Vec::new(), Vec::new(), Vec::new());
        for s in skus {
            // validation caps stock at 2^53 - 1 (row per unit at 10^6), so it fits an i64
            let stock = s.stock as i64;
            let values: Vec<i64> = match layout {
                Layout::Single => vec![stock],
                // an empty SKU keeps one never-free row, so every SKU owns a row
                Layout::Units => vec![i64::from(stock > 0); stock.max(1) as usize],
                Layout::Buckets(n) => {
                    let n = i64::from(n.max(1));
                    (0..n)
                        .map(|i| stock / n + i64::from(i < stock % n))
                        .collect()
                }
            };
            sku_first.push(rows.len() as u32);
            sku_len.push(values.len() as u32);
            rows.extend(values.into_iter().map(|value| Row {
                value,
                version: 0,
                last_commit_seq: 0,
                last_read: None,
                last_write: None,
                max_token: 0,
            }));
        }
        let sums = skus.iter().map(|s| s.stock as i64).collect();
        let units = if layout == Layout::Units {
            rows.iter()
                .map(|r| match r.value {
                    1 => UnitStatus::Free,
                    _ => UnitStatus::Reserved,
                })
                .collect()
        } else {
            Vec::new()
        };
        let free_from = sku_first.clone();
        let locks = (0..rows.len())
            .map(|i| RowLock::new(if i == 0 { lock_waiters } else { 0 }))
            .collect();
        let truth = skus
            .iter()
            .map(|s| SkuTruth {
                true_remaining: s.stock as i64,
                orders_created: 0,
                confirmed: 0,
                lost_updates: 0,
            })
            .collect();
        StockTable {
            layout,
            rows,
            locks,
            sku_first,
            sku_len,
            sums,
            units,
            free_from,
            truth,
        }
    }

    pub fn rows_of(&self, sku: usize) -> Range<u32> {
        self.sku_first[sku]..self.sku_first[sku] + self.sku_len[sku]
    }

    /// The SKU owning `row`: the last SKU starting at or before it (empty SKUs share a start).
    pub fn sku_of(&self, row: u32) -> usize {
        self.sku_first.partition_point(|&f| f <= row) - 1
    }

    /// A purchase committed an order for one unit.
    pub fn claim(&mut self, sku: usize) {
        let t = &mut self.truth[sku];
        t.true_remaining -= 1;
        t.orders_created += 1;
    }

    /// A cancelled order gave its unit back.
    pub fn release(&mut self, sku: usize) {
        self.truth[sku].true_remaining += 1;
    }

    pub fn row_sum(&self, sku: usize) -> i64 {
        self.sums[sku]
    }

    /// Commits a write to `row` (see `apply_write`), keeping its SKU's row sum.
    pub fn apply(
        &mut self,
        row: u32,
        value: i64,
        read_version: u64,
        commit_seq: u64,
        read_ev: Option<Ev>,
        write_ev: Option<Ev>,
    ) -> Applied {
        let sku = self.sku_of(row);
        let r = &mut self.rows[row as usize];
        self.sums[sku] += value - r.value;
        apply_write(r, value, read_version, commit_seq, read_ev, write_ev)
    }

    /// Replaces every row's value (a healed partition's winning copy), keeping the row sums.
    pub fn set_rows(&mut self, values: &[i64]) {
        for (row, &v) in values.iter().enumerate() {
            let sku = self.sku_of(row as u32);
            let r = &mut self.rows[row];
            self.sums[sku] += v - r.value;
            r.value = v;
            r.version += 1;
        }
        if self.layout == Layout::Units {
            for (row, &v) in values.iter().enumerate() {
                match self.units[row] {
                    s if v == 1 && s != UnitStatus::Free => {
                        self.set_unit(row as u32, UnitStatus::Free)
                    }
                    UnitStatus::Free if v == 0 => self.set_unit(row as u32, UnitStatus::Reserved),
                    _ => {}
                }
            }
        }
    }

    #[cfg(test)]
    pub fn unit_status(&self, row: u32) -> UnitStatus {
        self.units[row as usize]
    }

    /// D5: a committed status change of unit `row`; the caller already wrote its value.
    pub fn set_unit(&mut self, row: u32, status: UnitStatus) {
        self.units[row as usize] = status;
        let sku = self.sku_of(row);
        let end = self.rows_of(sku).end;
        let from = &mut self.free_from[sku];
        if status == UnitStatus::Free {
            *from = (*from).min(row);
        } else {
            while *from < end && self.units[*from as usize] != UnitStatus::Free {
                *from += 1;
            }
        }
    }

    /// D5: the SKU's rows from its lowest possibly free unit on.
    // shortcut: claims take the lowest free unit, so a scan from here passes only units
    // locked or claimed since the lowest free one; a free-unit index if huge stocks churn.
    pub fn units_from(&self, sku: usize) -> Range<u32> {
        self.free_from[sku]..self.rows_of(sku).end
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use failcraft_schema::Ident;

    fn sku(id: &str, stock: u64) -> Sku {
        Sku {
            id: Ident::try_from(id).unwrap(),
            stock,
            per_user_limit: None,
        }
    }

    #[test]
    fn layouts_map_rows_to_skus() {
        let skus = [sku("a", 10), sku("b", 3)];
        let t = StockTable::new(&skus, Layout::Buckets(4), 0);
        assert_eq!((t.rows_of(0), t.rows_of(1)), (0..4, 4..8));
        assert_eq!(
            t.rows[0..4].iter().map(|r| r.value).collect::<Vec<_>>(),
            [3, 3, 2, 2]
        );
        assert_eq!(
            t.rows[4..8].iter().map(|r| r.value).collect::<Vec<_>>(),
            [1, 1, 1, 0]
        );
        assert_eq!((t.sku_of(5), t.row_sum(0)), (1, 10));
        let u = StockTable::new(&skus, Layout::Units, 0);
        assert_eq!((u.rows_of(1), u.rows[12].value), (10..13, 1));
    }

    #[test]
    fn units_track_status_sum_and_lowest_free() {
        let mut u = StockTable::new(&[sku("a", 3), sku("b", 2)], Layout::Units, 0);
        for (row, value, status) in [
            (0, 0, UnitStatus::Reserved),
            (1, 0, UnitStatus::Reserved),
            (0, 0, UnitStatus::Sold),
        ] {
            u.apply(row, value, u.rows[row as usize].version, 1, None, None);
            u.set_unit(row, status);
        }
        assert_eq!((u.row_sum(0), u.row_sum(1)), (1, 2));
        assert_eq!(
            (u.unit_status(0), u.unit_status(2)),
            (UnitStatus::Sold, UnitStatus::Free)
        );
        assert_eq!((u.units_from(0), u.units_from(1)), (2..3, 3..5));
        u.apply(1, 1, u.rows[1].version, 2, None, None);
        u.set_unit(1, UnitStatus::Free);
        assert_eq!((u.row_sum(0), u.units_from(0)), (2, 1..3));
    }
}
