//! PD2: the six correctness checks (D11, D12) as one pure function over target-neutral run
//! facts. The model builds `CheckFacts` from its truth ledger (`truth::build_summary`); real
//! mode builds them from the database and the request ledger, so both judge with this code.

use std::collections::BTreeMap;

use failcraft_schema::{Check, CheckId, CheckStatus};
use serde::{Deserialize, Serialize};

/// Witnesses kept per check; the summary truncates every witness list to it.
pub const WITNESS_CAP: usize = 100;

/// Event ids stand in for events: no `Ev`, `Truth` or `FlashSale` here.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CheckFacts {
    /// By SKU index (scenario order).
    pub skus: Vec<SkuFacts>,
    /// Committed orders in order-id order; uncommitted and aborted orders are not facts.
    pub orders: Vec<OrderFacts>,
    /// Rank per buyer id.
    pub ranks: Vec<u32>,
    /// D14: owning identity per buyer id (`empty` means every buyer owns itself).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub owners: Vec<u32>,
    /// Oversold witnesses, `[read_A, read_B, write_A, write_B]` each, where A's lost write was a
    /// decrement.
    pub lost_updates: Vec<Vec<u64>>,
    pub undersold: Undersold,
    /// Capture event ids whose order does not exist (the model passes none).
    pub orphan_captures: Vec<u64>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SkuFacts {
    pub initial: u64,
    pub per_user_limit: Option<u32>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OrderFacts {
    pub buyer: u32,
    /// Idempotency key.
    pub key: u32,
    pub sku: u16,
    pub status: OrderState,
    pub needs_payment: bool,
    /// The `order_created` event id.
    pub created: u64,
    pub captures: u32,
    /// The first `payment_captured` event id.
    pub first_capture: Option<u64>,
    /// D15: refunds of its captures (absent in P2a facts).
    #[serde(default)]
    pub refunds: u32,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrderState {
    Pending,
    Confirmed,
    Cancelled,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Undersold {
    /// The model's count of false sold-outs, with `[read, rejected]` witnesses.
    Exact {
        count: u64,
        witnesses: Vec<Vec<u64>>,
    },
    /// Real mode's estimate: `warn` when > 0, never `fail`, no witnesses.
    Estimate(u64),
}

/// The six checks in `CheckId` order. Witness lists only appear on `fail` / `warn`, capped
/// at `WITNESS_CAP` each.
pub fn evaluate(f: &CheckFacts) -> Vec<Check> {
    use CheckStatus::{Fail, Warn};
    let confirmed = || {
        f.orders
            .iter()
            .filter(|o| o.status == OrderState::Confirmed)
    };

    let mut sold = vec![0u64; f.skus.len()];
    for o in confirmed() {
        if let Some(n) = sold.get_mut(usize::from(o.sku)) {
            *n += 1;
        }
    }
    let oversold: u64 = f
        .skus
        .iter()
        .zip(&sold)
        .map(|(s, &n)| n.saturating_sub(s.initial))
        .sum();

    let undersold = match &f.undersold {
        Undersold::Exact { count, witnesses } => verdict(
            CheckId::Undersold,
            *count as f64,
            *count > 0,
            Fail,
            witnesses.clone(),
        ),
        Undersold::Estimate(v) => Check {
            estimate: true,
            ..verdict(CheckId::Undersold, *v as f64, *v > 0, Warn, Vec::new())
        },
    };

    // Groups in order-id order of their first order.
    let mut slot: BTreeMap<u32, usize> = BTreeMap::new();
    let mut by_key: Vec<Vec<u64>> = Vec::new();
    for o in confirmed() {
        let i = *slot.entry(o.key).or_insert_with(|| {
            by_key.push(Vec::new());
            by_key.len() - 1
        });
        by_key[i].push(o.created);
    }
    let dupes: Vec<Vec<u64>> = by_key.into_iter().filter(|g| g.len() > 1).collect();
    let duplicates: usize = dupes.iter().map(|g| g.len() - 1).sum();

    let owner_of = |buyer: u32| f.owners.get(buyer as usize).copied().unwrap_or(buyer);
    let mut per_buyer: BTreeMap<(u32, u16), Vec<u64>> = BTreeMap::new();
    for o in confirmed() {
        per_buyer
            .entry((owner_of(o.buyer), o.sku))
            .or_default()
            .push(o.created);
    }
    let over_limit: Vec<Vec<u64>> = per_buyer
        .into_iter()
        .filter(|((_, sku), os)| {
            let limit = f.skus.get(usize::from(*sku)).and_then(|s| s.per_user_limit);
            limit.is_some_and(|l| os.len() > l as usize)
        })
        .map(|(_, os)| os)
        .collect();

    // Only settled orders are judged: a pending one may still capture or cancel. D15: refunds
    // settle captures, so the money kept is `captures - refunds` (refunds never exceed captures;
    // saturating keeps a confirmed order with nothing kept a mismatch).
    let mut mismatches: Vec<Vec<u64>> = Vec::new();
    for o in f.orders.iter().filter(|o| o.needs_payment) {
        let with_capture = || std::iter::once(o.created).chain(o.first_capture).collect();
        let kept = o.captures.saturating_sub(o.refunds);
        match o.status {
            OrderState::Cancelled if kept > 0 => mismatches.push(with_capture()),
            OrderState::Confirmed if kept == 0 => mismatches.push(vec![o.created]),
            OrderState::Confirmed | OrderState::Cancelled if kept > 1 => {
                mismatches.push(with_capture())
            }
            _ => {}
        }
    }
    mismatches.extend(f.orphan_captures.iter().map(|&c| vec![c]));

    // A winner holds at least one confirmed SKU-0 order; its first one is the witness.
    let mut winners: BTreeMap<u32, u64> = BTreeMap::new();
    for o in confirmed().filter(|o| o.sku == 0) {
        winners.entry(o.buyer).or_insert(o.created);
    }
    let rank = |b: u32| f.ranks.get(b as usize).copied().unwrap_or(u32::MAX);
    let cutoff = f.skus.first().map_or(0, |s| s.initial);
    let share = fairness(winners.keys().map(|&b| rank(b)), cutoff);
    let late = winners
        .iter()
        .filter(|&(&b, _)| u64::from(rank(b)) >= cutoff)
        .map(|(_, &created)| vec![created])
        .collect();

    vec![
        verdict(
            CheckId::Oversold,
            oversold as f64,
            oversold > 0,
            Fail,
            f.lost_updates.clone(),
        ),
        undersold,
        verdict(
            CheckId::DuplicateOrders,
            duplicates as f64,
            duplicates > 0,
            Fail,
            dupes,
        ),
        verdict(
            CheckId::PerUserLimit,
            over_limit.len() as f64,
            !over_limit.is_empty(),
            Fail,
            over_limit,
        ),
        verdict(
            CheckId::PaymentOrderMatch,
            mismatches.len() as f64,
            !mismatches.is_empty(),
            Fail,
            mismatches,
        ),
        // D11: fairness never fails
        verdict(CheckId::Fairness, share, share < 0.90, Warn, late),
    ]
}

/// Share of winners whose rank is below `stock`; 1.0 when nobody won.
pub fn fairness(winner_ranks: impl Iterator<Item = u32>, stock: u64) -> f64 {
    let (mut winners, mut early) = (0u64, 0u64);
    for r in winner_ranks {
        winners += 1;
        if u64::from(r) < stock {
            early += 1;
        }
    }
    if winners == 0 {
        1.0
    } else {
        early as f64 / winners as f64
    }
}

/// `flagged` gives `status` with the witnesses capped; otherwise `pass` without witnesses.
fn verdict(
    id: CheckId,
    value: f64,
    flagged: bool,
    status: CheckStatus,
    mut witnesses: Vec<Vec<u64>>,
) -> Check {
    if flagged {
        witnesses.truncate(WITNESS_CAP);
    } else {
        witnesses.clear();
    }
    Check {
        id,
        status: if flagged { status } else { CheckStatus::Pass },
        value,
        witnesses,
        estimate: false,
        uncertainty: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fairness_share() {
        assert_eq!(fairness([0, 1, 2, 3].into_iter(), 4), 1.0);
        assert_eq!(fairness([0, 1, 5, 9].into_iter(), 2), 0.5);
        assert_eq!(fairness(std::iter::empty(), 0), 1.0);
    }
}
