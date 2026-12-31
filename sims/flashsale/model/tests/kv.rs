//! D13 + D21: a `cache_kv` stock store. A Lua reservation is atomic and beats the SQL hot row,
//! but one slow script stalls every command behind it; Memcached's `decr` clamps at 0, so every
//! late buyer "wins". Async replication plus a failover loses acked writes (oversell, drift),
//! and a failed order write gives its claim back with a compensating `INCR`.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

/// A `cache_kv` stock store `kv`: constant `cmd_time` 20 µs and `script_time` 50 µs; `lag_ns`
/// adds `replication async {1, constant lag}`.
fn kv_stock(flavor: &str, strategy: Value, lag_ns: Option<u64>) -> Value {
    kv_stock_repl(flavor, strategy, lag_ns, "async")
}

fn kv_stock_repl(flavor: &str, strategy: Value, lag_ns: Option<u64>, repl: &str) -> Value {
    let mut kv = json!({"id": "kv", "kind": "cache_kv", "flavor": flavor,
        "cmd_time": {"kind": "constant", "ns": 20_000},
        "script_time": {"kind": "constant", "ns": 50_000}, "strategy": strategy});
    if let Some(ns) = lag_ns {
        kv["replication"] =
            json!({"kind": repl, "replicas": 1, "lag": {"kind": "constant", "ns": ns}});
    }
    kv
}

/// `[buyers, checkout, kv, db]`: the kv holds the stock, postgres `db` the orders; seed `…2a`,
/// 60 s.
fn kv_run(kv: Value, scen: Value) -> Run {
    let d = design(
        vec![
            buyers(),
            checkout_box("checkout"),
            kv,
            pg_box(
                "db",
                json!({"kind": "conditional_update"}),
                "read_committed",
            ),
        ],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "kv", "stock_store"),
            ("checkout", "db", "order_store"),
        ],
    );
    run(&request(d, scen, "000000000000002a", 60_000))
}

fn lua() -> Value {
    json!({"kind":"lua_reservation"})
}
fn failover_at(ms: u32) -> Value {
    json!({"at_ms": ms, "target": "stock_store", "kind": {"kind": "failover"}})
}
fn with_faults(mut s: Value, f: Vec<Value>) -> Value {
    s["faults"] = json!(f);
    s
}

#[test]
fn lua_reservation_is_correct_and_beats_the_hot_row() {
    let kv = kv_run(kv_stock("valkey", lua(), None), scenario(400, 100, 200));
    let s = summary(&kv);
    assert!(
        s.checks[..2].iter().all(|c| c.status == CheckStatus::Pass),
        "{:?}",
        s.checks
    );
    let sql = summary(&store_run(
        pg_box("db", json!({"kind":"select_for_update"}), "read_committed"),
        400,
        100,
        200,
    ));
    assert!(s.latency.p99_ns < sql.latency.p99_ns);
    assert_eq!(s.skus[0].cache_value, Some(0));
}

#[test]
fn a_slow_script_stalls_everyone() {
    let mut slow = kv_stock("valkey", lua(), None);
    slow["script_time"] = json!({"kind":"constant","ns":5_000_000});
    let p99 = |b| summary(&kv_run(b, scenario(400, 100, 200))).latency.p99_ns;
    assert!(p99(slow) > 10 * p99(kv_stock("valkey", lua(), None)));
}

#[test]
fn memcached_decr_clamp_oversells_and_valkey_decr_does_not() {
    let mc = summary(&kv_run(
        kv_stock("memcached", json!({"kind":"kv_decr"}), None),
        scenario(200, 20, 200),
    ));
    let vk = summary(&kv_run(
        kv_stock("valkey", json!({"kind":"kv_decr"}), None),
        scenario(200, 20, 200),
    ));
    assert_eq!(
        (mc.checks[0].status, vk.checks[0].status),
        (CheckStatus::Fail, CheckStatus::Pass)
    );
}

/// `on_zero: sold_out` reads Memcached's 0 as a refusal: the buyer of the last unit is turned away,
/// so nothing oversells but one unit is never sold.
#[test]
fn memcached_decr_sold_out_undersells() {
    let run = |strategy| {
        summary(&kv_run(
            kv_stock("memcached", strategy, None),
            scenario(200, 20, 200),
        ))
    };
    let so = run(json!({"kind":"kv_decr","on_zero":"sold_out"}));
    assert_eq!(so.checks[0].status, CheckStatus::Pass); // no oversell
    assert_eq!(so.checks[1].status, CheckStatus::Fail); // undersold
    let ok = run(json!({"kind":"kv_decr","on_zero":"success"}));
    assert_eq!(ok.checks[0].status, CheckStatus::Fail);
    assert_eq!(ok.checks[1].status, CheckStatus::Pass);
}

#[test]
fn failover_loses_acked_writes_and_oversells() {
    let r = kv_run(
        kv_stock("valkey", lua(), Some(100_000_000)),
        with_faults(scenario(2000, 500, 2000), vec![failover_at(500)]),
    );
    assert!(counter(&r, r#"failover_lost_writes_total{box="kv"}"#) > 0);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Fail);
    assert!(gauge_last(&r, r#"stock_drift{sku="sku-0"}"#).unwrap() != 0.0);
}

#[test]
fn sync_replication_failover_loses_no_acked_write() {
    let scen = || with_faults(scenario(2000, 500, 2000), vec![failover_at(500)]);
    let lag = Some(100_000_000);
    let asy = kv_run(kv_stock_repl("valkey", lua(), lag, "async"), scen());
    let syn = kv_run(kv_stock_repl("valkey", lua(), lag, "sync"), scen());
    assert!(counter(&asy, r#"failover_lost_writes_total{box="kv"}"#) > 0);
    assert_eq!(counter(&syn, r#"failover_lost_writes_total{box="kv"}"#), 0);
    assert_eq!(summary(&syn).checks[0].status, CheckStatus::Pass); // no oversell
    // the ack wait is the price: the sync run's checkout latency is higher
    let p50 = |r: &Run| summary(r).latency.p50_ns;
    assert!(p50(&syn) > p50(&asy));
}

#[test]
fn failover_edge_cases() {
    let lost = |lag: u64, faults: Vec<Value>| {
        let r = kv_run(
            kv_stock("valkey", lua(), Some(lag)),
            with_faults(scenario(400, 100, 1000), faults),
        );
        assert!(!r.summary.truncated);
        counter(&r, r#"failover_lost_writes_total{box="kv"}"#)
    };
    assert_eq!(lost(0, vec![failover_at(500)]), 0); // zero lag: nothing unapplied
    assert_eq!(lost(100_000_000, vec![failover_at(0)]), 0); // before any write
    assert_eq!(lost(100_000_000, vec![failover_at(120_000)]), 0); // after the run ends
    let twice = lost(100_000_000, vec![failover_at(300), failover_at(600)]);
    assert!(twice >= lost(100_000_000, vec![failover_at(300)]));
}

#[test]
fn failed_order_writes_release_their_claims() {
    let mut d = design(
        vec![
            buyers(),
            checkout_box("checkout"),
            kv_stock("valkey", lua(), None),
            {
                let mut p = pg_box("db", json!({"kind":"conditional_update"}), "read_committed");
                p["max_connections"] = json!(1);
                p
            },
        ],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "kv", "stock_store"),
            ("checkout", "db", "order_store"),
        ],
    );
    set(&mut d, "/boxes/1/pool_size", json!(4));
    let r = run(&request(
        d,
        scenario(200, 100, 100),
        "000000000000002a",
        60_000,
    ));
    assert!(
        counter(
            &r,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
    let (kv, truth) = (
        r.engine.model().kv_view(0, 0).value,
        r.engine.model().stock_view(0).true_remaining,
    );
    assert_eq!(kv, truth); // every compensation landed: no drift
}

#[test]
fn sql_designs_register_no_drift_gauge() {
    let r = store_run(
        pg_box("db", json!({"kind":"conditional_update"}), "read_committed"),
        50,
        10,
        100,
    );
    assert!(
        r.buckets
            .iter()
            .all(|b| !b.gauges.keys().any(|k| k.starts_with("stock_drift")))
    );
}

#[test]
/// The real kv checkout spends app_time before the Lua reservation on every request, sold-out
/// ones included (checkout/kv.go `Reserve`): 20 ms more app_time is 20 ms more latency, in both
/// engines, whether the buyers win (stock 100) or are mostly refused (stock 1).
fn kv_checkout_charges_app_time_before_the_reservation() {
    let p50 = |app_ns: u64, stock: u64, engine: failcraft_schema::EngineKind| {
        let mut checkout = checkout_box("checkout");
        checkout["app_time"] = json!({"kind": "constant", "ns": app_ns});
        let d = design(
            vec![
                buyers(),
                checkout,
                kv_stock("valkey", lua(), None),
                pg_box(
                    "db",
                    json!({"kind": "conditional_update"}),
                    "read_committed",
                ),
            ],
            &[
                ("buyers", "checkout", "http"),
                ("checkout", "kv", "stock_store"),
                ("checkout", "db", "order_store"),
            ],
        );
        // 50 buyers over 10 s never queue for a thread
        let mut req = request(d, scenario(50, stock, 10_000), "000000000000002a", 20_000);
        req.engine = engine;
        let sim = if engine == failcraft_schema::EngineKind::Exact {
            run(&req).summary.sim_summary
        } else {
            run_flow(&req).summary.sim_summary
        };
        let sim: failcraft_schema::FlashSaleSummary = serde_json::from_value(sim).unwrap();
        sim.latency.p50_ns as f64 / 1e6
    };
    for engine in [
        failcraft_schema::EngineKind::Exact,
        failcraft_schema::EngineKind::Flow,
    ] {
        for stock in [100, 1] {
            let delta = p50(22_000_000, stock, engine) - p50(2_000_000, stock, engine);
            assert!(
                (delta - 20.0).abs() < 1.0,
                "{engine:?}, stock {stock}: +{delta} ms"
            );
        }
    }
}
