mod common;

use common::{
    base_scenario, counter, edge_design, flow_request, go, push_box, push_link, request, run,
    run_flow, set, with_bots,
};
use serde_json::{Value, json};

fn limiter_box(retry_after_ms: Option<u32>, scope: Value) -> Value {
    let mut b = json!({
        "id": "limiter",
        "kind": "rate_limiter",
        "algorithm": "token_bucket",
        "rate_per_s": if scope["kind"] == "per_client" { 1 } else { 50 },
        "burst": if scope["kind"] == "per_client" { 1 } else { 50 },
        "window_ms": 1000,
        "scope": scope,
        "on_backend_down": "fail_open",
        "backend_rtt": {"kind": "constant", "ns": 0}
    });
    if let Some(ms) = retry_after_ms {
        b["retry_after_ms"] = json!(ms);
    }
    b
}

fn peak_bucket_after(r: &common::Run, after_ns: u64) -> u64 {
    r.buckets
        .iter()
        .filter(|b| b.start_ns >= after_ns)
        .map(|b| {
            b.counters
                .iter()
                .filter(|(k, _)| k.starts_with(r#"requests_total{box="limiter","#))
                .map(|(_, &v)| v)
                .sum::<u64>()
        })
        .max()
        .unwrap_or(0)
}

#[test]
fn retry_after_wave_is_synchronized_and_bounded() {
    let make = |retry_after_ms| {
        let d = edge_design(&[limiter_box(retry_after_ms, json!({"kind": "global"}))]);
        let mut s = base_scenario();
        set(
            &mut s,
            "/buyers/arrival",
            json!({"kind": "spike", "window_ms": 200}),
        );
        go(d, s, 60_000)
    };
    let with_ra = make(Some(1000));
    let without_ra = make(None);

    let o = with_ra.engine.model().outcome_counts();
    assert!(o.throttled > 0, "expected throttled buyers");
    assert!(!with_ra.summary.truncated);
    assert_eq!(o.unresolved_attempts, 0);

    let peak_ra = peak_bucket_after(&with_ra, 1_000_000_000);
    let peak_no_ra = peak_bucket_after(&without_ra, 1_000_000_000);
    assert!(
        peak_ra >= peak_no_ra * 2,
        "expected synchronized Retry-After wave ({peak_ra}) >= 2x full-jitter ({peak_no_ra})"
    );
}

#[test]
fn per_client_limit_does_not_stop_multi_account_bots() {
    let d = edge_design(&[limiter_box(None, json!({"kind": "per_client"}))]);
    let s = base_scenario();
    let bots = json!({
        "count": 20,
        "accounts_per_bot": 25,
        "arrival": {"kind": "spike", "window_ms": 200},
        "gap": {"kind": "constant", "ns": 1_000_000},
        "attempts_per_account": 1,
        "solve_prob": 0.3,
        "adapt": false
    });
    let (d, s) = with_bots(d, s, "limiter", bots);
    let r = run(&request(d, s, "000000000000002a", 30_000));
    assert!(counter(&r, r#"bot_orders_confirmed_total{sku="sku-0"}"#) > 0);
}

/// A 429 from a limiter whose counter lives in Valkey crosses that backend, as an allowed
/// request does.
#[test]
fn throttled_reply_crosses_the_shared_backend() {
    let mut limiter = limiter_box(None, json!({"kind": "global"}));
    limiter["rate_per_s"] = json!(1);
    limiter["burst"] = json!(1);
    limiter["backend_rtt"] = json!({"kind": "constant", "ns": 5_000_000});
    let mut d = edge_design(&[limiter]);
    push_box(
        &mut d,
        json!({"id": "backend", "kind": "cache_kv", "flavor": "valkey",
               "cmd_time": {"kind": "constant", "ns": 20_000},
               "script_time": {"kind": "constant", "ns": 50_000},
               "strategy": {"kind": "lua_reservation"}}),
    );
    push_link(&mut d, "limiter", "backend", "ratelimit_backend");
    let mut req = flow_request(d, base_scenario(), 30_000);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (engine, s) in [("exact", &exact.summary), ("flow", &flow.summary)] {
        let p50 = s.sim_summary["latency"]["p50_ns"].as_u64().unwrap();
        assert!((5_000_000..5_100_000).contains(&p50), "{engine} p50 {p50}");
    }
}
