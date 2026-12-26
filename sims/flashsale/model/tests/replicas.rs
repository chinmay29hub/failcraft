//! D11: async read replicas apply committed stock-row changes in order after a lag, and the
//! checkout's `stock_check` pre-check reads the primary (exact) or a lagging replica (false
//! sold-outs after payment-failure restores).

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

fn replicated(lag: Value) -> Value {
    let mut b = pg_box("db", json!({"kind":"conditional_update"}), "read_committed");
    b["replication"] = json!({"kind":"async","replicas":1,"lag":lag});
    b
}

/// Payments take 1 s and half of them fail, on a wide checkout (64 threads and connections),
/// so many units are still held when the primary first reads 0 and come back by restores
/// while a 500 ms replica still shows 0. (The brief's 1 ms payments on 4 threads restore
/// within a few ms of each dip, so no pre-check ever lands in one; see the Task 12 report.)
fn checked(store: Value, check: &str) -> Run {
    let mut d = with_pay(
        design(
            vec![buyers(), checkout_box("checkout"), store],
            &[
                ("buyers", "checkout", "http"),
                ("checkout", "db", "stock_store"),
            ],
        ),
        1_000_000_000,
        0.5,
        2000,
    );
    for (ptr, x) in wide() {
        set(&mut d, ptr, x);
    }
    set(&mut d, "/boxes/1/stock_check", json!(check));
    run(&request(
        d,
        scenario(400, 50, 4000),
        "000000000000002a",
        60_000,
    ))
}

#[test]
fn replica_precheck_undersells_after_restores() {
    let s = summary(&checked(
        replicated(json!({"kind":"constant","ns":500_000_000})),
        "replica",
    ));
    let c = &s.checks[1];
    assert!(c.value > 0.0);
    let read = s
        .witness_events
        .iter()
        .find(|e| e.id == c.witnesses[0][0])
        .unwrap();
    assert_eq!(read.box_id.as_str(), "db");
}

#[test]
fn primary_precheck_is_exact() {
    assert_eq!(
        summary(&checked(
            replicated(json!({"kind":"constant","ns":500_000_000})),
            "primary"
        ))
        .checks[1]
            .status,
        CheckStatus::Pass
    );
}

#[test]
fn lag_gauge_and_in_order_applies() {
    let r = checked(
        replicated(json!({"kind":"constant","ns":500_000_000})),
        "replica",
    );
    assert_eq!(
        gauge_last(&r, r#"replica_lag_ns{box="db"}"#),
        Some(500_000_000.0)
    );
    let e = checked(
        replicated(json!({"kind":"exponential","mean_ns":50_000_000})),
        "replica",
    );
    assert_eq!(
        e.engine.model().replica_value(0, 0, 0),
        e.engine.model().stock_view(0).row_value
    );
}

#[test]
fn no_replication_registers_no_gauge() {
    let r = store_run(
        pg_box("db", json!({"kind":"conditional_update"}), "read_committed"),
        50,
        10,
        100,
    );
    assert!(
        r.buckets
            .iter()
            .all(|b| !b.gauges.keys().any(|k| k.starts_with("replica_lag_ns")))
    );
}

/// Ruling P2b-7: a zero lag applies inline, so the replica reads like the primary.
#[test]
fn zero_lag_replica_reads_like_the_primary() {
    let r = checked(replicated(json!({"kind":"constant","ns":0})), "replica");
    assert_eq!(summary(&r).checks[1].status, CheckStatus::Pass);
    assert_eq!(gauge_last(&r, r#"replica_lag_ns{box="db"}"#), Some(0.0));
    let m = r.engine.model();
    assert_eq!(m.replica_value(0, 0, 0), m.stock_view(0).row_value);
}

/// Sync replication: the commit waits for the ack, so replica reads are never stale (the async
/// run with the same lag undersells) and the commit is slower by about one lag.
#[test]
fn sync_replica_reads_are_never_stale_but_commits_wait() {
    let lag = json!({"kind":"constant","ns":500_000_000});
    let mut sync = replicated(lag.clone());
    sync["replication"]["kind"] = json!("sync");
    let (a, s) = (
        checked(replicated(lag), "replica"),
        checked(sync, "replica"),
    );
    assert_eq!(summary(&a).checks[1].status, CheckStatus::Fail);
    assert_eq!(summary(&s).checks[1].status, CheckStatus::Pass);
    assert!(summary(&s).latency.p50_ns >= summary(&a).latency.p50_ns + 400_000_000);
    let m = s.engine.model();
    assert_eq!(m.replica_value(0, 0, 0), m.stock_view(0).row_value);
}

/// Patroni failover on a replicated Postgres stock store (D21): the primary is gone for
/// 10-30 s, then replica 0 takes over. Async loses the writes it had not applied; sync none.
fn failover_run(kind: &str, lag_ns: u64) -> Run {
    let mut store = replicated(json!({"kind":"constant","ns":lag_ns}));
    store["replication"]["kind"] = json!(kind);
    let mut s = scenario(2000, 2000, 100_000);
    s["faults"] = json!([{"at_ms": 5000, "target": "stock_store", "kind": {"kind": "failover"}}]);
    let d = with_pay(store_design(store), 20_000_000, 0.0, 2000);
    run(&request(d, s, "000000000000002a", 130_000))
}

#[test]
fn async_postgres_failover_loses_the_unreplicated_tail() {
    let r = failover_run("async", 300_000_000);
    let m = r.engine.model();
    assert!(m.stock_view(0).lost_updates > 0);
    // the counter is the lost updates of every SKU
    assert_eq!(
        counter(&r, r#"failover_lost_writes_total{box="db"}"#),
        m.stock_view(0).lost_updates
    );
    // the primary is down 10-30 s from 5 s: nothing confirms in between
    let confirmed = |lo: usize, hi: usize| -> u64 {
        r.buckets[lo * 10..hi * 10]
            .iter()
            .map(|b| {
                b.counters
                    .get(r#"orders_confirmed_total{sku="sku-0"}"#)
                    .copied()
                    .unwrap_or(0)
            })
            .sum()
    };
    assert_eq!(confirmed(7, 14), 0); // after the in-flight tail, inside the window
    assert!(confirmed(40, 100) > 0); // the promoted replica serves again
}

#[test]
fn sync_postgres_failover_loses_nothing() {
    let r = failover_run("sync", 300_000_000);
    assert_eq!(r.engine.model().stock_view(0).lost_updates, 0);
    assert_eq!(counter(&r, r#"failover_lost_writes_total{box="db"}"#), 0);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
}

#[test]
fn postgres_failover_needs_replicas() {
    let mut s = scenario(10, 10, 100);
    s["faults"] = json!([{"at_ms": 10, "target": "stock_store", "kind": {"kind": "failover"}}]);
    let d = store_design(pg_box(
        "db",
        json!({"kind":"conditional_update"}),
        "read_committed",
    ));
    let err = try_build(&request(d, s, "000000000000002a", 1000)).map(|_| ());
    assert!(err.is_err_and(|e| e.contains("replicated postgres")));
}

#[test]
fn postgres_flow_failover_is_a_20s_outage() {
    let mut s = scenario(4000, 4000, 100_000);
    s["faults"] = json!([{"at_ms": 5000, "target": "stock_store", "kind": {"kind": "failover"}}]);
    let mut store = replicated(json!({"kind":"constant","ns":1_000_000}));
    store["replication"]["replicas"] = json!(1);
    let r = run_flow(&flow_request(store_design(store), s, 130_000));
    let in_window = |lo: usize, hi: usize| -> u64 {
        r.buckets[lo * 10..hi * 10]
            .iter()
            .map(|b| {
                b.counters
                    .get(r#"orders_confirmed_total{sku="sku-0"}"#)
                    .copied()
                    .unwrap_or(0)
            })
            .sum()
    };
    assert!(in_window(0, 5) > 0);
    assert_eq!(in_window(7, 24), 0); // down 5 s .. 25 s
    assert!(in_window(27, 100) > 0);
}

/// The flow counts the writes the promoted replica had not applied as the stock change still in
/// its lag line; the exact engine counts them one by one.
#[test]
fn postgres_flow_failover_lost_writes_match_exact() {
    let mut store = replicated(json!({"kind":"constant","ns":300_000_000}));
    store["replication"]["kind"] = json!("async");
    let mut s = scenario(20_000, 20_000, 100_000);
    s["faults"] = json!([{"at_ms": 5000, "target": "stock_store", "kind": {"kind": "failover"}}]);
    let d = with_pay(store_design(store), 20_000_000, 0.0, 2000);
    let id = r#"failover_lost_writes_total{box="db"}"#;
    let exact = counter(
        &run(&request(d.clone(), s.clone(), "000000000000002a", 130_000)),
        id,
    );
    let flow = run_flow(&flow_request(d, s, 130_000)).counters[id];
    let (e, f) = (exact as f64, flow as f64);
    assert!(e > 0.0 && f > e * 0.5 && f < e * 2.0, "exact {e} flow {f}");
}
