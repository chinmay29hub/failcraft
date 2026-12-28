//! Native Flow stories for the original four preset designs.

mod common;

use common::{FlowRun, flow_request, preset, run_flow, scenario_file, set};
use failcraft_schema::{Check, CheckId, CheckStatus, FlashSaleSummary};
use serde_json::{Value, json};

fn run_preset(id: &str, patch: &[(&str, Value)]) -> (FlowRun, FlashSaleSummary) {
    let mut design = preset(id);
    for (path, value) in patch {
        set(&mut design, path, value.clone());
    }
    let request = flow_request(design, scenario_file("alibaba-2012-mini"), 60_000);
    let run = run_flow(&request);
    assert!(!run.summary.truncated, "{id} truncated");
    let summary = serde_json::from_value(run.summary.sim_summary.clone())
        .expect("sim_summary is a FlashSaleSummary");
    (run, summary)
}

fn oversold(summary: &FlashSaleSummary) -> &Check {
    summary
        .checks
        .iter()
        .find(|check| check.id == CheckId::Oversold)
        .expect("oversold estimate")
}

#[test]
fn flow_p1_naive_oversells() {
    let (_, summary) = run_preset("01-naive-rmw", &[]);
    let check = oversold(&summary);
    assert_eq!(check.status, CheckStatus::Fail);
    assert!(check.value > 0.0, "oversold estimate {check:?}");
    let interval = check.uncertainty.expect("oversold estimate interval");
    assert!(interval.lo >= 1.0, "oversold interval {interval:?}");
}

#[test]
fn flow_p2_correct_but_slower_than_p4() {
    let (_, p2) = run_preset("02-select-for-update", &[]);
    let (_, p4) = run_preset("04-conditional-update", &[]);
    assert_eq!(oversold(&p2).value, 0.0);
    assert_eq!(oversold(&p4).value, 0.0);
    assert!(
        p2.latency.p99_ns > p4.latency.p99_ns,
        "select-for-update p99 {} ns, conditional update p99 {} ns",
        p2.latency.p99_ns,
        p4.latency.p99_ns,
    );
}

#[test]
fn flow_p3_correct_with_retries() {
    let (run, summary) = run_preset("03-optimistic-retry", &[]);
    assert_eq!(oversold(&summary).value, 0.0);
    assert!(run.counters[r#"retries_total{box="checkout"}"#] > 0);
}

#[test]
fn flow_p4_all_pass() {
    let (_, summary) = run_preset("04-conditional-update", &[]);
    for check in summary.checks {
        assert!(
            check.status == CheckStatus::Pass
                || (check.id == CheckId::Fairness && check.status == CheckStatus::Warn),
            "{check:?}"
        );
    }
}

#[test]
fn flow_p1_rr_aborts() {
    let (run, summary) = run_preset(
        "01-naive-rmw",
        &[("/boxes/3/isolation", json!("repeatable_read"))],
    );
    assert_eq!(oversold(&summary).status, CheckStatus::Pass);
    assert!(run.counters[r#"errors_total{box="checkout",code="40001"}"#] > 0);
}

#[test]
fn flow_autoscaling_never_creates_orders_beyond_the_buyers() {
    // Per-replica queues must keep their mass when the HPA changes the replica count.
    let request = flow_request(
        preset("11-k8s-hpa-spike"),
        scenario_file("k8s-flash-spike"),
        90_000,
    );
    let run = run_flow(&request);
    let confirmed = run.counters[r#"orders_confirmed_total{sku="sku-0"}"#];
    assert!(confirmed <= 72_600, "{confirmed} orders for 72,600 buyers");
}
