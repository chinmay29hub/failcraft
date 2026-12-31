mod common;

use serde_json::json;

use common::{
    flow_request, k8s, pod_events, request, run, run_flow, scenario, set, set_box, tiny,
    with_deployment, with_rollout,
};

fn roll_request(replicas: u32, set_to: Option<u32>, buyers: u32) -> failcraft_schema::RunRequest {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(replicas));
    let d = with_rollout(
        with_deployment(d, Some(500), (0, 2000, 3000)),
        10_000,
        25,
        25,
        set_to,
    );
    request(
        d,
        scenario(buyers, 1_000_000, 60_000),
        "000000000000002a",
        60_000,
    )
}

fn roll(replicas: u32, set_to: Option<u32>, buyers: u32) -> common::Run {
    run(&roll_request(replicas, set_to, buyers))
}

#[test]
fn rolling_update_dip_and_finish_d4() {
    let r = roll(4, None, 100);
    let dep = &k8s(&r).deployments[0];
    // 25%/25% of 4 (at most 5 pods, 3 available): the first old pod scaled down frees room for
    // a second new one, so two 5 s pod starts run side by side and the rollout ends at 20 s
    assert_eq!(
        (
            dep.min_ready_during_rollout,
            dep.rollout_done_ns,
            dep.final_ready
        ),
        (Some(3), Some(20_000_000_000), 4)
    );
    let mut req = roll_request(4, None, 100);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(run_flow(&req).summary.sim_summary).unwrap();
    let done = flow.k8s.unwrap().deployments[0].rollout_done_ns.unwrap();
    assert!(done.abs_diff(20_000_000_000) < 200_000_000, "flow {done}");
    assert!(r.buckets.iter().all(|b| {
        b.gauges
            .get(r#"pods_desired{box="dep"}"#)
            .is_none_or(|&v| v == 4.0)
    }));
    let counted_max = r
        .buckets
        .iter()
        .map(|b| {
            ["pending", "starting", "ready"]
                .iter()
                .map(|s| b.gauges[&format!(r#"pods{{box="dep",state="{s}"}}"#)])
                .sum::<f64>()
        })
        .fold(0.0, f64::max);
    assert!(counted_max <= 5.0, "{counted_max}");
}

#[test]
fn rollout_that_sets_fewer_replicas_halves_capacity() {
    assert_eq!(
        k8s(&roll(6, Some(4), 100)).deployments[0].min_ready_during_rollout,
        Some(3)
    );
    assert_eq!(
        k8s(&roll(6, None, 100)).deployments[0].min_ready_during_rollout,
        Some(5)
    );
}

#[test]
fn no_prestop_drain_drops_requests_with_endpoint_lag() {
    let go = |pre_stop: u32| {
        let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
        set(&mut d, "/boxes/1/replicas", json!(4));
        let mut d = with_rollout(
            with_deployment(d, Some(500), (0, 0, 1000)),
            10_000,
            25,
            25,
            None,
        );
        set_box(
            &mut d,
            "dep",
            "/termination",
            json!({"pre_stop_ms": pre_stop, "grace_ms": 30_000, "endpoint_lag_ms": 2000}),
        );
        run(&request(
            d,
            scenario(20_000, 1_000_000, 40_000),
            "000000000000002a",
            40_000,
        ))
    };
    assert!(
        go(0)
            .counters
            .get(r#"errors_total{box="checkout",code="reset"}"#)
            .copied()
            .unwrap_or(0)
            > 0
    );
    assert_eq!(
        go(5000)
            .counters
            .get(r#"errors_total{box="checkout",code="reset"}"#)
            .copied()
            .unwrap_or(0),
        0
    );
}

#[test]
fn grace_expiry_kills_in_flight() {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind": "constant", "ns": 50_000_000_000u64}),
    );
    let mut d = with_rollout(
        with_deployment(d, Some(500), (0, 0, 0)),
        1_000,
        0,
        100,
        None,
    );
    set_box(
        &mut d,
        "dep",
        "/termination",
        json!({"pre_stop_ms": 0, "grace_ms": 1000, "endpoint_lag_ms": 0}),
    );
    let r = run(&request(d, scenario(1, 10, 1), "000000000000002a", 60_000));
    assert_eq!(pod_events(&r, "killed"), [(2_000_000_000, 0)]);
    assert_eq!(r.engine.model().outcome_counts().error, 1);
}

const BAD: &str = r#"errors_total{box="checkout",code="bad_release"}"#;
const CANARY: &str = r#"canary_requests_total{box="dep"}"#;

/// 4000 buyers, one request each, 100 per second over 40 s, against an Argo `rollout`: exact
/// and flow counts of (requests the new version served, requests it failed).
fn argo(rollout: serde_json::Value) -> [(u64, u64); 2] {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(4));
    let mut d = with_deployment(d, Some(500), (0, 0, 0));
    set_box(&mut d, "dep", "/rollout", rollout);
    let sc = scenario(4000, 1_000_000, 40_000);
    let ex = run(&request(d.clone(), sc.clone(), "000000000000002a", 45_000));
    let fl = run_flow(&flow_request(d, sc, 45_000));
    let n = |c: &std::collections::BTreeMap<String, u64>, k: &str| c.get(k).copied().unwrap_or(0);
    [
        (n(&ex.counters, CANARY), n(&ex.counters, BAD)),
        (n(&fl.counters, CANARY), n(&fl.counters, BAD)),
    ]
}

fn near(got: u64, want: u64) {
    let tol = want / 10 + 5;
    assert!(got.abs_diff(want) <= tol, "got {got}, want {want} +- {tol}");
}

#[test]
fn canary_steps_serve_a_fraction_with_errors_until_promotion() {
    // 10% for 10 s (100 requests), then 50% held for the other 30 s (1500)
    let r = json!({"kind": "canary", "at_ms": 0, "error_rate": 1.0, "steps": [
        {"kind": "set_weight", "weight_pct": 10},
        {"kind": "pause", "duration_ms": 10_000},
        {"kind": "set_weight", "weight_pct": 50},
        {"kind": "pause"}]});
    for (served, failed) in argo(r) {
        near(served, 1600);
        assert!(served.abs_diff(failed) <= served / 100);
    }
}

#[test]
fn canary_abort_stops_the_errors_and_promotion_takes_all_traffic() {
    let aborted = json!({"kind": "canary", "at_ms": 0, "error_rate": 0.5, "abort_at_ms": 20_000,
        "steps": [{"kind": "set_weight", "weight_pct": 50}, {"kind": "pause"}]});
    // 20 s x 100/s x 50% served, half of those fail
    for (served, failed) in argo(aborted) {
        near(served, 1000);
        near(failed, 500);
    }
    // no pause left: promoted at once, so every request after 10 s goes to the new version
    let promoted = json!({"kind": "canary", "at_ms": 10_000, "error_rate": 1.0,
        "steps": [{"kind": "set_weight", "weight_pct": 100}]});
    for (served, failed) in argo(promoted) {
        near(served, 3000);
        near(failed, 3000);
    }
}

#[test]
fn good_canary_serves_traffic_without_errors() {
    let r = json!({"kind": "canary", "at_ms": 0, "steps": [
        {"kind": "set_weight", "weight_pct": 20}, {"kind": "pause"}]});
    for (served, failed) in argo(r) {
        near(served, 800);
        assert_eq!(failed, 0);
    }
}

#[test]
fn blue_green_preview_takes_no_traffic_until_promotion() {
    // promoted at 10 s, rolled back at 30 s: 20 s of new-version traffic
    let r = json!({"kind": "blue_green", "at_ms": 0, "auto_promotion_ms": 10_000,
        "error_rate": 1.0, "abort_at_ms": 30_000});
    for (served, failed) in argo(r) {
        near(served, 2000);
        near(failed, 2000);
    }
    // manual promotion that never comes: the preview stays idle
    let r = json!({"kind": "blue_green", "at_ms": 0, "error_rate": 1.0});
    for (served, failed) in argo(r) {
        assert_eq!((served, failed), (0, 0));
    }
}

/// Peak and final `pods{state="ready"}` of `dep` (4 stable replicas) in exact and flow runs, and
/// the requests each served in total, against an Argo `rollout`.
fn argo_pods(rollout: serde_json::Value) -> [(f64, f64, u64); 2] {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(4));
    let mut d = with_deployment(d, Some(500), (0, 0, 0));
    set_box(&mut d, "dep", "/rollout", rollout);
    let sc = scenario(4000, 1_000_000, 40_000);
    let ex = run(&request(d.clone(), sc.clone(), "000000000000002a", 45_000));
    let fl = run_flow(&flow_request(d, sc, 45_000));
    let key = r#"pods{box="dep",state="ready"}"#;
    let peak = |b: &[failcraft_schema::BucketSnapshot]| {
        let v: Vec<f64> = b
            .iter()
            .filter_map(|b| b.gauges.get(key))
            .copied()
            .collect();
        (v.iter().copied().fold(0.0, f64::max), *v.last().unwrap())
    };
    let (e, f) = (peak(&ex.buckets), peak(&fl.buckets));
    [
        (e.0, e.1, ex.counters.get(CANARY).copied().unwrap_or(0)),
        (f.0, f.1, fl.counters.get(CANARY).copied().unwrap_or(0)),
    ]
}

#[test]
fn canary_scales_its_pods_to_its_weight_and_drops_them_on_promotion() {
    // 50% of 4 stable pods = 2 canary pods while held; promoted at 20 s, the extras go
    let r = json!({"kind": "canary", "at_ms": 5000, "error_rate": 0.0, "steps": [
        {"kind": "set_weight", "weight_pct": 50}, {"kind": "pause", "duration_ms": 15_000},
        {"kind": "set_weight", "weight_pct": 100}]});
    for (peak, last, _) in argo_pods(r) {
        assert_eq!((peak, last), (6.0, 4.0));
    }
}

#[test]
fn blue_green_runs_both_sets_in_the_preview_window() {
    let r = json!({"kind": "blue_green", "at_ms": 5000, "auto_promotion_ms": 15_000});
    for (peak, last, _) in argo_pods(r) {
        assert_eq!((peak, last), (8.0, 4.0));
    }
    // never promoted: the preview set stays up
    let r = json!({"kind": "blue_green", "at_ms": 5000});
    for (peak, last, _) in argo_pods(r) {
        assert_eq!((peak, last), (8.0, 8.0));
    }
}
