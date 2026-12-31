mod common;

use common::{
    Run, k8s, mesh, preset, push_box, push_link, request, run, run_flow, scenario, set, summary,
    tiny, with_chaos, with_deployment, with_gateway, with_mesh,
};
use failcraft_schema::CheckId;
use serde_json::{Value, json};

fn base() -> Value {
    tiny(json!({"kind": "conditional_update"}), "read_committed")
}

fn meshed(replicas: u32, config: Value, idempotency: bool) -> Value {
    let mut d = base();
    set(&mut d, "/boxes/1/replicas", json!(replicas));
    set(&mut d, "/boxes/1/idempotency", json!(idempotency));
    with_mesh(with_deployment(d, Some(500), (0, 0, 0)), config)
}

fn simulate(d: Value, buyers: u32, stock: u64, window: u32) -> Run {
    run(&request(
        d,
        scenario(buyers, stock, window),
        "000000000000002a",
        60_000,
    ))
}

fn reset(d: Value, role: &str) -> Value {
    with_chaos(
        d,
        "chaos-1",
        role,
        0,
        json!({"kind":"reset", "duration_ms":60000, "prob":1.0}),
    )
}

#[test]
fn sidecar_limit_overflows() {
    let r = simulate(meshed(1, mesh(2, 0, 0, 0), true), 50, 1000, 1);
    let overflow = r.counters[r#"mesh_overflow_total{box="mesh"}"#];
    assert!(overflow > 0);
    assert_eq!(
        r.counters[r#"errors_total{box="checkout",code="overflow"}"#],
        overflow
    );
}

/// Envoy's circuit-breaker overflow is a local 503: its router never retries it and outlier
/// detection never sees it, so the lone pod stays in and no mesh retry is spent.
#[test]
fn sidecar_overflow_is_neither_retried_nor_ejected() {
    let r = simulate(meshed(1, mesh(1, 0, 2, 0), true), 50, 1000, 1);
    assert!(r.counters[r#"mesh_overflow_total{box="mesh"}"#] > 5);
    assert_eq!(r.counters.get(r#"mesh_retries_total{box="mesh"}"#), None);
    assert_eq!(r.counters.get(r#"mesh_ejections_total{box="mesh"}"#), None);
    assert_eq!(
        r.counters
            .get(r#"errors_total{box="checkout",code="no_endpoints"}"#),
        None
    );
}

/// A proxy 503 (overflow, or no endpoint once the only pod is ejected after resets) crosses the
/// client entry and the mesh proxy (1 ms of network each) and the proxy's 100 µs
/// `cpu_per_request` at a 1000m limit, but not the checkout (2 ms `app_time`).
#[test]
fn proxy_rejection_pays_the_proxy_hop() {
    let cases = [
        (meshed(1, mesh(1, 0, 0, 0), true), "overflow"),
        (
            reset(meshed(1, mesh(64, 64, 0, 0), true), "checkout"),
            "no_endpoints",
        ),
    ];
    for (d, code) in cases {
        let r = simulate(d, 50, 1000, 1);
        let c = r.engine.model().outcome_counts();
        let id = format!(r#"errors_total{{box="checkout",code="{code}"}}"#);
        assert!(r.counters[&id] * 2 > c.ok + c.error + c.sold_out, "{code}");
        let p50 = summary(&r).latency.p50_ns;
        assert!((2_100_000..4_000_000).contains(&p50), "{code} p50 {p50}");
    }
    let mut req = request(
        meshed(1, mesh(1, 0, 0, 0), true),
        scenario(50, 1000, 1),
        "000000000000002a",
        60_000,
    );
    req.engine = failcraft_schema::EngineKind::Flow;
    let p50 = run_flow(&req).summary.sim_summary["latency"]["p50_ns"]
        .as_u64()
        .unwrap();
    assert!((2_100_000..4_000_000).contains(&p50), "flow p50 {p50}");
}

/// Preset 17 under the saved kind run's spike: Flow's sidecar-overflow errors come back after
/// the gateway tries before them, not after one proxy hop (4 ms), and not after mesh tries,
/// which Envoy never spends on its own overflow (Exact p50 ~0.37 s, the real run 0.57 s).
#[test]
fn flow_overflow_errors_pay_the_retry_chain() {
    let traffic = json!({
        "skus": [{"id": "sku-0", "stock": 500, "per_user_limit": 1}],
        "buyers": {
            "count": 2000, "arrival": {"kind": "spike", "window_ms": 2000},
            "double_click_prob": 0.05,
            "double_click_delay": {"kind": "uniform", "min_ns": 50_000_000, "max_ns": 300_000_000},
            "think_time": {"kind": "constant", "ns": 0},
            "retry": {"max_attempts": 3, "backoff": {"kind": "full_jitter", "base_ms": 200, "cap_ms": 2000}},
            "timeout_ms": 10000
        },
        "payment_window_ms": 900000
    });
    let mut req = request(
        preset("17-k8s-retry-amplification"),
        traffic,
        "000000000000002a",
        10_000,
    );
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = run_flow(&req);
    let total = flow.counters[r#"requests_total{box="buyers",outcome="error"}"#];
    assert!(total > 1000, "errors {total}");
    let p50 = flow.summary.sim_summary["latency"]["p50_ns"]
        .as_u64()
        .unwrap();
    assert!((250_000_000..500_000_000).contains(&p50), "flow p50 {p50}");
}

#[test]
fn mesh_retry_timeouts_duplicate_orders_only_without_idempotency() {
    let dup = |idem| {
        let r = simulate(meshed(2, mesh(64, 64, 2, 1), idem), 50, 1000, 1000);
        assert!(!r.summary.truncated);
        summary(&r)
            .checks
            .iter()
            .find(|c| c.id == CheckId::DuplicateOrders)
            .unwrap()
            .value
    };
    assert!(dup(false) > 0.0);
    assert_eq!(dup(true), 0.0);
}

#[test]
fn retry_budget_caps_retries() {
    let r = simulate(
        reset(meshed(4, mesh(64, 64, 3, 0), true), "stock_store"),
        2000,
        1000,
        1000,
    );
    let retries = r.counters[r#"mesh_retries_total{box="mesh"}"#];
    assert!(retries > 0 && retries < 2000 * 3, "{retries}");
}

#[test]
fn outlier_ejection_capped() {
    let r = simulate(
        reset(meshed(10, mesh(64, 64, 0, 0), true), "checkout"),
        500,
        1000,
        5000,
    );
    assert!(r.counters[r#"mesh_ejections_total{box="mesh"}"#] >= 1);
    assert_eq!(r.engine.model().max_concurrent_ejections(), 1);
}

#[test]
fn sidecar_cpu_dilutes_resource_metric() {
    let first_up = |source: &str| {
        let mut m = mesh(64, 64, 0, 0);
        set(&mut m, "/sidecar/cpu_request_millis", json!(2000));
        set(&mut m, "/sidecar/cpu_limit_millis", json!(2000));
        let mut d = meshed(2, m, true);
        common::set_box(&mut d, "dep", "/cpu_limit_millis", json!(1000));
        set(
            &mut d,
            "/boxes/1/app_time",
            json!({"kind":"constant","ns":8000000}),
        );
        push_box(
            &mut d,
            json!({"id":"hpa","kind":"autoscaler","min_replicas":2,"max_replicas":20,
            "metric":{"kind":"cpu","target_pct":70,"source":source},"scale_down_window_ms":300000}),
        );
        push_link(&mut d, "hpa", "dep", "scales");
        k8s(&simulate(d, 40000, 10000000, 60000))
            .scale_events
            .first()
            .map(|e| e.t_ns)
    };
    let container = first_up("container_resource").expect("app CPU should trigger scale-up");
    assert!(first_up("resource").is_none_or(|t| t > container));
}

#[test]
fn gateway_deadline_ignores_late_responses() {
    let mut d = base();
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":50000000}),
    );
    let r = simulate(with_gateway(d, 20, 0, 0), 10, 100, 100);
    assert_eq!(
        r.counters[r#"errors_total{box="checkout",code="gateway_timeout"}"#],
        10
    );
    assert_eq!(
        r.counters
            .get(r#"requests_total{box="buyers",outcome="ok"}"#),
        None
    );
    assert!(r.engine.model().stock_view(0).orders_created > 0);
}

#[test]
fn client_gateway_and_mesh_retries_stack() {
    let mut m = mesh(64, 64, 1, 0);
    set(&mut m, "/outlier/enabled", json!(false));
    let d = reset(with_gateway(meshed(2, m, true), 5000, 1, 0), "checkout");
    let mut s = scenario(10, 100, 100);
    set(
        &mut s,
        "/buyers/retry",
        json!({"max_attempts":2,"backoff":{"kind":"none"}}),
    );
    let r = run(&request(d, s, "000000000000002a", 30_000));
    assert_eq!(
        r.engine.model().replica_requests().iter().sum::<u64>(),
        10 * 2 * 2 * 2
    );
}

#[test]
fn gateways_separated_by_a_load_balancer_retry_independently() {
    let mut d = with_gateway(base(), 5000, 1, 0);
    let link = d["links"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|l| l["from"] == "gw")
        .unwrap();
    link["to"] = json!("lb");
    push_box(
        &mut d,
        json!({"id":"lb","kind":"load_balancer","algorithm":"round_robin"}),
    );
    push_box(
        &mut d,
        json!({"id":"inner","kind":"gateway","timeout_ms":5000,
        "retry":{"retries":2,"per_try_timeout_ms":0,"backoff":{"kind":"none"}}}),
    );
    push_link(&mut d, "lb", "inner", "http");
    push_link(&mut d, "inner", "checkout", "http");
    let r = simulate(reset(d, "checkout"), 10, 100, 100);
    assert_eq!(
        r.engine.model().replica_requests().iter().sum::<u64>(),
        10 * 2 * 3
    );
}

#[test]
fn gateway_deadline_cancels_a_queued_mesh_retry() {
    let mut m = mesh(64, 64, 1, 0);
    set(
        &mut m,
        "/retry/backoff",
        json!({"kind":"exponential","base_ms":100,"cap_ms":100}),
    );
    let r = simulate(
        reset(with_gateway(meshed(2, m, true), 20, 0, 0), "checkout"),
        2,
        100,
        1,
    );
    assert_eq!(
        r.counters[r#"errors_total{box="checkout",code="gateway_timeout"}"#],
        2
    );
    assert_eq!(r.counters.get(r#"mesh_retries_total{box="mesh"}"#), None);
    assert_eq!(r.engine.model().replica_requests().iter().sum::<u64>(), 2);
}
