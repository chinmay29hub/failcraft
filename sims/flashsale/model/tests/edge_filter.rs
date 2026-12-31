mod common;

use common::{
    base_scenario, counter, edge_design, flow_request, go, request, run, run_flow, summary,
    with_bots,
};
use serde_json::{Value, json};

fn bots_cfg(adapt: bool) -> Value {
    json!({
        "count": 20,
        "accounts_per_bot": 25,
        "arrival": {"kind": "spike", "window_ms": 100},
        "attempts_per_account": 3,
        "gap": {"kind": "constant", "ns": 50_000_000},
        "solve_prob": 0.3,
        "adapt": adapt
    })
}

fn filter_box(detect: f64, fp: f64, action: Value) -> Value {
    json!({
        "id": "filter",
        "kind": "bot_filter",
        "inspect_time": {"kind": "constant", "ns": 1_000_000},
        "detect_prob": detect,
        "false_positive_prob": fp,
        "action": action
    })
}

#[test]
fn filter_catches_bots_and_blocks_some_humans() {
    let d = edge_design(&[filter_box(0.9, 0.02, json!({"kind": "deny"}))]);
    let (d, s) = with_bots(d, base_scenario(), "filter", bots_cfg(false));
    let r = run(&request(d, s, "000000000000002a", 30_000));
    let blocked_bots = counter(&r, r#"blocked_total{box="filter",who="bot"}"#);
    let blocked_humans = counter(&r, r#"blocked_total{box="filter",who="human"}"#);
    assert!(blocked_bots > 0, "expected blocked bots > 0");
    assert!(
        (20..=60).contains(&blocked_humans),
        "expected blocked humans in 20..=60, got {blocked_humans}"
    );
}

#[test]
fn challenge_abandonment_drops_humans() {
    let d = edge_design(&[filter_box(
        0.9,
        0.2,
        json!({
            "kind": "challenge",
            "abandon_prob": 0.5,
            "solve_time": {"kind": "constant", "ns": 500_000_000}
        }),
    )]);
    let (d, s) = with_bots(d, base_scenario(), "filter", bots_cfg(true));
    let r = run(&request(d, s, "000000000000002a", 30_000));
    let abandoned = counter(&r, r#"abandoned_total{box="filter"}"#);
    assert!(
        (140..=260).contains(&abandoned),
        "expected abandoned in 140..=260, got {abandoned}"
    );
}

#[test]
fn adaptive_bots_rotate_accounts() {
    let run_adapt = |adapt| {
        let d = edge_design(&[filter_box(0.5, 0.0, json!({"kind": "deny"}))]);
        let (d, s) = with_bots(d, base_scenario(), "filter", bots_cfg(adapt));
        let r = run(&request(d, s, "000000000000002a", 30_000));
        counter(&r, r#"bot_orders_confirmed_total{sku="sku-0"}"#)
    };
    let with_adapt = run_adapt(true);
    let without_adapt = run_adapt(false);
    assert!(
        with_adapt >= without_adapt,
        "expected adaptive ({with_adapt}) >= non-adaptive ({without_adapt})"
    );
}

#[test]
fn tarpit_slows_flagged() {
    let d = edge_design(&[filter_box(
        0.9,
        1.0,
        json!({"kind": "tarpit", "delay_ms": 500}),
    )]);
    let r = go(d, base_scenario(), 30_000);
    let p50 = summary(&r).latency.p50_ns;
    assert!(
        p50 >= 500_000_000,
        "expected latency p50 >= 500ms, got {p50}"
    );
}

/// A denied human waits for the 1 ms inspection that flagged them, as gate/botfilter.go does.
#[test]
fn blocked_reply_waits_for_the_inspection() {
    let d = edge_design(&[filter_box(0.9, 1.0, json!({"kind": "deny"}))]);
    let mut req = flow_request(d, base_scenario(), 30_000);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (engine, s) in [("exact", &exact.summary), ("flow", &flow.summary)] {
        let p50 = s.sim_summary["latency"]["p50_ns"].as_u64().unwrap();
        assert!((1_000_000..1_100_000).contains(&p50), "{engine} p50 {p50}");
    }
}
