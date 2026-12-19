mod common;

use serde_json::{Value, json};

use common::{
    Run, k8s, pod_events, request, run, scenario, set, summary, tiny, with_chaos, with_deployment,
    with_pay,
};

fn chaos_run(target: &str, at_ms: u32, fault: Value, buyers: u32, window_ms: u32) -> Run {
    let d = with_chaos(
        with_pay(
            tiny(json!({"kind": "conditional_update"}), "read_committed"),
            1_000_000,
            0.0,
            2000,
        ),
        "chaos-1",
        target,
        at_ms,
        fault,
    );
    run(&request(
        d,
        scenario(buyers, 1_000_000, window_ms),
        "000000000000002a",
        60_000,
    ))
}

#[test]
fn stock_store_latency_adds_per_statement() {
    let lat = |f: Value| {
        summary(&chaos_run("stock_store", 0, f, 1, 1))
            .latency
            .p50_ns
    };
    let diff = lat(json!({
        "kind": "latency",
        "duration_ms": 60_000,
        "add": {"kind": "constant", "ns": 50_000_000}
    })) - lat(json!({
        "kind": "latency",
        "duration_ms": 1,
        "add": {"kind": "constant", "ns": 0}
    }));
    // Five statements cross the link. HdrHistogram rounds the reported p50.
    assert!(diff.abs_diff(250_000_000) < 250_000, "{diff}");
}

#[test]
fn payment_partition_restores_inside_window_only() {
    let r = chaos_run(
        "payment_provider",
        2_000,
        json!({"kind": "partition", "duration_ms": 2_000}),
        100,
        10_000,
    );
    let p = r.engine.model().payment_view();
    assert!(p.timed_out > 0 && p.captured > 0);
    assert_eq!(p.late_captures, 0);
}

#[test]
fn checkout_reset_fails_requests_in_window() {
    let r = chaos_run(
        "checkout",
        0,
        json!({"kind": "reset", "duration_ms": 60_000, "prob": 1.0}),
        20,
        1000,
    );
    assert_eq!(
        r.counters[r#"errors_total{box="checkout",code="reset"}"#],
        20
    );
}

#[test]
fn overlapping_faults_apply_in_design_order() {
    let design = tiny(json!({"kind": "conditional_update"}), "read_committed");
    let design = with_chaos(
        design,
        "reset",
        "checkout",
        0,
        json!({"kind": "reset", "duration_ms": 60_000, "prob": 1.0}),
    );
    let design = with_chaos(
        design,
        "partition",
        "checkout",
        0,
        json!({"kind": "partition", "duration_ms": 60_000}),
    );
    let r = run(&request(
        design,
        scenario(20, 100, 1000),
        "000000000000002a",
        30_000,
    ));
    assert_eq!(
        r.counters[r#"errors_total{box="checkout",code="reset"}"#],
        20
    );
}

#[test]
fn chaos_outside_run_keeps_result_hash() {
    let base = run(&request(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        scenario(200, 50, 1000),
        "000000000000002a",
        30_000,
    ));
    let d = with_chaos(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        "chaos-1",
        "stock_store",
        3_000_000,
        json!({"kind": "partition", "duration_ms": 1}),
    );
    assert_eq!(
        run(&request(
            d,
            scenario(200, 50, 1000),
            "000000000000002a",
            30_000
        ))
        .summary
        .result_hash,
        base.summary.result_hash
    );
}

#[test]
fn pod_kill_replaces_pods() {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(3));
    let d = with_chaos(
        with_deployment(d, Some(500), (0, 1000, 1000)),
        "chaos-1",
        "checkout",
        5_000,
        json!({"kind": "pod_kill", "count": 2}),
    );
    let r = run(&request(
        d,
        scenario(100, 1_000, 10_000),
        "000000000000002a",
        20_000,
    ));
    let dep = &k8s(&r).deployments[0];
    assert_eq!(
        (
            pod_events(&r, "killed").len(),
            dep.pods_created,
            dep.final_ready,
            dep.min_ready
        ),
        (2, 5, 3, 1)
    );
}

#[test]
fn pod_kill_preserves_a_double_click_that_has_not_been_routed() {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/idempotency", json!(true));
    let d = with_chaos(
        with_deployment(d, Some(500), (0, 0, 0)),
        "kill",
        "checkout",
        50,
        json!({"kind": "pod_kill", "count": 1}),
    );
    let mut s = scenario(1, 10, 1);
    set(&mut s, "/buyers/double_click_prob", json!(1.0));
    set(
        &mut s,
        "/buyers/double_click_delay",
        json!({"kind": "constant", "ns": 100_000_000}),
    );
    let r = run(&request(d, s, "000000000000002a", 1_000));
    assert_eq!(
        r.counters[r#"requests_total{box="buyers",outcome="ok"}"#],
        2
    );
    assert_eq!(
        r.counters
            .get(r#"errors_total{box="checkout",code="reset"}"#),
        None
    );
    assert_eq!(summary(&r).skus[0].confirmed, 1);
}

#[test]
fn pod_kill_mid_txn_rolls_back() {
    let mut d = tiny(json!({"kind": "select_for_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(2));
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind": "constant", "ns": 500_000_000}),
    );
    let d = with_chaos(
        with_pay(
            with_deployment(d, Some(500), (0, 0, 0)),
            1_000_000,
            0.0,
            2000,
        ),
        "chaos-1",
        "checkout",
        100,
        json!({"kind": "pod_kill", "count": 2}),
    );
    let r = run(&request(d, scenario(10, 5, 50), "000000000000002a", 30_000));
    let s = summary(&r);
    assert_eq!(s.checks[0].value, 0.0);
    let m = r.engine.model();
    assert_eq!(m.stock_view(0).lost_updates, 0);
    assert!(!r.summary.truncated);
    assert!(r.counters[r#"requests_total{box="pg",outcome="abort"}"#] > 0);
}
