//! `order_saga`: the saga's retry policy replaces the checkout's `payment_retry`, an order whose
//! payment retries run out is cancelled (stock restored), and the saga counts both.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

fn retry(n: u32, backoff: Value) -> Value {
    json!({"max_attempts": n, "backoff": backoff})
}

/// `with_pay(tiny(conditional_update))` where `checkout` pays through a saga box `saga`.
fn saga_design(pay_error_prob: f64, saga_retry: Value) -> Value {
    let mut d = with_pay(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        100_000_000,
        0.0,
        2000,
    );
    set(&mut d, "/boxes/3/error_prob", json!(pay_error_prob));
    drop_link(&mut d, "checkout", "pay");
    push_box(
        &mut d,
        json!({"id": "saga", "kind": "order_saga", "retry": saga_retry}),
    );
    push_link(&mut d, "checkout", "saga", "saga");
    push_link(&mut d, "saga", "pay", "payment_provider");
    d
}

fn drop_link(d: &mut Value, from: &str, to: &str) {
    d["links"]
        .as_array_mut()
        .unwrap()
        .retain(|l| !(l["from"] == from && l["to"] == to));
}

fn saga_run(d: Value) -> Run {
    run(&request(
        d,
        scenario(20, 10, 100),
        "000000000000002a",
        60_000,
    ))
}

fn rejected(d: Value) -> String {
    try_build(&request(d, scenario(20, 10, 100), "000000000000002a", 1000))
        .err()
        .expect("design must be rejected")
}

#[test]
fn exhausted_retries_cancel_the_order_and_restore_stock() {
    let r = saga_run(saga_design(
        1.0,
        retry(3, json!({"kind": "fixed", "ms": 10})),
    ));
    let orders = r.engine.model().stock_view(0).orders_created;
    assert!(orders > 0);
    assert_eq!(counter(&r, r#"retries_total{box="saga"}"#), 2 * orders);
    assert_eq!(counter(&r, r#"compensations_total{box="saga"}"#), orders);
    assert_eq!(counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#), 0);
    assert_eq!(r.engine.model().stock_view(0).true_remaining, 10);
    assert_eq!(summary(&r).checks[4].status, CheckStatus::Pass);
}

#[test]
fn a_healthy_provider_needs_no_retries_or_compensation() {
    let r = saga_run(saga_design(
        0.0,
        retry(3, json!({"kind": "fixed", "ms": 10})),
    ));
    assert_eq!(counter(&r, r#"retries_total{box="saga"}"#), 0);
    assert_eq!(counter(&r, r#"compensations_total{box="saga"}"#), 0);
    assert_eq!(counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#), 10);
}

#[test]
fn saga_retry_policy_is_the_checkouts_payment_retry() {
    let saga = saga_run(saga_design(
        0.5,
        retry(4, json!({"kind": "fixed", "ms": 10})),
    ));
    let mut d = with_pay(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        100_000_000,
        0.0,
        2000,
    );
    set(&mut d, "/boxes/3/error_prob", json!(0.5));
    set(
        &mut d,
        "/boxes/1/payment_retry",
        retry(4, json!({"kind": "fixed", "ms": 10})),
    );
    let plain = run(&request(
        d,
        scenario(20, 10, 100),
        "000000000000002a",
        60_000,
    ));
    for id in [
        r#"orders_confirmed_total{sku="sku-0"}"#,
        r#"requests_total{box="pay",outcome="replay"}"#,
        r#"requests_total{box="pay",outcome="error"}"#,
    ] {
        assert_eq!(counter(&saga, id), counter(&plain, id), "{id}");
    }
}

#[test]
fn flow_agrees_with_exact_on_a_down_provider() {
    let d = saga_design(1.0, retry(3, json!({"kind": "fixed", "ms": 10})));
    let f = run_flow(&flow_request(d, scenario(20, 10, 100), 60_000));
    let c = |id: &str| f.counters.get(id).copied().unwrap_or(0);
    assert_eq!(c(r#"orders_confirmed_total{sku="sku-0"}"#), 0);
    // fluid counters carry fractions: within one order of the exact 20 and 40
    assert!(c(r#"compensations_total{box="saga"}"#).abs_diff(20) <= 1);
    assert!(c(r#"retries_total{box="saga"}"#).abs_diff(40) <= 2);
}

#[test]
fn invalid_saga_designs_are_rejected() {
    let jitter = rejected(saga_design(
        0.0,
        retry(
            3,
            json!({"kind": "full_jitter", "base_ms": 5, "cap_ms": 50}),
        ),
    ));
    assert!(jitter.contains("no jitter"), "{jitter}");

    let mut d = saga_design(0.0, retry(3, json!({"kind": "none"})));
    set(
        &mut d,
        "/boxes/1/payment_retry",
        retry(2, json!({"kind": "none"})),
    );
    assert!(rejected(d).contains("payment_retry must stay at its default"));

    let mut d = saga_design(0.0, retry(3, json!({"kind": "none"})));
    push_link(&mut d, "checkout", "pay", "payment_provider");
    assert!(rejected(d).contains("pick one"));

    let mut d = saga_design(0.0, retry(3, json!({"kind": "none"})));
    drop_link(&mut d, "saga", "pay");
    assert!(rejected(d).contains("exactly one payment_provider link"));

    let mut d = saga_design(0.0, retry(3, json!({"kind": "none"})));
    drop_link(&mut d, "checkout", "saga");
    assert!(rejected(d).contains("needs a checkout saga link"));

    let mut d = saga_design(0.0, retry(3, json!({"kind": "none"})));
    set(&mut d, "/boxes/4/retry", retry(0, json!({"kind": "none"})));
    assert!(rejected(d).contains("max_attempts"));
}

#[test]
fn a_provider_outage_makes_the_saga_retry_and_orders_settle_afterwards() {
    let d = saga_design(0.0, retry(8, json!({"kind": "fixed", "ms": 300})));
    let mut s = scenario(30, 10, 500);
    s["faults"] = json!([{
        "at_ms": 0, "target": "payment_provider", "kind": {"kind": "down", "duration_ms": 1000}
    }]);
    for engine in ["exact", "flow"] {
        let mut req = request(d.clone(), s.clone(), "000000000000002a", 60_000);
        let (retries, confirmed, comp) = if engine == "exact" {
            let r = run(&req);
            assert_eq!(summary(&r).checks[4].status, CheckStatus::Pass);
            (
                counter(&r, r#"retries_total{box="saga"}"#),
                counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#),
                counter(&r, r#"compensations_total{box="saga"}"#),
            )
        } else {
            req.engine = failcraft_schema::EngineKind::Flow;
            let r = run_flow(&req);
            let c = |id: &str| r.counters.get(id).copied().unwrap_or(0);
            (
                c(r#"retries_total{box="saga"}"#),
                c(r#"orders_confirmed_total{sku="sku-0"}"#),
                c(r#"compensations_total{box="saga"}"#),
            )
        };
        assert!(retries > 0, "{engine}: no retries");
        // the fluid engine may leave one unit of the 10 unsold
        assert!(
            confirmed.abs_diff(10) <= 1,
            "{engine}: {confirmed} confirmed"
        );
        assert!(comp < 30, "{engine}: {comp} compensations");
    }
}
