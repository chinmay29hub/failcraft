mod common;
use common::*;
use serde_json::{Value, json};

#[allow(clippy::too_many_arguments)] // 8 knobs; clippy's limit is 7 and Step 4 runs -D warnings
fn go(
    strategy: Value,
    iso: &str,
    lat_ms: u64,
    fail: f64,
    timeout_ms: u32,
    window_ms: u32,
    buyers: u32,
    stock: u64,
) -> Run {
    let d = with_pay(tiny(strategy, iso), lat_ms * 1_000_000, fail, timeout_ms);
    let mut s = scenario(buyers, stock, 1);
    set(&mut s, "/payment_window_ms", json!(window_ms));
    run(&request(d, s, "000000000000002a", 60_000))
}

#[test]
fn payment_success_confirms_order() {
    let r = go(
        json!({"kind":"conditional_update"}),
        "read_committed",
        100,
        0.0,
        2000,
        900_000,
        1,
        5,
    );
    let (p, s, o) = (
        r.engine.model().payment_view(),
        r.engine.model().stock_view(0),
        r.engine.model().outcome_counts(),
    );
    assert_eq!(
        (
            p.captured,
            p.orders_confirmed,
            s.confirmed,
            s.row_value,
            s.true_remaining,
            o.ok
        ),
        (1, 1, 1, 4, 4, 1)
    );
}

#[test]
fn payment_failure_cancels_and_restores() {
    for st in [
        json!({"kind":"naive_rmw"}),
        json!({"kind":"select_for_update"}),
        json!({"kind":"optimistic","max_retries":3}),
        json!({"kind":"conditional_update"}),
    ] {
        let r = go(st, "read_committed", 100, 1.0, 2000, 900_000, 1, 5);
        let (p, s, o) = (
            r.engine.model().payment_view(),
            r.engine.model().stock_view(0),
            r.engine.model().outcome_counts(),
        );
        assert_eq!(
            (
                p.failed,
                p.orders_cancelled,
                s.confirmed,
                s.row_value,
                s.true_remaining,
                o.payment_failed
            ),
            (1, 1, 0, 5, 5, 1)
        );
    }
}

#[test]
fn payment_timeout_late_capture_is_recorded() {
    let p = late_capture_run().engine.model().payment_view();
    assert_eq!(
        (
            p.timed_out,
            p.late_captures,
            p.orders_cancelled,
            p.orders_confirmed
        ),
        (1, 1, 1, 0)
    );
}

#[test]
fn payment_window_shorter_than_timeout_wins() {
    let p = go(
        json!({"kind":"conditional_update"}),
        "read_committed",
        30,
        0.0,
        50,
        20,
        1,
        5,
    )
    .engine
    .model()
    .payment_view();
    assert_eq!((p.timed_out, p.late_captures), (1, 1));
}

#[test]
fn restores_always_land() {
    let r = go(
        json!({"kind":"naive_rmw"}),
        "repeatable_read",
        5,
        1.0,
        2000,
        900_000,
        100,
        1000,
    );
    let (p, s, o) = (
        r.engine.model().payment_view(),
        r.engine.model().stock_view(0),
        r.engine.model().outcome_counts(),
    );
    assert!(!r.summary.truncated);
    assert_eq!(o.unresolved_attempts, 0);
    assert_eq!(p.orders_cancelled, s.orders_created);
    assert_eq!((s.row_value, s.true_remaining), (1000, 1000));
}
