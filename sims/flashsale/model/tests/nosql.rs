//! D9: NoSQL — DynamoDB throttles a hot item at `item_wcu` and write sharding multiplies it,
//! a DynamoDB read-modify-write loses updates, Cassandra LWT contention is super-linear and a
//! timed-out CAS still applies later, leaking the unit.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

/// `box-defaults.json`'s nosql with `op_time` constant 3 ms, id `db`.
fn nosql(flavor: Value, strategy: Value) -> Value {
    let mut b = testdata("flashsale/box-defaults.json")["nosql"].clone();
    b["id"] = json!("db");
    b["kind"] = json!("nosql");
    b["flavor"] = flavor;
    b["strategy"] = strategy;
    b["op_time"] = json!({"kind": "constant", "ns": 3_000_000});
    b
}

fn ddb(item_wcu: u32, strategy: Value) -> Value {
    nosql(json!({"kind": "dynamodb", "item_wcu": item_wcu}), strategy)
}

/// Cassandra LWT: rounds 4, rtt constant 1 ms, the default strategy (`conditional_update`).
fn lwt(cas_timeout_ms: u32) -> Value {
    let flavor = json!({"kind": "cassandra_lwt", "rounds": 4,
        "rtt": {"kind": "constant", "ns": 1_000_000}, "cas_timeout_ms": cas_timeout_ms});
    nosql(flavor, json!({"kind": "conditional_update"}))
}

fn retrying() -> Vec<(&'static str, Value)> {
    vec![(
        "/boxes/1/retry",
        json!({"max_attempts":3,"backoff":{"kind":"exponential","base_ms":50,"cap_ms":500}}),
    )]
}

#[test]
fn dynamodb_hot_item_throttles_at_item_wcu() {
    let r = store_run_with(
        ddb(100, json!({"kind":"conditional_update"})),
        2000,
        2000,
        1000,
        &retrying(),
    );
    assert!(counter(&r, r#"errors_total{box="checkout",code="throttled"}"#) > 0);
    assert!(first_second_confirmed(&r) <= 200); // 100/s + a 100-token burst
}

#[test]
fn bucketed_items_multiply_throughput() {
    let one = store_run_with(
        ddb(100, json!({"kind":"conditional_update"})),
        2000,
        2000,
        1000,
        &retrying(),
    );
    let ten = store_run_with(
        ddb(100, json!({"kind":"bucketed","buckets":10,"probes":10})),
        2000,
        2000,
        1000,
        &retrying(),
    );
    assert!(first_second_confirmed(&ten) > 2 * first_second_confirmed(&one));
}

#[test]
fn dynamodb_naive_rmw_loses_updates() {
    assert_eq!(
        summary(&store_run(
            ddb(100_000, json!({"kind":"naive_rmw"})),
            200,
            50,
            100
        ))
        .checks[0]
            .status,
        CheckStatus::Fail
    );
}

#[test]
fn cassandra_lwt_contention_is_superlinear() {
    let p99 = |n: u32| {
        summary(&store_run_with(lwt(60_000), n, 10_000, 10, &wide()))
            .latency
            .p99_ns
    };
    assert!(p99(200) > 10 * p99(20), "{} vs {}", p99(200), p99(20));
}

#[test]
fn cas_timeout_leaks_units() {
    let r = store_run_with(lwt(50), 400, 10_000, 10, &wide());
    assert!(counter(&r, r#"errors_total{box="checkout",code="cas_timeout"}"#) > 0);
    let v = r.engine.model().stock_view(0);
    assert!(v.row_value < v.true_remaining, "{v:?}");
}

fn aerospike() -> Value {
    nosql(
        json!({"kind": "aerospike_ap"}),
        json!({"kind":"conditional_update"}),
    )
}

/// 600 buyers over 6 s for 200 units; `partition` adds a 3 s split from 1 s.
fn aerospike_run(partition: bool) -> Run {
    let mut d = store_design(aerospike());
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    let mut s = scenario(600, 200, 6000);
    if partition {
        s["faults"] = json!([{"at_ms": 1000, "target": "stock_store",
            "kind": {"kind": "partition", "duration_ms": 3000}}]);
    }
    run(&request(d, s, "000000000000002a", 20_000))
}

#[test]
fn aerospike_ap_loses_updates_only_under_partition() {
    let ok = summary(&aerospike_run(false));
    assert_eq!(ok.checks[0].status, CheckStatus::Pass);
    let split = summary(&aerospike_run(true));
    assert_eq!(
        split.checks[0].status,
        CheckStatus::Fail,
        "{:?}",
        split.checks[0]
    );
    assert!(split.checks[0].value > 0.0);
}

#[test]
fn partition_needs_an_aerospike_store() {
    let mut d = store_design(ddb(100, json!({"kind":"conditional_update"})));
    set(&mut d, "/boxes/1/threads_per_replica", json!(4));
    let mut s = scenario(10, 10, 100);
    s["faults"] = json!([{"at_ms": 10, "target": "stock_store",
        "kind": {"kind": "partition", "duration_ms": 50}}]);
    let err = try_build(&request(d, s, "000000000000002a", 1000))
        .err()
        .expect("rejected");
    assert!(err.contains("aerospike"), "{err}");
}

/// The flow engine models the Aerospike split as two copies each taking half the demand: the
/// oversell it reports is close to the exact engine's.
#[test]
fn flow_aerospike_partition_oversells_like_exact() {
    let mut d = store_design(aerospike());
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    let mut s = scenario(600, 200, 6000);
    let parse = |r: &FlowRun| -> failcraft_schema::FlashSaleSummary {
        serde_json::from_value(r.summary.sim_summary.clone()).unwrap()
    };
    let calm = run_flow(&flow_request(d.clone(), s.clone(), 20_000));
    assert_eq!(parse(&calm).checks[0].status, CheckStatus::Pass);
    s["faults"] = json!([{"at_ms": 1000, "target": "stock_store",
        "kind": {"kind": "partition", "duration_ms": 3000}}]);
    let flow = run_flow(&flow_request(d.clone(), s.clone(), 20_000));
    let exact = run(&request(d, s, "000000000000002a", 20_000));
    let (e, f) = (
        summary(&exact).checks[0].value,
        parse(&flow).checks[0].value,
    );
    assert!((f - e).abs() <= 0.2 * e, "oversell exact {e} flow {f}");
    assert_eq!(parse(&flow).checks[0].status, CheckStatus::Fail);
    // the writes the heal throws away
    let lost = (
        exact.engine.model().stock_view(0).lost_updates as f64,
        flow.engine.model().facts().lost_updates,
    );
    assert!(lost.0 > 0.0, "{lost:?}");
    assert!(
        (lost.1 - lost.0).abs() <= 0.2 * lost.0,
        "lost updates {lost:?}"
    );
    assert_eq!(calm.engine.model().facts().lost_updates, 0.0);
}
