//! D8: distributed SQL — a hot row commits at most once per `stmt + commit + raft_rtt`,
//! bucketed rows spread over node leaders, Yugabyte runs RC as RR unless its flag is set, TiDB
//! RR loses updates like MySQL, and TiDB's TSO is one shared FIFO dependency.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

/// `box-defaults.json`'s distributed_sql with constant times (stmt 500 µs, commit 1 ms, raft
/// 2 ms), id `db`.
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

fn yb(rc_flag: bool) -> Value {
    json!({"kind":"yugabyte","read_committed_enabled":rc_flag})
}

#[test]
fn raft_rtt_caps_hot_row_commits() {
    let mut b = dsql(
        yb(false),
        json!({"kind":"conditional_update"}),
        "repeatable_read",
    );
    b["raft_rtt"] = json!({"kind":"constant","ns":10_000_000});
    let r = store_run_with(b, 1000, 1000, 100, &wide());
    assert!(
        first_second_confirmed(&r) <= 100,
        "{}",
        first_second_confirmed(&r)
    ); // ≤ 1 s / 11.3 ms
}

#[test]
fn bucketed_spreads_across_leaders() {
    let single = store_run_with(
        dsql(
            yb(false),
            json!({"kind":"conditional_update"}),
            "repeatable_read",
        ),
        1000,
        1000,
        100,
        &wide(),
    );
    let spread = store_run_with(
        dsql(
            yb(false),
            json!({"kind":"bucketed","buckets":9,"probes":9}),
            "repeatable_read",
        ),
        1000,
        1000,
        100,
        &wide(),
    );
    assert!(first_second_confirmed(&spread) > 2 * first_second_confirmed(&single));
}

#[test]
fn yugabyte_rc_needs_its_flag() {
    let off = store_run(
        dsql(yb(false), json!({"kind":"naive_rmw"}), "read_committed"),
        200,
        50,
        100,
    );
    assert!(counter(&off, r#"errors_total{box="checkout",code="40001"}"#) > 0);
    assert_eq!(summary(&off).checks[0].status, CheckStatus::Pass);
    let on = store_run(
        dsql(yb(true), json!({"kind":"naive_rmw"}), "read_committed"),
        200,
        50,
        100,
    );
    assert_eq!(summary(&on).checks[0].status, CheckStatus::Fail);
}

#[test]
fn tidb_rr_loses_updates_like_mysql() {
    let tidb = json!({"kind":"tidb","tso_time":{"kind":"constant","ns":500000}});
    let r = store_run(
        dsql(tidb, json!({"kind":"naive_rmw"}), "repeatable_read"),
        200,
        50,
        100,
    );
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Fail);
    assert_eq!(
        counter(&r, r#"errors_total{box="checkout",code="40001"}"#),
        0
    );
}

#[test]
fn tidb_tso_is_a_shared_dependency() {
    let p50 = |ns: u64| {
        summary(&store_run(
            dsql(
                json!({"kind":"tidb","tso_time":{"kind":"constant","ns":ns}}),
                json!({"kind":"conditional_update"}),
                "repeatable_read",
            ),
            50,
            50,
            1000,
        ))
        .latency
        .p50_ns
    };
    assert!(p50(5_000_000) >= p50(0) + 5_000_000);
}

/// Not 40001-bound (RC enabled): the row lock spans stmt + insert + commit + raft = 12 ms, so the
/// hot row commits about 83 times a second.
#[test]
fn raft_wait_holds_the_row_lock() {
    let mut b = dsql(
        yb(true),
        json!({"kind":"conditional_update"}),
        "read_committed",
    );
    b["raft_rtt"] = json!({"kind":"constant","ns":10_000_000});
    let n = first_second_confirmed(&store_run_with(b, 1000, 1000, 100, &wide()));
    assert!((80..=84).contains(&n), "{n}");
}

#[test]
fn nodes_are_capped() {
    let mut b = dsql(
        yb(false),
        json!({"kind":"conditional_update"}),
        "repeatable_read",
    );
    b["nodes"] = json!(1025);
    let req = request(
        store_design(b),
        scenario(10, 10, 100),
        "000000000000002a",
        1000,
    );
    assert_eq!(try_build(&req).err().unwrap(), "db: nodes must be ≤ 1024");
}

/// One PD server: a 5 ms timestamp lets at most 200 txns start a second, however wide the
/// checkout.
#[test]
fn tidb_tso_queues_fifo() {
    let tidb = json!({"kind":"tidb","tso_time":{"kind":"constant","ns":5_000_000}});
    let b = dsql(
        tidb,
        json!({"kind":"conditional_update"}),
        "repeatable_read",
    );
    let n = first_second_confirmed(&store_run_with(b, 1000, 1000, 100, &wide()));
    assert!((190..=200).contains(&n), "{n}");
}
