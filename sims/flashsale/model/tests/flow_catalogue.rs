//! P9 flow approximations: Vitess's hot-row gate.

mod common;

use common::*;
use serde_json::json;

fn vitess() -> serde_json::Value {
    let mut b = testdata("flashsale/box-defaults.json")["distributed_sql"].clone();
    b["id"] = json!("db");
    b["kind"] = json!("distributed_sql");
    b["flavor"] = json!({"kind": "vitess"});
    b["strategy"] = json!({"kind": "select_for_update"});
    b["isolation"] = json!("read_committed");
    b["stmt_time"] = json!({"kind": "constant", "ns": 500_000});
    b["commit_time"] = json!({"kind": "constant", "ns": 1_000_000});
    b
}

#[test]
fn vitess_flow_refuses_beyond_the_hot_row_limit() {
    let mut d = store_design(vitess());
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    let r = run_flow(&flow_request(
        d.clone(),
        scenario(20_000, 1000, 1000),
        30_000,
    ));
    let hot = r.counters[r#"errors_total{box="checkout",code="hot_row_protection"}"#];
    assert!(hot > 0, "no refusals");
    // a non-Vitess store never registers the series
    let mut y = vitess();
    y["flavor"] = json!({"kind": "aurora"});
    let r = run_flow(&flow_request(
        store_design(y),
        scenario(200, 100, 1000),
        30_000,
    ));
    assert!(r.counters.keys().all(|k| !k.contains("hot_row_protection")));
}

/// An Aurora `failover` is an outage of the mean 45 s in the flow engine: nothing confirms in it.
#[test]
fn aurora_flow_failover_is_a_45s_outage() {
    let mut a = vitess();
    a["flavor"] = json!({"kind": "aurora"});
    let mut s = scenario(4000, 4000, 100_000);
    s["faults"] = json!([{"at_ms": 5000, "target": "stock_store", "kind": {"kind": "failover"}}]);
    let r = run_flow(&flow_request(store_design(a), s, 130_000));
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
    assert_eq!(in_window(7, 49), 0); // allow the in-flight tail after 5 s
    assert!(in_window(52, 100) > 0);
}

fn aurora_dsql() -> serde_json::Value {
    let mut b = vitess();
    b["flavor"] = json!({"kind": "aurora_dsql"});
    b["strategy"] = json!({"kind": "conditional_update"});
    b["isolation"] = json!("repeatable_read");
    b["raft_rtt"] = json!({"kind": "constant", "ns": 2_000_000});
    b
}

/// Aurora DSQL is optimistic in the flow too: commit conflicts abort with 40001 (no lock
/// queue), and their volume is within a factor 2 of the exact engine's (F14 case, see the
/// xval known_gaps for the residual).
#[test]
fn aurora_dsql_flow_aborts_at_commit_like_exact() {
    let mut d = store_design(aurora_dsql());
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    let s = scenario(400, 100, 50);
    let flow = run_flow(&flow_request(d.clone(), s.clone(), 60_000));
    let exact = run(&request(d, s, "000000000000002a", 60_000));
    let code = r#"errors_total{box="checkout",code="40001"}"#;
    let (f, e) = (flow.counters[code] as f64, counter(&exact, code) as f64);
    assert!(f > 0.0 && e > 0.0, "flow {f} exact {e}");
    assert!(f > e / 2.0 && f < e * 2.0, "flow {f} exact {e}");
}
