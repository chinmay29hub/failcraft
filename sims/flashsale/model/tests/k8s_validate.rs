mod common;

use serde_json::{Value, json};

use common::{base_design, base_scenario, request, set, try_build};

fn push_box(d: &mut Value, b: Value) {
    d["boxes"].as_array_mut().unwrap().push(b);
}

fn push_link(d: &mut Value, from: &str, to: &str, role: &str) {
    d["links"]
        .as_array_mut()
        .unwrap()
        .push(json!({"from": from, "to": to, "role": role}));
}

fn drop_link(d: &mut Value, from: &str, to: &str) {
    d["links"]
        .as_array_mut()
        .unwrap()
        .retain(|l| !(l["from"].as_str() == Some(from) && l["to"].as_str() == Some(to)));
}

fn drop_box(d: &mut Value, id: &str) {
    d["boxes"]
        .as_array_mut()
        .unwrap()
        .retain(|b| b["id"].as_str() != Some(id));
    d["links"]
        .as_array_mut()
        .unwrap()
        .retain(|l| l["from"].as_str() != Some(id) && l["to"].as_str() != Some(id));
}

fn set_box(d: &mut Value, id: &str, ptr: &str, v: Value) {
    let bx = d["boxes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|b| b["id"].as_str() == Some(id))
        .unwrap_or_else(|| panic!("missing box {id}"));
    set(bx, ptr, v);
}

fn clone_box_with_link(d: &mut Value, src: &str, new_id: &str, to: &str, role: &str) {
    let mut bx = d["boxes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["id"].as_str() == Some(src))
        .unwrap()
        .clone();
    bx["id"] = json!(new_id);
    push_box(d, bx);
    push_link(d, new_id, to, role);
}

fn k8s_base() -> Value {
    let mut d = base_design();
    drop_box(&mut d, "pay");
    drop_link(&mut d, "buyers", "lb");
    push_box(
        &mut d,
        json!({
            "id": "dep",
            "kind": "deployment",
            "cpu_request_millis": 500,
            "cpu_limit_millis": 1000,
            "memory_request_mib": 256,
            "startup": {
                "scheduling": {"kind": "constant", "ns": 100_000_000},
                "image_pull": {"kind": "constant", "ns": 2_000_000_000},
                "app_init": {"kind": "constant", "ns": 500_000_000}
            },
            "termination": {"pre_stop_ms": 5000, "grace_ms": 30_000, "endpoint_lag_ms": 2000},
            "rollout": {"kind": "none"}
        }),
    );
    push_box(
        &mut d,
        json!({
            "id": "hpa",
            "kind": "autoscaler",
            "min_replicas": 2,
            "max_replicas": 10,
            "metric": {"kind": "cpu", "target_pct": 70, "source": "resource"},
            "scale_down_window_ms": 300_000
        }),
    );
    push_box(
        &mut d,
        json!({
            "id": "probes",
            "kind": "health_probes",
            "liveness": {"enabled": true, "check": "process", "initial_delay_ms": 1000, "period_ms": 10_000, "timeout_ms": 1000, "failure_threshold": 3},
            "readiness": {"enabled": true, "check": "database", "initial_delay_ms": 0, "period_ms": 10_000, "timeout_ms": 1000, "failure_threshold": 3},
            "startup": {"enabled": false, "check": "process", "initial_delay_ms": 0, "period_ms": 10_000, "timeout_ms": 1000, "failure_threshold": 3}
        }),
    );
    push_box(
        &mut d,
        json!({
            "id": "mesh",
            "kind": "service_mesh",
            "retry": {"retries": 1, "per_try_timeout_ms": 500, "backoff": {"kind": "none"}},
            "retry_budget_pct": 20,
            "outlier": {"enabled": true, "consecutive_5xx": 5, "base_ejection_ms": 30_000, "max_ejection_pct": 10},
            "sidecar": {"max_concurrency": 64, "max_pending": 64, "cpu_request_millis": 100, "cpu_limit_millis": 200, "cpu_per_request": {"kind": "constant", "ns": 500_000}}
        }),
    );
    push_box(
        &mut d,
        json!({
            "id": "gw",
            "kind": "gateway",
            "timeout_ms": 5000,
            "retry": {"retries": 2, "per_try_timeout_ms": 1000, "backoff": {"kind": "fixed", "ms": 50}}
        }),
    );
    push_box(
        &mut d,
        json!({
            "id": "cluster",
            "kind": "cluster",
            "nodes": 2,
            "node_cpu_millis": 2000,
            "node_memory_mib": 4096,
            "node_autoscaler": {"kind": "none"}
        }),
    );
    push_box(
        &mut d,
        json!({
            "id": "chaos",
            "kind": "chaos",
            "target": "stock_store",
            "at_ms": 1000,
            "fault": {"kind": "latency", "duration_ms": 1000, "add": {"kind": "constant", "ns": 10_000_000}}
        }),
    );
    push_link(&mut d, "buyers", "gw", "http");
    push_link(&mut d, "gw", "lb", "http");
    push_link(&mut d, "dep", "checkout", "manages");
    push_link(&mut d, "hpa", "dep", "scales");
    push_link(&mut d, "probes", "dep", "probes");
    push_link(&mut d, "mesh", "dep", "sidecar");
    d
}

type Mutation = (&'static str, Box<dyn Fn(&mut Value)>, &'static str);

#[test]
fn accepts_full_k8s_design() {
    let req = request(k8s_base(), base_scenario(), "000000000000002a", 60_000);
    assert!(try_build(&req).is_ok());
}

#[test]
fn rejects_invalid_k8s_designs() {
    let cases: Vec<Mutation> = vec![
        (
            "two clusters",
            Box::new(|d| {
                push_box(
                    d,
                    json!({
                        "id": "cluster-2",
                        "kind": "cluster",
                        "nodes": 2,
                        "node_cpu_millis": 2000,
                        "node_memory_mib": 4096,
                        "node_autoscaler": {"kind": "none"}
                    }),
                )
            }),
            "design: at most one cluster box",
        ),
        (
            "dep manages nothing",
            Box::new(|d| drop_link(d, "dep", "checkout")),
            "dep: needs exactly one manages link",
        ),
        (
            "cluster too many nodes",
            Box::new(|d| set_box(d, "cluster", "/nodes", json!(1_000_000_000))),
            "cluster: nodes must be ≤ 1000",
        ),
        (
            "hpa min>max",
            Box::new(|d| set_box(d, "hpa", "/min_replicas", json!(11))),
            "hpa: min_replicas must be ≤ max_replicas",
        ),
        (
            "hpa cpu min 0",
            Box::new(|d| set_box(d, "hpa", "/min_replicas", json!(0))),
            "hpa: min_replicas must be > 0 for a cpu metric",
        ),
        (
            "two autoscalers",
            Box::new(|d| clone_box_with_link(d, "hpa", "hpa-2", "dep", "scales")),
            "dep: scaled by more than one autoscaler",
        ),
        (
            "probe timeout>period",
            Box::new(|d| set_box(d, "probes", "/liveness/timeout_ms", json!(20_000))),
            "probes: liveness.timeout_ms must be ≤ liveness.period_ms",
        ),
        (
            "huge autoscaler",
            Box::new(|d| set_box(d, "hpa", "/max_replicas", json!(1_000_000))),
            "dep: at most 256 pods (max_pods)",
        ),
        (
            "chaos absent role",
            Box::new(|d| set_box(d, "chaos", "/target", json!("payment_provider"))),
            "chaos: no box plays payment_provider",
        ),
        (
            "rollout both 0",
            Box::new(|d| {
                set_box(
                    d,
                    "dep",
                    "/rollout",
                    json!({
                        "kind": "rolling_update",
                        "at_ms": 1,
                        "max_surge_pct": 0,
                        "max_unavailable_pct": 0,
                        "set_replicas": null
                    }),
                )
            }),
            "dep: rollout max_surge_pct and max_unavailable_pct cannot both be 0",
        ),
        (
            "canary error rate",
            Box::new(|d| {
                set_box(
                    d,
                    "dep",
                    "/rollout",
                    json!({"kind": "canary", "at_ms": 0, "steps": [], "error_rate": 1.5}),
                )
            }),
            "dep: rollout.error_rate must be in [0, 1]",
        ),
        (
            "canary weight",
            Box::new(|d| {
                set_box(
                    d,
                    "dep",
                    "/rollout",
                    json!({"kind": "canary", "at_ms": 0,
                        "steps": [{"kind": "set_weight", "weight_pct": 101}]}),
                )
            }),
            "dep: rollout weight_pct must be ≤ 100",
        ),
        (
            "canary zero pause",
            Box::new(|d| {
                set_box(
                    d,
                    "dep",
                    "/rollout",
                    json!({"kind": "canary", "at_ms": 0,
                        "steps": [{"kind": "pause", "duration_ms": 0}]}),
                )
            }),
            "dep: rollout pause duration_ms must be > 0",
        ),
        (
            "blue green abort before start",
            Box::new(|d| {
                set_box(
                    d,
                    "dep",
                    "/rollout",
                    json!({"kind": "blue_green", "at_ms": 5000, "abort_at_ms": 1000}),
                )
            }),
            "dep: rollout.abort_at_ms must be ≥ at_ms",
        ),
        (
            "loss prob 2",
            Box::new(|d| {
                set_box(
                    d,
                    "chaos",
                    "/fault",
                    json!({"kind": "loss", "duration_ms": 1, "prob": 2.0}),
                )
            }),
            "chaos: fault.prob must be in [0, 1]",
        ),
        (
            "gw no target",
            Box::new(|d| drop_link(d, "gw", "lb")),
            "gw: needs at least one http target",
        ),
        (
            "wrong role",
            Box::new(|d| push_link(d, "hpa", "checkout", "scales")),
            "hpa: scales link to checkout (checkout) not allowed",
        ),
    ];
    for (name, m, want) in cases {
        let mut d = k8s_base();
        m(&mut d);
        let e = try_build(&request(d, base_scenario(), "000000000000002a", 60_000))
            .err()
            .unwrap_or_else(|| panic!("{name}: accepted"));
        assert_eq!(e, want, "{name}");
    }
}

#[test]
fn autoscaler_without_cpu_request_is_valid() {
    let mut d = k8s_base();
    set_box(&mut d, "dep", "/cpu_request_millis", Value::Null);
    let req = request(d, base_scenario(), "000000000000002a", 60_000);
    assert!(try_build(&req).is_ok());
}

#[test]
fn probe_and_retry_budget_is_checked_at_build() {
    let mut d = k8s_base();
    set_box(&mut d, "probes", "/liveness/period_ms", json!(1000));
    set_box(&mut d, "gw", "/retry/retries", json!(10));
    let mut s = base_scenario();
    set(&mut s, "/buyers/count", json!(5_000_000));
    assert_eq!(
        try_build(&request(d, s, "000000000000002a", 3_600_000))
            .err()
            .unwrap(),
        "design: probes and retries exceed the attempt budget"
    );
}

/// `tech` picks the real gateway for Kubernetes real mode; the model treats them alike.
#[test]
fn gateway_tech_is_a_known_name_and_changes_no_model_result() {
    let build = |tech: Option<&str>| {
        let mut d = k8s_base();
        if let Some(t) = tech {
            set_box(&mut d, "gw", "/tech", json!(t));
        }
        try_build(&request(d, base_scenario(), "000000000000002a", 60_000))
    };
    assert!(build(None).is_ok());
    assert!(build(Some("envoy_gateway")).is_ok());
    assert!(build(Some("traefik")).is_ok());
    let err = build(Some("nginx_gateway_fabric")).err().expect("rejected");
    assert!(err.contains("nginx_gateway_fabric"), "{err}");
}
