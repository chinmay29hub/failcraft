mod common;

use serde_json::{Value, json};

use common::{
    base_design, base_scenario, gauge_at, k8s, pod_events, request, run, scenario, set, summary,
    tiny, with_cluster, with_deployment,
};

fn dep_tiny(replicas: u32) -> Value {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(replicas));
    with_deployment(d, Some(500), (1000, 10_000, 5000))
}

#[test]
fn initial_pods_ready_at_zero() {
    let r = run(&request(
        dep_tiny(3),
        scenario(30, 100, 1000),
        "000000000000002a",
        5_000,
    ));
    assert_eq!(gauge_at(&r, r#"pods{box="dep",state="ready"}"#, 0), 3.0);
    assert_eq!(k8s(&r).deployments[0].pods_created, 3);
    assert_eq!(r.engine.model().outcome_counts().ok, 30);
}

#[test]
fn pending_pod_waits_for_provisioned_node_then_startup() {
    let d = with_cluster(
        dep_tiny(3),
        1,
        1000,
        json!({"kind": "karpenter", "max_nodes": 2, "provision_time": {"kind": "constant", "ns": 60_000_000_000u64}}),
    );
    let r = run(&request(
        d,
        scenario(1, 100, 1000),
        "000000000000002a",
        90_000,
    ));
    assert_eq!(gauge_at(&r, r#"pods{box="dep",state="pending"}"#, 0), 1.0);
    assert_eq!(
        pod_events(&r, "ready")
            .iter()
            .filter(|e| e.0 > 0)
            .map(|e| e.0)
            .collect::<Vec<_>>(),
        [76_000_000_000]
    );
    assert_eq!(
        gauge_at(&r, r#"nodes{box="cluster",state="ready"}"#, 61_000_000_000),
        2.0
    );
}

#[test]
fn cached_image_skips_pull() {
    let d = with_cluster(
        dep_tiny(4),
        1,
        1000,
        json!({"kind": "karpenter", "max_nodes": 2, "provision_time": {"kind": "constant", "ns": 60_000_000_000u64}}),
    );
    let r = run(&request(
        d,
        scenario(1, 100, 1000),
        "000000000000002a",
        90_000,
    ));
    let late: Vec<u64> = pod_events(&r, "ready")
        .iter()
        .filter(|e| e.0 > 0)
        .map(|e| e.0)
        .collect();
    assert_eq!(late, [66_000_000_000, 76_000_000_000]);
}

#[test]
fn no_ready_pods_fail_fast() {
    let d = with_cluster(dep_tiny(2), 1, 100, json!({"kind": "none"}));
    let r = run(&request(
        d,
        scenario(50, 100, 1000),
        "000000000000002a",
        30_000,
    ));
    let o = r.engine.model().outcome_counts();
    assert_eq!((o.ok, o.error, o.unresolved_attempts), (0, 50, 0));
    assert_eq!(
        r.counters[r#"errors_total{box="checkout",code="no_endpoints"}"#],
        50
    );
    assert!(!r.summary.truncated);
}

#[test]
fn cpu_limit_slows_app_work() {
    let base = |lim: Value| {
        let mut d = dep_tiny(1);
        set(&mut d, "/boxes/3/cpu_limit_millis", lim);
        summary(&run(&request(
            d,
            scenario(1, 10, 1),
            "000000000000002a",
            5_000,
        )))
        .latency
        .p50_ns
    };
    let (free, half) = (base(Value::Null), base(json!(500)));
    assert!(
        (half - free).abs_diff(2_000_000) < 10_000,
        "half={half} free={free}"
    );
}

#[test]
fn lb_routes_only_to_endpoints() {
    let mut b = base_design();
    set(&mut b, "/boxes/2/replicas", json!(3));
    let r = run(&request(
        with_deployment(b, Some(500), (0, 0, 0)),
        base_scenario(),
        "000000000000002a",
        60_000,
    ));
    assert_eq!(
        r.engine
            .model()
            .replica_requests()
            .iter()
            .filter(|&&n| n > 0)
            .count(),
        3
    );
}
