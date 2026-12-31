//! The flow engine's checks (F11): settled-state values with a 90% interval, never witnesses.

use failcraft_engine_flow::estimate::{Estimate, count_estimate, count_status, share_estimate};
use failcraft_schema::{
    Check, CheckId, CheckStatus, FlashSaleSummary, HistSummary, Ident, SkuOutcome, Uncertainty,
};
use hdrhistogram::Histogram;

use super::FlowFacts;

/// Relative interval widening per count check, in `CheckId` order without fairness. They equal
/// the matching xval tolerances (Task 9).
pub const CHECK_REL: [(CheckId, f64); 5] = [
    (CheckId::Oversold, 0.30),
    (CheckId::Undersold, 0.50),
    (CheckId::DuplicateOrders, 0.30),
    (CheckId::PerUserLimit, 0.30),
    (CheckId::PaymentOrderMatch, 0.30),
];
/// Absolute interval widening of the fairness share.
pub const FAIRNESS_ABS: f64 = 0.05;

fn check(id: CheckId, status: CheckStatus, e: Estimate) -> Check {
    Check {
        id,
        status,
        value: e.mean,
        witnesses: Vec::new(),
        estimate: true,
        uncertainty: Some(Uncertainty { lo: e.lo, hi: e.hi }),
    }
}

/// The flow run's summary for SKU 0: `winners` is `(ok, early ok)` mass, `latency` the run-level
/// client latency histogram.
pub(crate) fn summary(
    f: &FlowFacts,
    winners: (f64, f64),
    latency: &Histogram<u64>,
    sku: &Ident,
) -> FlashSaleSummary {
    // a sold-out run's confirmed mass can sum past the stock by float dust (~1e-11): not a unit
    let over = f.confirmed - f.initial as f64;
    let counts = [
        if over < 1e-6 { 0.0 } else { over },
        f.false_sold_out,
        f.duplicates,
        f.over_limit,
        f.late_captures,
    ];
    let mut checks: Vec<Check> = CHECK_REL
        .iter()
        .zip(counts)
        .map(|(&(id, rel), mu)| {
            let e = count_estimate(mu, rel);
            check(id, count_status(&e), e)
        })
        .collect();
    let (ok, early) = winners;
    let p = if ok < 1e-9 {
        1.0
    } else {
        (early / ok).clamp(0.0, 1.0)
    };
    let status = if p < 0.90 {
        CheckStatus::Warn
    } else {
        CheckStatus::Pass
    };
    checks.push(check(
        CheckId::Fairness,
        status,
        share_estimate(p, ok, FAIRNESS_ABS),
    ));
    FlashSaleSummary {
        checks,
        witness_events: Vec::new(),
        skus: vec![SkuOutcome {
            id: sku.clone(),
            initial: f.initial,
            confirmed: f.confirmed.round() as u64,
            true_remaining: f.truth.round() as i64,
            row_value: f.row.round() as i64,
            cache_value: f.cache_value.map(|v| v.round() as i64),
        }],
        latency: HistSummary {
            count: latency.len(),
            p50_ns: latency.value_at_quantile(0.50),
            p95_ns: latency.value_at_quantile(0.95),
            p99_ns: latency.value_at_quantile(0.99),
            max_ns: latency.max(),
        },
        k8s: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_shapes_estimates() {
        let f = FlowFacts {
            initial: 500,
            confirmed: 600.0,
            ..FlowFacts::default()
        };
        let h = Histogram::<u64>::new_with_bounds(1, 1_000, 3).unwrap();
        let s = summary(&f, (0.0, 0.0), &h, &Ident::try_from("sku-0").unwrap());
        let ids: Vec<CheckId> = s.checks.iter().map(|c| c.id).collect();
        assert_eq!(
            ids,
            [
                CheckId::Oversold,
                CheckId::Undersold,
                CheckId::DuplicateOrders,
                CheckId::PerUserLimit,
                CheckId::PaymentOrderMatch,
                CheckId::Fairness
            ]
        );
        let c = &s.checks[0];
        let e = count_estimate(100.0, 0.3);
        assert_eq!(
            (c.value, c.estimate, c.status),
            (100.0, true, CheckStatus::Fail)
        );
        assert_eq!(c.uncertainty, Some(Uncertainty { lo: e.lo, hi: e.hi }));
        assert!(c.witnesses.is_empty());
        // no winners: fairness is 1.0 with a point interval
        let fair = &s.checks[5];
        assert_eq!(fair.value, 1.0);
        assert_eq!(fair.uncertainty, Some(Uncertainty { lo: 1.0, hi: 1.0 }));
        assert_eq!(
            s.checks[1].uncertainty,
            Some(Uncertainty { lo: 0.0, hi: 0.0 })
        );
    }

    #[test]
    fn fairness_warns_below_ninety_percent() {
        let h = Histogram::<u64>::new_with_bounds(1, 1_000, 3).unwrap();
        let sku = Ident::try_from("sku-0").unwrap();
        let s = summary(&FlowFacts::default(), (1_000.0, 800.0), &h, &sku);
        assert_eq!(s.checks[5].status, CheckStatus::Warn);
        assert_eq!(s.checks[5].value, 0.8);
    }
}
