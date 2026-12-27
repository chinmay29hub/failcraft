mod common;

use common::{FlowRun, giant_request, run_flow};
use failcraft_schema::{Check, CheckId, CheckStatus, FlashSaleSummary};

fn oversold(run: &FlowRun) -> Check {
    let summary: FlashSaleSummary = serde_json::from_value(run.summary.sim_summary.clone())
        .expect("sim_summary is a FlashSaleSummary");
    summary
        .checks
        .into_iter()
        .find(|check| check.id == CheckId::Oversold)
        .expect("oversold estimate")
}

#[test]
fn double11_peak_is_capped_by_the_hot_row() {
    let run = run_flow(&giant_request("double11-peak"));
    let confirmed = run.counters[r#"orders_confirmed_total{sku="sku-0"}"#];
    assert!((1..1_000_000).contains(&confirmed), "{confirmed} confirmed");
    assert_eq!(oversold(&run).status, CheckStatus::Pass);
    assert!(run.counters[r#"requests_total{box="buyers",outcome="timeout"}"#] > 0);
    assert_eq!(run.summary.events_processed, 180_000);
    assert!(!run.summary.truncated);
}

#[test]
fn double11_2012_oversells_massively() {
    let run = run_flow(&giant_request("double11-2012"));
    let check = oversold(&run);
    assert_eq!(check.status, CheckStatus::Fail);
    let interval = check.uncertainty.expect("oversold estimate interval");
    assert!(interval.lo >= 1000.0, "estimated interval {interval:?}");
    assert!(!run.summary.truncated);
}

#[test]
fn double11_waves_storms_in_each_wave() {
    let run = run_flow(&giant_request("double11-waves"));
    let retries = r#"retries_total{box="checkout"}"#;
    for window in [0..120, 300..420, 600..720] {
        assert!(
            run.buckets.iter().any(|bucket| {
                window.contains(&(bucket.start_ns / 1_000_000_000))
                    && bucket.counters.get(retries).is_some_and(|&count| count > 0)
            }),
            "no checkout retries in wave {window:?}"
        );
    }
    assert_eq!(oversold(&run).status, CheckStatus::Pass);
    assert!(!run.summary.truncated);
}
