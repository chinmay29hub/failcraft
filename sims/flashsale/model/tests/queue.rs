mod common;

use common::{async_design, counter, gauge_last, go, max_gauge, rabbit, scenario, set, summary};
use failcraft_schema::CheckStatus;
use serde_json::json;

#[test]
fn direct_path_answers_ok_on_publish_and_the_worker_creates_orders() {
    let r = go(
        async_design(rabbit(10, 20, true, 100_000)),
        scenario(400, 100, 200),
        60_000,
    );
    let m = r.engine.model();
    assert_eq!(
        (m.outcome_counts().ok, m.stock_view(0).confirmed),
        (100, 100)
    );
    assert_eq!(counter(&r, r#"published_total{box="q"}"#), 100);
    assert_eq!(
        counter(&r, r#"requests_total{box="worker",outcome="ok"}"#),
        100
    );
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
}

#[test]
fn buyers_hear_ok_before_their_order_exists() {
    let s = summary(&go(
        async_design(rabbit(10, 20, true, 100_000)),
        scenario(20, 20, 1000),
        60_000,
    ));
    // under one process_time past the 1 ms client entry hop
    assert!(s.latency.p50_ns < 6_000_000, "{}", s.latency.p50_ns);
}

#[test]
fn slow_workers_build_depth_and_then_drain() {
    let mut d = async_design(rabbit(1, 20, true, 100_000));
    set(&mut d, "/boxes/4/replicas", json!(1));
    set(&mut d, "/boxes/4/concurrency", json!(1));
    set(
        &mut d,
        "/boxes/4/process_time",
        json!({"kind": "constant", "ns": 50_000_000}),
    );
    let r = go(d, scenario(400, 100, 200), 60_000);
    assert!(max_gauge(&r, r#"queue_depth{box="q"}"#) > 50.0);
    assert_eq!(gauge_last(&r, r#"queue_depth{box="q"}"#), Some(0.0));
}

#[test]
fn prefetch_bounds_inflight() {
    let r = go(
        async_design(rabbit(3, 20, true, 100_000)),
        scenario(400, 100, 50),
        60_000,
    );
    assert!(max_gauge(&r, r#"inflight{box="q"}"#) <= 6.0);
}

#[test]
fn memory_alarm_blocks_publishers() {
    let mut d = async_design(rabbit(1, 20, true, 10));
    set(
        &mut d,
        "/boxes/4/process_time",
        json!({"kind": "constant", "ns": 50_000_000}),
    );
    let r = go(d, scenario(200, 100, 50), 60_000);
    assert!(max_gauge(&r, r#"queue_depth{box="q"}"#) <= 10.0);
    assert!(summary(&r).latency.p99_ns > 1_000_000_000);
}

#[test]
fn worker_txn_failure_nacks_and_redelivers_with_floor() {
    // Tight DB connection cap + 1 ms timeout forces worker DB failures, nacks, and redelivery
    // with the 1 ms D16 floor even when deliver_time is 0.
    let mut d = async_design(rabbit(4, 20, true, 100_000));
    set(&mut d, "/boxes/2/max_connections", json!(1));
    set(
        &mut d,
        "/boxes/2/stmt_time",
        json!({"kind": "constant", "ns": 10_000_000}),
    );
    set(
        &mut d,
        "/boxes/3/deliver_time",
        json!({"kind": "constant", "ns": 0}),
    );
    set(&mut d, "/boxes/4/db_timeout_ms", json!(2));
    set(&mut d, "/boxes/4/retry/max_attempts", json!(1));
    let r = go(d, scenario(20, 20, 20), 60_000);
    assert!(counter(&r, r#"requests_total{box="worker",outcome="failed"}"#) > 0);
    assert!(counter(&r, r#"redeliveries_total{box="q"}"#) > 0);
}
