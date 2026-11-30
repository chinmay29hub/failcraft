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
