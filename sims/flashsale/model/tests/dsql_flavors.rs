//! P9 distributed-SQL flavours: Vitess's hot-row gate, Cockroach and Spanner's serializable
//! only rules, Spanner's commit wait.

mod common;

use common::*;
use serde_json::{Value, json};

fn dsql(flavor: Value, strategy: Value, isolation: &str) -> Value {
    let mut b = testdata("flashsale/box-defaults.json")["distributed_sql"].clone();
    b["id"] = json!("db");
    b["kind"] = json!("distributed_sql");
    b["flavor"] = flavor;
    b["strategy"] = strategy;
    b["isolation"] = json!(isolation);
    b["stmt_time"] = json!({"kind": "constant", "ns": 500_000});
    b["commit_time"] = json!({"kind": "constant", "ns": 1_000_000});
    b["raft_rtt"] = json!({"kind": "constant", "ns": 2_000_000});
    b
}

fn spanner(wait_ns: u64) -> Value {
    json!({"kind":"spanner","commit_wait":{"kind":"constant","ns":wait_ns}})
}

#[test]
fn vitess_hot_row_protection_rejects_beyond_25() {
    let b = dsql(
        json!({"kind":"vitess"}),
        json!({"kind":"select_for_update"}),
        "read_committed",
    );
    let r = store_run_with(b, 2000, 1000, 100, &wide());
    let rejected = counter(
        &r,
        r#"errors_total{box="checkout",code="hot_row_protection"}"#,
    );
    assert!(rejected > 0, "no rejections");
    assert_eq!(
        summary(&r).checks[0].status,
        failcraft_schema::CheckStatus::Pass
    );
}

#[test]
fn other_flavors_have_no_hot_row_series() {
    let b = dsql(
        json!({"kind":"aurora"}),
        json!({"kind":"select_for_update"}),
        "read_committed",
    );
    let r = store_run_with(b, 200, 100, 100, &wide());
    assert_eq!(
        counter(
            &r,
            r#"errors_total{box="checkout",code="hot_row_protection"}"#
        ),
        0
    );
}

#[test]
fn serializable_only_flavors_reject_other_isolations() {
    for (flavor, name) in [
        (json!({"kind":"cockroachdb"}), "cockroachdb"),
        (spanner(5_000_000), "spanner"),
    ] {
        let b = dsql(
            flavor,
            json!({"kind":"conditional_update"}),
            "read_committed",
        );
        let req = request(
            store_design(b),
            scenario(10, 10, 100),
            "000000000000002a",
            1000,
        );
        let err = try_build(&req).err().expect("rejected");
        assert_eq!(
            err,
            format!("db: isolation read_committed not supported by {name}")
        );
    }
}

#[test]
fn aurora_dsql_is_repeatable_read_only() {
    let b = dsql(
        json!({"kind":"aurora_dsql"}),
        json!({"kind":"naive_rmw"}),
        "repeatable_read",
    );
    let req = request(
        store_design(b),
        scenario(10, 10, 100),
        "000000000000002a",
        1000,
    );
    assert_eq!(
        try_build(&req).err().expect("rejected"),
        "db: strategy naive_rmw not supported by aurora_dsql"
    );
}

#[test]
fn spanner_commit_wait_adds_to_every_commit() {
    let p50 = |wait_ns: u64| {
        let b = dsql(
            spanner(wait_ns),
            json!({"kind":"conditional_update"}),
            "serializable",
        );
        // buyers far apart: no lock contention, so the wait shows in latency directly
        summary(&store_run(b, 5, 50, 10_000)).latency.p50_ns
    };
    let (a, b) = (p50(40_000_000), p50(0));
    assert!(a >= b + 40_000_000, "{a} {b}");
}

#[test]
fn spanner_requires_commit_wait() {
    let mut b = dsql(
        json!({"kind":"spanner","commit_wait":{"kind":"constant","ns":0}}),
        json!({"kind":"conditional_update"}),
        "serializable",
    );
    b["flavor"] = json!({"kind":"spanner"});
    let req = request(
        store_design(b),
        scenario(10, 10, 100),
        "000000000000002a",
        1000,
    );
    assert!(try_build(&req).is_err());
}

fn aurora() -> Value {
    dsql(
        json!({"kind":"aurora"}),
        json!({"kind":"conditional_update"}),
        "read_committed",
    )
}

/// Aurora has one reader with a uniform 0 to 100 ms lag, without any `replication` setting.
#[test]
fn aurora_reader_lag_is_under_100ms() {
    let r = store_run(aurora(), 300, 100, 200);
    let lag = max_gauge(&r, r#"replica_lag_ns{box="db"}"#);
    assert!(lag > 0.0 && lag <= 100_000_000.0, "lag {lag}");
    // the other flavours have no reader
    let y = store_run(
        dsql(
            json!({"kind":"cockroachdb"}),
            json!({"kind":"conditional_update"}),
            "serializable",
        ),
        300,
        100,
        200,
    );
    assert!(
        y.buckets
            .iter()
            .all(|b| !b.gauges.keys().any(|k| k.starts_with("replica_lag_ns")))
    );
}

/// A `failover` fault makes the Aurora writer unavailable for 30 to 60 s: nothing confirms in
/// between, orders resume afterwards, and no acked write is lost.
#[test]
fn aurora_failover_is_unavailable_30_to_60s() {
    let mut d = with_pay(store_design(aurora()), 20_000_000, 0.0, 2000);
    let mut s = scenario(2000, 2000, 100_000);
    s["faults"] = json!([{"at_ms": 5000, "target": "stock_store", "kind": {"kind": "failover"}}]);
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    let r = run(&request(d, s, "000000000000002a", 130_000));
    let confirmed: Vec<f64> = r
        .buckets
        .iter()
        .enumerate()
        .filter(|(_, b)| {
            b.counters
                .get(r#"orders_confirmed_total{sku="sku-0"}"#)
                .is_some_and(|&c| c > 0)
        })
        .map(|(i, _)| i as f64 * 0.1)
        .collect();
    let first_after = confirmed.iter().copied().find(|&t| t > 5.5).unwrap();
    assert!(
        (35.0..=65.5).contains(&first_after),
        "resumed at {first_after}"
    );
    assert!(confirmed.iter().any(|&t| t < 5.0)); // it worked before
    assert_eq!(
        summary(&r).checks[0].status,
        failcraft_schema::CheckStatus::Pass
    );
}

#[test]
fn failover_fault_is_aurora_or_replicated_kv_only() {
    let mut d = store_design(dsql(
        json!({"kind":"cockroachdb"}),
        json!({"kind":"conditional_update"}),
        "serializable",
    ));
    set(&mut d, "/boxes/1/threads_per_replica", json!(8));
    let mut s = scenario(10, 10, 100);
    s["faults"] = json!([{"at_ms": 10, "target": "stock_store", "kind": {"kind": "failover"}}]);
    let err = try_build(&request(d, s, "000000000000002a", 1000)).map(|_| ());
    assert!(err.is_err_and(|e| e.contains("aurora")));
}

/// Regression: a store `down` fault ended a transaction under a pending `AppDone`, which then
/// reconnected the already answered attempt and underflowed `inflight` (preset 04: 2 checkout
/// replicas behind an LB, payment whose 50 ms deadline is shorter than its latency, 1 try).
#[test]
fn store_down_with_payment_keeps_inflight_balanced() {
    for flavor in [
        json!({"kind":"aurora"}),
        json!({"kind":"yugabyte","read_committed_enabled":true}),
    ] {
        for seed in 1..=4u64 {
            let mut d = preset("04-conditional-update");
            d["boxes"][3] = dsql(
                flavor.clone(),
                json!({"kind":"conditional_update"}),
                "read_committed",
            );
            d["boxes"][3]["id"] = json!("pg");
            d["boxes"][4]["latency"] = json!({"kind":"constant","ns":120_000_000u64});
            d["boxes"][4]["timeout_ms"] = json!(50);
            d["boxes"][2]["retry"]["max_attempts"] = json!(1);
            let mut s = scenario_file("redis-failover");
            s["faults"][0]["at_ms"] = json!(100);
            s["faults"][0]["kind"] = json!({"kind":"down","duration_ms":300});
            run(&request(d, s, &format!("{seed:016x}"), 20_000));
        }
    }
}

fn dsql_strategy_run(flavor: Value, strategy: Value) -> Run {
    let b = dsql(flavor, strategy, "repeatable_read");
    store_run_with(b, 400, 100, 50, &wide())
}

/// Aurora DSQL is optimistic: no row-lock waits, conflicts abort at commit with 40001 and the
/// checkout retries them, while still never overselling.
#[test]
fn aurora_dsql_conflicts_abort_at_commit_without_lock_waits() {
    for strategy in [
        json!({"kind":"conditional_update"}),
        json!({"kind":"select_for_update"}),
        json!({"kind":"optimistic","max_retries":3}),
    ] {
        let r = dsql_strategy_run(json!({"kind":"aurora_dsql"}), strategy.clone());
        assert_eq!(
            counter(&r, r#"lock_waits_total{box="db"}"#),
            0,
            "{strategy}"
        );
        assert!(
            counter(&r, r#"errors_total{box="checkout",code="40001"}"#) > 0,
            "{strategy}: no commit conflicts"
        );
        assert_eq!(
            summary(&r).checks[0].status,
            failcraft_schema::CheckStatus::Pass,
            "{strategy}"
        );
    }
}

/// The same load on a lock-based RR store (Yugabyte) waits on the row lock instead.
#[test]
fn locking_rr_stores_wait_where_dsql_aborts() {
    let r = dsql_strategy_run(
        json!({"kind":"yugabyte","read_committed_enabled":false}),
        json!({"kind":"conditional_update"}),
    );
    assert!(counter(&r, r#"lock_waits_total{box="db"}"#) > 0);
}
