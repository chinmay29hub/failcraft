//! D15: the full payment flows on a sync checkout (stored 500s, 429s, unknown outcome,
//! pending with status checks and webhooks, late authorization, delayed capture, refunds).

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

/// `with_pay(tiny(conditional_update, read_committed), 100 ms constant, fail 0, timeout 2000)`
/// with `pay` patches at `/boxes/3/<key>` and `checkout` patches at `/boxes/1/<key>`, run 60 s on
/// `scen` with seed `…2a`.
fn paid(pay: &[(&str, Value)], checkout: &[(&str, Value)], scen: Value) -> Run {
    let mut d = with_pay(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        100_000_000,
        0.0,
        2000,
    );
    for (key, v) in pay {
        set(&mut d, &format!("/boxes/3/{key}"), v.clone());
    }
    for (key, v) in checkout {
        set(&mut d, &format!("/boxes/1/{key}"), v.clone());
    }
    run(&request(d, scen, "000000000000002a", 60_000))
}

fn retry(n: u32, backoff: Value) -> Value {
    json!({"max_attempts": n, "backoff": backoff})
}

fn pom(r: &Run) -> CheckStatus {
    summary(r).checks[4].status
}

#[test]
fn stored_500s_replay_until_retries_run_out() {
    let r = paid(
        &[("error_prob", json!(1.0))],
        &[("payment_retry", retry(3, json!({"kind":"fixed","ms":10})))],
        scenario(20, 10, 100),
    );
    let orders = r.engine.model().stock_view(0).orders_created;
    assert_eq!(pay_counter(&r, "replay"), 2 * orders);
    assert_eq!(r.engine.model().stock_view(0).true_remaining, 10);
    assert_eq!(pom(&r), CheckStatus::Pass);
}

#[test]
fn rate_limited_429s_are_retried_not_stored() {
    let r = paid(
        &[("rate_limit_per_s", json!(10))],
        &[(
            "payment_retry",
            retry(5, json!({"kind":"full_jitter","base_ms":100,"cap_ms":1000})),
        )],
        scenario(200, 200, 100),
    );
    assert!(pay_counter(&r, "rate_limited") > 0 && r.engine.model().stock_view(0).confirmed > 10);
}

#[test]
fn unknown_outcome_resolves_by_retrying_the_same_key() {
    let r = paid(
        &[("unknown_outcome_prob", json!(1.0))],
        &[("payment_retry", retry(2, json!({"kind":"none"})))],
        scenario(20, 10, 100),
    );
    assert!(pay_counter(&r, "unknown") > 0);
    assert_eq!(
        (r.engine.model().stock_view(0).confirmed, pom(&r)),
        (10, CheckStatus::Pass)
    );
}

#[test]
fn unknown_outcome_without_retry_leaves_a_capture_on_a_cancelled_order() {
    let r = paid(
        &[("unknown_outcome_prob", json!(1.0))],
        &[],
        scenario(20, 10, 100),
    );
    let s = summary(&r);
    assert_eq!(s.checks[4].status, CheckStatus::Fail);
    let w = &s.checks[4].witnesses[0];
    assert_eq!(
        (
            kind_name(&s.witness_events, w[0]),
            kind_name(&s.witness_events, w[1])
        ),
        ("order_created", "payment_captured")
    );
}

#[test]
fn pending_answers_pending_then_settles_by_webhook() {
    let r = paid(
        &[
            (
                "pending",
                json!({"kind":"on","prob":1.0,"settle":{"kind":"constant","ns":1_000_000_000},"settle_fail_prob":0.0,
                   "status_check":{"first_after_ms":60000,"interval_ms":60000,"max_checks":1}}),
            ),
            (
                "webhooks",
                json!({"kind":"on","delay":{"kind":"constant","ns":100_000_000},"duplicate_prob":0.0,
                   "late_auth_prob":0.0,"late_auth_delay":{"kind":"constant","ns":0}}),
            ),
        ],
        &[],
        scenario(20, 10, 100),
    );
    assert_eq!(
        counter(&r, r#"requests_total{box="buyers",outcome="pending"}"#),
        10
    );
    assert_eq!(
        (r.engine.model().stock_view(0).confirmed, pom(&r)),
        (10, CheckStatus::Pass)
    );
}

#[test]
fn duplicate_out_of_order_webhooks_are_no_ops() {
    let r = paid(
        &[
            (
                "pending",
                json!({"kind":"on","prob":1.0,"settle":{"kind":"constant","ns":1_000_000_000},"settle_fail_prob":0.5,
                   "status_check":{"first_after_ms":60000,"interval_ms":60000,"max_checks":1}}),
            ),
            (
                "webhooks",
                json!({"kind":"on","delay":{"kind":"exponential","mean_ns":500_000_000},"duplicate_prob":1.0,
                   "late_auth_prob":0.0,"late_auth_delay":{"kind":"constant","ns":0}}),
            ),
        ],
        &[],
        scenario(40, 20, 100),
    );
    assert_eq!(pom(&r), CheckStatus::Pass);
    assert_eq!(
        counter(&r, r#"webhooks_total{box="pay"}"#),
        2 * r.engine.model().stock_view(0).orders_created
    );
}

#[test]
fn status_checks_settle_without_webhooks() {
    let r = paid(
        &[(
            "pending",
            json!({"kind":"on","prob":1.0,"settle":{"kind":"constant","ns":2_000_000_000},"settle_fail_prob":0.0,
                   "status_check":{"first_after_ms":1000,"interval_ms":1000,"max_checks":3}}),
        )],
        &[],
        scenario(20, 10, 100),
    );
    assert_eq!(r.engine.model().stock_view(0).confirmed, 10);
}

#[test]
fn late_authorization_is_refunded() {
    let r = paid(
        &[
            ("fail_prob", json!(1.0)),
            (
                "webhooks",
                json!({"kind":"on","delay":{"kind":"constant","ns":100_000_000},"duplicate_prob":0.0,
                   "late_auth_prob":1.0,"late_auth_delay":{"kind":"constant","ns":1_000_000_000}}),
            ),
        ],
        &[],
        scenario(20, 10, 100),
    );
    assert_eq!(
        pay_counter(&r, "refunded"),
        r.engine.model().stock_view(0).orders_created
    );
    assert_eq!(pom(&r), CheckStatus::Pass);
}

#[test]
fn delayed_capture_needs_no_refund_after_a_late_reply() {
    let late = [
        ("latency", json!({"kind":"constant","ns":100_000_000})),
        ("timeout_ms", json!(50)),
    ];
    let mut delayed = late.to_vec();
    delayed.push((
        "capture",
        json!({"kind":"delayed","after_ms":500,"auto_void_ms":1000}),
    ));
    let d = paid(&delayed, &[], scenario(20, 10, 100));
    assert_eq!(
        (pom(&d), pay_counter(&d, "refunded")),
        (CheckStatus::Pass, 0)
    );
    assert_eq!(
        pom(&paid(&late, &[], scenario(20, 10, 100))),
        CheckStatus::Fail
    ); // P2a late capture
}
