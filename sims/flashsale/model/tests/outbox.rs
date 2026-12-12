mod common;

use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

use common::{Run, counter, gauge_last, go, max_gauge, outbox_design, scenario, summary};

fn polling(ms: u32) -> Value {
    json!({"kind": "polling", "interval_ms": ms, "batch": 100})
}

fn commits(r: &Run) -> u64 {
    counter(r, r#"requests_total{box="db",outcome="commit"}"#)
}

#[test]
fn polling_relay_publishes_every_order_once() {
    let r = go(
        outbox_design(polling(100), 0.0),
        scenario(400, 100, 200),
        60_000,
    );
    let created = r.engine.model().stock_view(0).orders_created;
    assert_eq!(counter(&r, r#"published_total{box="relay"}"#), created);
    assert_eq!(summary(&r).checks[4].status, CheckStatus::Pass);
    assert_eq!(gauge_last(&r, r#"outbox_pending{box="relay"}"#), Some(0.0));
}

#[test]
fn poll_interval_trades_db_load_for_latency() {
    let fast = go(
        outbox_design(polling(10), 0.0),
        scenario(400, 100, 200),
        60_000,
    );
    let slow = go(
        outbox_design(polling(1000), 0.0),
        scenario(400, 100, 200),
        60_000,
    );
    assert!(commits(&fast) > commits(&slow));
}

#[test]
fn relay_crash_republishes_and_idempotent_workers_absorb_it() {
    let r = go(
        outbox_design(polling(100), 0.5),
        scenario(400, 100, 200),
        60_000,
    );
    assert!(counter(&r, r#"requests_total{box="worker",outcome="duplicate"}"#) > 0);
    let s = summary(&r);
    assert_eq!(
        (s.checks[2].status, s.checks[4].status),
        (CheckStatus::Pass, CheckStatus::Pass)
    );
}

#[test]
fn cdc_publishes_after_lag_without_polling_load() {
    let cdc = go(
        outbox_design(
            json!({"kind": "cdc", "lag": {"kind": "constant", "ns": 50_000_000}}),
            0.0,
        ),
        scenario(400, 100, 200),
        60_000,
    );
    let poll = go(
        outbox_design(polling(10), 0.0),
        scenario(400, 100, 200),
        60_000,
    );
    assert!(commits(&cdc) < commits(&poll));
    assert!(max_gauge(&cdc, r#"wal_retained_rows{box="relay"}"#) > 0.0);
}
