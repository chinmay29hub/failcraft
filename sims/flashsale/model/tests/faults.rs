mod common;

use common::{counter, edge_design, go, preset, push_box, push_link, scenario_file, summary};
use failcraft_schema::{CheckId, CheckStatus};
use serde_json::{Value, json};

fn fault_scenario(faults: Vec<Value>) -> Value {
    let mut s = scenario_file("alibaba-2012-mini");
    s["faults"] = json!(faults);
    s
}

fn check(r: &common::Run, id: CheckId) -> CheckStatus {
    summary(r)
        .checks
        .into_iter()
        .find(|c| c.id == id)
        .unwrap()
        .status
}

fn sum_bucket_counter(r: &common::Run, key: &str, start_min_ms: u64, start_max_ms: u64) -> u64 {
    let min_ns = start_min_ms * 1_000_000;
    let max_ns = start_max_ms * 1_000_000;
    r.buckets
        .iter()
        .filter(|b| b.start_ns >= min_ns && b.start_ns <= max_ns)
        .map(|b| b.counters.get(key).copied().unwrap_or(0))
        .sum()
}

#[test]
fn store_pause_stalls_then_recovers() {
    let d = preset("04-conditional-update");
    let s = fault_scenario(vec![json!({
        "at_ms": 1000,
        "target": "stock_store",
        "kind": {"kind": "pause", "duration_ms": 6000}
    })]);
    let r = go(d, s, 60_000);
    assert_eq!(
        sum_bucket_counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#, 1100, 6900),
        0
    );
    assert!(counter(&r, r#"errors_total{box="checkout",code="timeout"}"#) > 0);
    assert!(sum_bucket_counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#, 7000, 60_000) > 0);
    assert_eq!(check(&r, CheckId::Oversold), CheckStatus::Pass);
}

#[test]
fn kill_releases_locks_and_store_recovers() {
    let mut d = preset("02-select-for-update");
    d["boxes"][3]["stmt_time"] = json!({"kind": "constant", "ns": 10_000_000});
    let s = fault_scenario(vec![json!({
        "at_ms": 500,
        "target": "stock_store",
        "kind": {"kind": "kill", "duration_ms": 500}
    })]);
    let r = go(d, s, 60_000);
    let o = r.engine.model().outcome_counts();
    assert!(o.connection_lost > 0);
    assert!(o.unavailable > 0);
    assert!(sum_bucket_counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#, 1100, 60_000) > 0);
    assert_eq!(r.engine.model().db_locks_held(), 0);
    assert!(!r.summary.truncated);
    assert_eq!(check(&r, CheckId::Oversold), CheckStatus::Pass);
}

#[test]
fn restart_aborts_in_flight_only() {
    let mut d = preset("02-select-for-update");
    d["boxes"][3]["stmt_time"] = json!({"kind": "constant", "ns": 10_000_000});
    let s = fault_scenario(vec![json!({
        "at_ms": 500,
        "target": "stock_store",
        "kind": {"kind": "restart"}
    })]);
    let r = go(d, s, 60_000);
    let o = r.engine.model().outcome_counts();
    assert!(o.connection_lost > 0);
    assert_eq!(o.unavailable, 0);
}

#[test]
fn payment_down_restores_stock() {
    let d = preset("04-conditional-update");
    let r_no = go(d.clone(), scenario_file("alibaba-2012-mini"), 60_000);
    let s = fault_scenario(vec![json!({
        "at_ms": 500,
        "target": "payment_provider",
        "kind": {"kind": "down", "duration_ms": 1000}
    })]);
    let r = go(d, s, 60_000);
    assert!(
        counter(&r, r#"requests_total{box="pay",outcome="failed"}"#)
            > counter(&r_no, r#"requests_total{box="pay",outcome="failed"}"#)
    );
    assert_eq!(check(&r, CheckId::Oversold), CheckStatus::Pass);
    assert_eq!(check(&r, CheckId::Undersold), CheckStatus::Pass);
    assert_eq!(check(&r, CheckId::PaymentOrderMatch), CheckStatus::Pass);
}

#[test]
fn payment_kill_loses_in_flight_replies() {
    let d = preset("04-conditional-update");
    let s = fault_scenario(vec![json!({
        "at_ms": 1000,
        "target": "payment_provider",
        "kind": {"kind": "kill", "duration_ms": 1000}
    })]);
    let r = go(d, s, 60_000);
    assert!(counter(&r, r#"requests_total{box="pay",outcome="timeout"}"#) > 0);
}

#[test]
fn latency_fault_slows_statements() {
    let d = preset("04-conditional-update");
    let r_no = go(d.clone(), scenario_file("alibaba-2012-mini"), 60_000);
    let s = fault_scenario(vec![json!({
        "at_ms": 0,
        "target": "stock_store",
        "kind": {"kind": "latency", "duration_ms": 60_000, "latency_ms": 20, "jitter_ms": 5}
    })]);
    let r = go(d, s, 60_000);
    assert!(summary(&r).latency.p99_ns > summary(&r_no).latency.p99_ns + 20_000_000);
}

#[test]
fn fault_boundaries_are_clean() {
    let d = preset("04-conditional-update");
    let s = fault_scenario(vec![
        json!({"at_ms": 0, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 500}}),
        json!({"at_ms": 500, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 500}}),
        json!({"at_ms": 59_000, "target": "stock_store", "kind": {"kind": "kill"}}),
    ]);
    let r = go(d, s, 60_000);
    assert!(!r.summary.truncated);
    assert!(!summary(&r).checks.is_empty());
    assert_eq!(r.engine.model().db_locks_held(), 0);
}

#[test]
fn faults_never_shift_buyer_or_payment_draws() {
    let d = preset("04-conditional-update");
    let r_no = go(d.clone(), scenario_file("alibaba-2012-mini"), 60_000);
    let s = fault_scenario(vec![
        json!({"at_ms": 500, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 1000}}),
        json!({"at_ms": 700, "target": "payment_provider", "kind": {"kind": "down", "duration_ms": 1000}}),
    ]);
    let r = go(d, s, 60_000);
    assert_eq!(
        r_no.engine.model().buyer_plans(),
        r.engine.model().buyer_plans()
    );
}

#[test]
fn backend_down_fail_open_vs_closed() {
    let make = |policy: &str| {
        let mut d = edge_design(&[json!({
            "id": "limiter",
            "kind": "rate_limiter",
            "algorithm": "token_bucket",
            "rate_per_s": 100,
            "burst": 100,
            "window_ms": 1000,
            "scope": {"kind": "global"},
            "on_backend_down": policy,
            "backend_rtt": {"kind": "constant", "ns": 1_000_000}
        })]);
        push_box(
            &mut d,
            json!({
                "id": "kv",
                "kind": "cache_kv",
                "flavor": "valkey",
                "cmd_time": {"kind": "constant", "ns": 20_000},
                "script_time": {"kind": "constant", "ns": 50_000},
                "strategy": {"kind": "lua_reservation"}
            }),
        );
        push_link(&mut d, "limiter", "kv", "ratelimit_backend");
        let s = fault_scenario(vec![json!({
            "at_ms": 500,
            "target": "ratelimit_backend",
            "kind": {"kind": "down", "duration_ms": 1000}
        })]);
        go(d, s, 30_000)
    };
    let r_open = make("fail_open");
    let r_closed = make("fail_closed");
    assert_eq!(
        sum_bucket_counter(
            &r_open,
            r#"requests_total{box="limiter",outcome="throttled"}"#,
            600,
            1400
        ),
        0
    );
    assert!(counter(&r_open, r#"backend_errors_total{box="limiter"}"#) > 0);
    assert_eq!(
        sum_bucket_counter(
            &r_closed,
            r#"requests_total{box="limiter",outcome="allowed"}"#,
            600,
            1400
        ),
        0
    );
}
