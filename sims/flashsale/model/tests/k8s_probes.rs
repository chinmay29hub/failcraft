mod common;

use common::{
    Run, k8s, pod_events, request, run, scenario, set, tiny, with_chaos, with_deployment,
};
use serde_json::{Value, json};

fn probe(check: &str, period_ms: u32, threshold: u32) -> Value {
    json!({
        "enabled": true, "check": check, "initial_delay_ms": 0,
        "period_ms": period_ms, "timeout_ms": 1000, "failure_threshold": threshold
    })
}

fn off() -> Value {
    let mut config = probe("process", 10_000, 3);
    config["enabled"] = json!(false);
    config
}

fn probed(replicas: u32, init_ms: u64, live: Value, ready: Value, startup: Value) -> Value {
    let mut design = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut design, "/boxes/1/replicas", json!(replicas));
    let mut design = with_deployment(design, Some(500), (0, 0, init_ms));
    design["boxes"].as_array_mut().unwrap().push(json!({
        "id": "probes", "kind": "health_probes", "liveness": live,
        "readiness": ready, "startup": startup
    }));
    design["links"].as_array_mut().unwrap().push(json!({
        "from": "probes", "to": "dep", "role": "probes"
    }));
    design
}

fn slow_database(check: &str) -> Run {
    let mut design = probed(6, 5000, probe(check, 10_000, 3), off(), off());
    // Isolate store latency from probe thread starvation, which readiness tests cover separately.
    set(&mut design, "/boxes/1/threads_per_replica", json!(128));
    let design = with_chaos(
        design,
        "chaos-1",
        "stock_store",
        5000,
        json!({"kind":"latency", "duration_ms":60_000, "add":{"kind":"constant","ns":2_000_000_000u64}}),
    );
    run(&request(
        design,
        scenario(600, 1_000_000, 60_000),
        "000000000000002a",
        60_000,
    ))
}

#[test]
fn database_liveness_restarts_all_pods_when_database_slows() {
    let r = slow_database("database");
    let first: Vec<_> = pod_events(&r, "restarted")
        .iter()
        .filter(|e| e.0 < 32_000_000_000)
        .map(|e| e.0)
        .collect();
    assert_eq!(first, [31_000_000_000; 6]);
}

#[test]
fn process_liveness_survives_database_latency() {
    assert_eq!(k8s(&slow_database("process")).deployments[0].restarts, 0);
}

fn slow_start(startup: Value) -> Run {
    let design = with_chaos(
        probed(1, 40_000, probe("process", 10_000, 3), off(), startup),
        "chaos-1",
        "checkout",
        5000,
        json!({"kind": "pod_kill", "count": 1}),
    );
    run(&request(
        design,
        scenario(1, 10, 1),
        "000000000000002a",
        120_000,
    ))
}

#[test]
fn crashloop_backoff_bounds_restarts() {
    let r = slow_start(off());
    let times: Vec<_> = pod_events(&r, "restarted").iter().map(|e| e.0).collect();
    assert_eq!(times, [25_000_000_000, 55_000_000_000, 95_000_000_000]);
    assert!(r.summary.events_processed < 10_000);
    assert!(!r.summary.truncated);
}

#[test]
fn startup_probe_protects_slow_start() {
    let r = slow_start(probe("process", 10_000, 6));
    assert!(pod_events(&r, "restarted").is_empty());
    let ready: Vec<_> = pod_events(&r, "ready")
        .iter()
        .filter(|e| e.0 > 0)
        .map(|e| e.0)
        .collect();
    assert_eq!(ready, [45_000_000_000]);
}

#[test]
fn readiness_removes_endpoint_without_restarting() {
    let mut design = probed(2, 0, off(), probe("process", 2000, 1), off());
    set(&mut design, "/boxes/1/threads_per_replica", json!(1));
    set(
        &mut design,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":3_000_000_000u64}),
    );
    let r = run(&request(
        design,
        scenario(40, 1000, 10_000),
        "000000000000002a",
        30_000,
    ));
    assert!(!pod_events(&r, "not_ready").is_empty());
    assert_eq!(k8s(&r).deployments[0].restarts, 0);
}
