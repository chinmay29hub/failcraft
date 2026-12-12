mod common;

use serde_json::json;

use common::{
    k8s, pod_events, request, run, scenario, set, set_box, tiny, with_deployment, with_rollout,
};

fn roll(replicas: u32, set_to: Option<u32>, buyers: u32) -> common::Run {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(replicas));
    let d = with_rollout(
        with_deployment(d, Some(500), (0, 2000, 3000)),
        10_000,
        25,
        25,
        set_to,
    );
    run(&request(
        d,
        scenario(buyers, 1_000_000, 60_000),
        "000000000000002a",
        60_000,
    ))
}

#[test]
fn rolling_update_dip_and_finish_d4() {
    let r = roll(4, None, 100);
    let dep = &k8s(&r).deployments[0];
    assert_eq!(
        (
            dep.min_ready_during_rollout,
            dep.rollout_done_ns,
            dep.final_ready
        ),
        (Some(3), Some(30_000_000_000), 4)
    );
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
