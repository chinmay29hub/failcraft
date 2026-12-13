//! The flow engine's skeleton: the dt ladder, one event per tick, determinism, the seed
//! independence of buckets and the per-kind model check.

mod common;

use common::{
    FlowRun, checkout_box, design, flow_request, my_box, pg_box, preset, run, run_flow, scenario,
    scenario_file, set, testdata, tiny, try_build_flow,
};
use failcraft_sim_flashsale::flow::dt_ms;
use serde_json::json;

fn p04_run(ms: u64) -> common::FlowRun {
    run_flow(&flow_request(
        preset("04-conditional-update"),
        scenario_file("alibaba-2012-mini"),
        ms,
    ))
}

#[test]
fn dt_ladder() {
    for (ms, dt) in [
        (60_000, 1),
        (200_000, 1),
        (200_001, 2),
        (900_000, 5),
        (20_000_000, 100),
    ] {
        assert_eq!(dt_ms(ms), dt, "{ms}");
    }
}

#[test]
fn flow_ticks_are_events() {
    let r = p04_run(60_000);
    assert_eq!(r.summary.events_processed, 60_000);
    assert!(!r.summary.truncated);
    assert_eq!(r.summary.end_time_ns, 60_000_000_000);
}

#[test]
fn flow_ticks_follow_the_ladder_step() {
    // 250 s needs 2 ms steps; 125,000 ticks
    assert_eq!(p04_run(250_000).summary.events_processed, 125_000);
}

#[test]
fn flow_same_request_same_hashes() {
    let (a, b) = (p04_run(10_000), p04_run(10_000));
    assert_eq!(a.summary.result_hash, b.summary.result_hash);
    assert_eq!(a.summary.output_hash, b.summary.output_hash);
}

#[test]
fn flow_buckets_ignore_the_seed() {
    let at = |seed: &str| {
        let mut req = flow_request(
            preset("04-conditional-update"),
            scenario_file("alibaba-2012-mini"),
            10_000,
        );
        req.seed = seed.parse().unwrap();
        run_flow(&req)
    };
    let (a, b) = (at("000000000000002a"), at("000000000000002b"));
    assert!(!a.buckets.is_empty());
    assert_eq!(a.buckets, b.buckets);
    assert_eq!(a.summary.sim_summary, b.summary.sim_summary);
}

#[test]
fn flow_tick_sets_the_sku_gauges() {
    let r = p04_run(1_000);
    let first = &r.buckets[0];
    let last = r.buckets.last().unwrap();
    let f = r.engine.model().facts();
    for (g, v) in [("stock_remaining", f.row), ("stock_true", f.truth)] {
        let id = format!(r#"{g}{{sku="sku-0"}}"#);
        assert!(first.gauges[&id] <= 500.0, "{g}");
        assert_eq!(last.gauges[&id], v, "{g}");
    }
    assert!(f.row < 500.0, "the server sells");
    let s: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(r.summary.sim_summary).unwrap();
    assert_eq!(s.checks.len(), 6);
    assert_eq!(
        (s.skus[0].initial, s.skus[0].row_value),
        (500, f.row.round() as i64)
    );
    assert_eq!(s.skus[0].confirmed, f.confirmed.round() as u64);
}

#[test]
fn build_flow_rejects_an_exact_request() {
    let mut req = flow_request(
        preset("04-conditional-update"),
        scenario_file("alibaba-2012-mini"),
        1_000,
    );
    req.engine = failcraft_schema::EngineKind::Exact;
    assert_eq!(
        try_build_flow(&req).err().unwrap(),
        "engine must be \"flow\" for build_flow"
    );
}

#[test]
fn every_p2a_box_kind_builds_on_flow() {
    // preset 04 has buyers, load_balancer, checkout, postgres and payment
    let d = preset("04-conditional-update");
    let kinds: Vec<&str> = d["boxes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["buyers", "load_balancer", "checkout", "postgres", "payment"]
    );
    let req = flow_request(d, scenario_file("alibaba-2012-mini"), 1_000);
    try_build_flow(&req).unwrap();
}

/// Pins the error arm until the flow model of each P2b kind lands (Task 8b).
#[test]
fn p2b_kinds_fail_on_flow_with_a_clear_error() {
    let mut b = testdata("flashsale/box-defaults.json")["nosql"].clone();
    b["id"] = json!("pg");
    b["kind"] = json!("nosql");
    let mut d = preset("04-conditional-update");
    set(&mut d, "/boxes/3", b);
    let req = flow_request(d, scenario_file("alibaba-2012-mini"), 1_000);
    assert_eq!(
        try_build_flow(&req).err().unwrap(),
        "pg: no flow model for kind nosql yet"
    );
}

/// Stock 0, so every try is sold out; one try and no double clicks, so every buyer resolves
/// exactly once. 4 threads answer ~1,200 sold-outs a second, so the run lasts 10 s.
#[test]
fn flow_client_resolves_every_try() {
    let r = run_flow(&flow_request(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        scenario(10_000, 0, 1_000),
        10_000,
    ));
    let outcomes: u64 = r
        .counters
        .iter()
        .filter(|(id, _)| id.starts_with(r#"requests_total{box="buyers","#))
        .map(|(_, n)| n)
        .sum();
    assert_eq!(outcomes, 10_000);
    assert_eq!(
        r.counters[r#"requests_total{box="buyers",outcome="sold_out"}"#],
        10_000
    );
}

const CONFIRMED: &str = r#"orders_confirmed_total{sku="sku-0"}"#;

/// Counter `id` per bucket (0 where it did not move).
fn per_bucket(r: &FlowRun, id: &str) -> Vec<u64> {
    r.buckets
        .iter()
        .map(|b| b.counters.get(id).copied().unwrap_or(0))
        .collect()
}

/// Gauge `id` per bucket.
fn gauges(r: &FlowRun, id: &str) -> Vec<f64> {
    r.buckets.iter().map(|b| b.gauges[id]).collect()
}

fn total(r: &FlowRun, id: &str) -> u64 {
    r.counters.get(id).copied().unwrap_or(0)
}

/// Σ of every counter whose id starts with `prefix`.
fn total_prefix(r: &FlowRun, prefix: &str) -> u64 {
    r.counters
        .iter()
        .filter(|(id, _)| id.starts_with(prefix))
        .map(|(_, n)| n)
        .sum()
}

/// `tiny()` with 64 threads and connections and a 60 s DB timeout.
fn wide(strategy: serde_json::Value) -> serde_json::Value {
    let mut d = tiny(strategy, "read_committed");
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    set(&mut d, "/boxes/1/db_timeout_ms", json!(60_000));
    d
}

/// Select-for-update with 2,000 offers a second against a 3.9 ms hold: the lock saturates.
fn lock_rate_run() -> FlowRun {
    let mut s = scenario(20_000, 1_000_000, 10_000);
    set(&mut s, "/buyers/timeout_ms", json!(60_000));
    run_flow(&flow_request(
        wide(json!({"kind": "select_for_update"})),
        s,
        10_000,
    ))
}

#[test]
fn flow_lock_rate_matches_one_over_hold() {
    let r = lock_rate_run();
    let got: u64 = per_bucket(&r, CONFIRMED)[20..100].iter().sum();
    let want = 8.0 / 0.0039;
    assert!((got as f64 - want).abs() <= 0.03 * want, "{got} vs {want}");
}

#[test]
fn flow_cpu_busy_bounded_by_cores() {
    let r = lock_rate_run();
    let busy = gauges(&r, r#"cpu_busy{box="pg"}"#);
    assert!(busy.iter().any(|&b| b > 0.0));
    for (i, b) in busy.into_iter().enumerate() {
        assert!(b <= 4.0 + 1e-9, "bucket {i}: {b}");
    }
}

#[test]
fn flow_conditional_update_never_oversells() {
    let r = run_flow(&flow_request(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        scenario(10_000, 100, 1_000),
        10_000,
    ));
    assert!(total(&r, CONFIRMED) <= 100, "{}", total(&r, CONFIRMED));
    for (i, t) in gauges(&r, r#"stock_true{sku="sku-0"}"#)
        .into_iter()
        .enumerate()
    {
        assert!(t >= 0.0, "bucket {i}: {t}");
    }
    let sold_out = total(&r, r#"requests_total{box="buyers",outcome="sold_out"}"#);
    assert!(sold_out >= 9_800, "{sold_out}");
    assert!(r.engine.model().facts().confirmed <= 100.0);
}

/// 64 threads, so the lock queue can outgrow the 50 ms DB timeout. With `tiny()`'s 4 threads
/// the lock never queues past 4 holds (≈ 12 ms) and the exact engine has no timeout either.
#[test]
fn flow_db_timeout_reneges_and_retries() {
    let mut d = wide(json!({"kind": "select_for_update"}));
    set(&mut d, "/boxes/1/db_timeout_ms", json!(50));
    set(
        &mut d,
        "/boxes/1/retry",
        json!({"max_attempts": 3, "backoff": {"kind": "fixed", "ms": 10}}),
    );
    let r = run_flow(&flow_request(d, scenario(20_000, 1_000_000, 2_000), 5_000));
    assert!(total(&r, r#"errors_total{box="checkout",code="timeout"}"#) > 0);
    assert!(total(&r, r#"retries_total{box="checkout"}"#) > 0);
}

/// 4 replicas × pool 50 over `max_connections` 20: an effective 5 connections a replica. 8
/// threads a replica (not 4) so requests can outnumber connections; with 4 the exact engine
/// opens at most 16 connections and is never refused.
#[test]
fn flow_too_many_clients_surfaces() {
    let mut d = tiny(json!({"kind": "select_for_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(4));
    set(&mut d, "/boxes/1/pool_size", json!(50));
    set(&mut d, "/boxes/1/threads_per_replica", json!(8));
    set(&mut d, "/boxes/2/max_connections", json!(20));
    let r = run_flow(&flow_request(d, scenario(20_000, 1_000_000, 2_000), 5_000));
    assert!(
        total(
            &r,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
    assert_eq!(r.summary.events_processed, 5_000);
}

/// Offered = 1.05 × the 625/s lock capacity of a 1.6 ms conditional-update hold.
#[test]
fn flow_overload_edge_is_stable() {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    let r = run_flow(&flow_request(d, scenario(6_563, 1_000_000, 10_000), 10_000));
    for (i, q) in gauges(&r, r#"queue_depth{box="checkout"}"#)
        .into_iter()
        .enumerate()
    {
        assert!(q >= 0.0, "bucket {i}: {q}");
    }
    let c = per_bucket(&r, CONFIRMED);
    let window = &c[30..100];
    let (lo, hi) = (window.iter().min().unwrap(), window.iter().max().unwrap());
    assert!(*lo > 0 && *hi as f64 / *lo as f64 <= 1.25, "{window:?}");
    // cumulative confirmed never falls: with no restores yet, the true stock never rises
    let stock = gauges(&r, r#"stock_true{sku="sku-0"}"#);
    for (i, w) in stock.windows(2).enumerate() {
        assert!(w[1] <= w[0], "bucket {}: {} after {}", i + 1, w[1], w[0]);
    }
    assert!(stock[stock.len() - 1] < 1_000_000.0);
}

#[test]
fn flow_lb_shares_round_robin() {
    let d = design(
        vec![
            json!({"id": "buyers", "kind": "buyers"}),
            json!({"id": "lb", "kind": "load_balancer", "algorithm": "round_robin"}),
            checkout_box("a"),
            {
                let mut b = checkout_box("b");
                b["replicas"] = json!(3);
                b
            },
            pg_box(
                "pg",
                json!({"kind": "conditional_update"}),
                "read_committed",
            ),
        ],
        &[
            ("buyers", "lb", "http"),
            ("lb", "a", "http"),
            ("lb", "b", "http"),
            ("a", "pg", "stock_store"),
            ("b", "pg", "stock_store"),
        ],
    );
    let r = run_flow(&flow_request(d, scenario(4_000, 1_000_000, 1_000), 5_000));
    let forwarded = total(&r, r#"requests_total{box="lb",outcome="forwarded"}"#);
    assert!(forwarded.abs_diff(4_000) <= 1, "{forwarded}");
    let a = total_prefix(&r, r#"requests_total{box="a","#);
    let b = total_prefix(&r, r#"requests_total{box="b","#);
    assert!(a > 0);
    assert!(
        (b as f64 - 3.0 * a as f64).abs() <= 0.01 * 3.0 * a as f64,
        "a {a} b {b}"
    );
}

/// The flow walks `program()`, which has the P2a strategies only: anything else is an error,
/// never a panic.
#[test]
fn flow_rejects_unmodelled_strategy() {
    let d = tiny(
        json!({"kind": "bucketed", "buckets": 8, "probes": 2}),
        "read_committed",
    );
    let req = flow_request(d, scenario(10, 10, 1_000), 1_000);
    assert_eq!(
        try_build_flow(&req).err().unwrap(),
        "pg: no flow model for strategy bucketed yet"
    );
}

/// Preset `name` on `alibaba-2012-mini` for 60 s, `/boxes/3/isolation` set when `iso` is given.
fn preset_run(name: &str, iso: Option<&str>) -> FlowRun {
    let mut d = preset(name);
    if let Some(iso) = iso {
        set(&mut d, "/boxes/3/isolation", json!(iso));
    }
    run_flow(&flow_request(d, scenario_file("alibaba-2012-mini"), 60_000))
}

#[test]
fn flow_p5_group_commit_beats_p4_throughput() {
    let run = |name| {
        let mut d = preset(name);
        // Leave enough checkout and connection capacity for the hot row to limit throughput.
        set(&mut d, "/boxes/2/replicas", json!(128));
        set(&mut d, "/boxes/3/max_connections", json!(1280));
        run_flow(&flow_request(d, scenario_file("alibaba-2012-mini"), 60_000))
    };
    let p5 = run("05-group-commit");
    let p4 = run("04-conditional-update");
    let early = |r: &FlowRun| per_bucket(r, CONFIRMED)[..5].iter().sum::<u64>();
    assert!(
        early(&p5) > early(&p4),
        "p5 {} vs p4 {}",
        early(&p5),
        early(&p4)
    );
    assert!(
        p5.buckets
            .iter()
            .filter_map(|b| b.histograms.get(r#"batch_size{box="pg"}"#))
            .any(|h| h.max_ns > 1 && h.max_ns <= 32)
    );
    assert_eq!(
        check(&summary_of(p5), failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );
}

const STOCK_TRUE: &str = r#"stock_true{sku="sku-0"}"#;

#[test]
fn flow_naive_rc_oversells() {
    let r = preset_run("01-naive-rmw", None);
    assert!(total(&r, CONFIRMED) > 500, "{}", total(&r, CONFIRMED));
    let last = r.buckets.last().unwrap().gauges[STOCK_TRUE];
    assert!(last < 0.0, "{last}");
}

#[test]
fn flow_mysql_rr_naive_loses_updates() {
    let mut d = preset("01-naive-rmw");
    set(
        &mut d,
        "/boxes/3",
        my_box("pg", json!({"kind": "naive_rmw"}), "repeatable_read"),
    );
    let req = flow_request(d, scenario_file("alibaba-2012-mini"), 60_000);
    let estimated = run_flow(&req);
    let exact = run(&failcraft_schema::RunRequest {
        engine: failcraft_schema::EngineKind::Exact,
        ..req
    });
    let aborts = r#"errors_total{box="checkout",code="40001"}"#;
    assert_eq!(total(&estimated, aborts), 0);
    assert_eq!(exact.counters.get(aborts).copied().unwrap_or_default(), 0);
    let actual: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(exact.summary.sim_summary).unwrap();
    for s in [summary_of(estimated), actual] {
        assert_eq!(
            check(&s, failcraft_schema::CheckId::Oversold).status,
            failcraft_schema::CheckStatus::Fail
        );
    }
}

#[test]
fn flow_mysql_deadlock_detection_caps_the_wait_queue() {
    let strategy = json!({"kind": "select_for_update"});
    let mut d = wide(strategy.clone());
    for field in ["pool_size", "threads_per_replica"] {
        set(&mut d, &format!("/boxes/1/{field}"), json!(512));
    }
    let mut store = my_box("pg", strategy, "repeatable_read");
    store["max_connections"] = json!(512);
    store["commit_time"] = json!({"kind": "constant", "ns": 20_000_000});
    set(&mut d, "/boxes/2", store);
    let mut s = scenario(5_000, 100_000, 500);
    set(&mut s, "/buyers/timeout_ms", json!(60_000));
    let detected = run_flow(&flow_request(d.clone(), s.clone(), 4_000));
    set(&mut d, "/boxes/2/deadlock_detect", json!(false));
    let off = run_flow(&flow_request(d, s, 4_000));
    let deadlock = r#"errors_total{box="checkout",code="deadlock"}"#;
    assert!(total(&detected, deadlock) > 0);
    assert_eq!(total(&off, deadlock), 0);
}

#[test]
fn flow_yugabyte_raft_delay_reduces_hot_row_throughput() {
    let mut d = wide(json!({"kind": "select_for_update"}));
    let mut store = testdata("flashsale/box-defaults.json")["distributed_sql"].clone();
    store["id"] = json!("pg");
    store["kind"] = json!("distributed_sql");
    store["isolation"] = json!("read_committed");
    store["flavor"]["read_committed_enabled"] = json!(true);
    store["strategy"] = json!({"kind": "select_for_update"});
    store["raft_rtt"] = json!({"kind": "constant", "ns": 0});
    set(&mut d, "/boxes/2", store);
    let s = scenario(5_000, 100_000, 4_000);
    let fast = run_flow(&flow_request(d.clone(), s.clone(), 4_000));
    set(&mut d, "/boxes/2/raft_rtt/ns", json!(20_000_000));
    let slow = run_flow(&flow_request(d, s, 4_000));
    assert!(total(&slow, CONFIRMED) > 0);
    assert!(total(&fast, CONFIRMED) > 2 * total(&slow, CONFIRMED));
}

#[test]
fn flow_yugabyte_uses_effective_isolation() {
    let mut d = preset("01-naive-rmw");
    let mut store = testdata("flashsale/box-defaults.json")["distributed_sql"].clone();
    store["id"] = json!("pg");
    store["kind"] = json!("distributed_sql");
    store["isolation"] = json!("read_committed");
    store["strategy"] = json!({"kind": "naive_rmw"});
    set(&mut d, "/boxes/3", store);
    let s = scenario_file("alibaba-2012-mini");
    let rr = run_flow(&flow_request(d.clone(), s.clone(), 60_000));
    set(
        &mut d,
        "/boxes/3/flavor/read_committed_enabled",
        json!(true),
    );
    let rc = run_flow(&flow_request(d, s, 60_000));
    let aborts = r#"errors_total{box="checkout",code="40001"}"#;
    assert!(total(&rr, aborts) > 0);
    assert_eq!(total(&rc, aborts), 0);
    assert!(rc.engine.model().facts().truth < 0.0);
}

#[test]
fn flow_naive_rr_aborts_instead() {
    let r = preset_run("01-naive-rmw", Some("repeatable_read"));
    assert!(total(&r, CONFIRMED) <= 500, "{}", total(&r, CONFIRMED));
    let aborts = total(&r, r#"errors_total{box="checkout",code="40001"}"#);
    assert!(aborts > 0, "{aborts}");
}

#[test]
fn flow_optimistic_retries_and_stays_correct() {
    let r = preset_run("03-optimistic-retry", None);
    assert!(total(&r, CONFIRMED) <= 500, "{}", total(&r, CONFIRMED));
    let retries = total(&r, r#"retries_total{box="checkout"}"#);
    assert!(retries > 0, "{retries}");
}

#[test]
fn flow_correct_strategies_keep_row_equal_truth() {
    for name in ["02-select-for-update", "04-conditional-update"] {
        let r = preset_run(name, None);
        let row = gauges(&r, r#"stock_remaining{sku="sku-0"}"#);
        for (i, (s, t)) in row.into_iter().zip(gauges(&r, STOCK_TRUE)).enumerate() {
            assert!((s - t).abs() <= 1e-9, "{name} bucket {i}: {s} vs {t}");
        }
    }
}

const PAY_CAPTURED: &str = r#"requests_total{box="pay",outcome="captured"}"#;
const PAY_FAILED: &str = r#"requests_total{box="pay",outcome="failed"}"#;
const PAY_TIMEOUT: &str = r#"requests_total{box="pay",outcome="timeout"}"#;

/// `tiny(conditional_update)` with a payment box: `latency_ns` constant, `fail_prob`,
/// `timeout_ms`.
fn pay_design(latency_ns: u64, fail_prob: f64, timeout_ms: u32) -> serde_json::Value {
    common::with_pay(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        latency_ns,
        fail_prob,
        timeout_ms,
    )
}

#[test]
fn flow_payment_failures_restore_stock() {
    let r = run_flow(&flow_request(
        pay_design(10_000_000, 0.2, 2_000),
        scenario(5_000, 1_000_000, 5_000),
        20_000,
    ));
    let (failed, captured) = (total(&r, PAY_FAILED), total(&r, PAY_CAPTURED));
    let share = failed as f64 / (failed + captured) as f64;
    assert!((share - 0.2).abs() <= 0.005, "{failed} / {captured}");
    let last = r.buckets.last().unwrap().gauges[STOCK_TRUE];
    let sold = 1_000_000.0 - last;
    let confirmed = total(&r, CONFIRMED) as f64;
    assert!(confirmed > 0.0);
    assert!(
        (sold - confirmed).abs() <= 1.0,
        "sold {sold} confirmed {confirmed}"
    );
    let f = r.engine.model().facts();
    assert!(f.restored > 0.0 && (f.created - f.restored - f.confirmed).abs() <= 1.0);
}

/// The provider answers at 100 ms but the checkout gives up at 50 ms: every order is
/// restored, and every capture lands late.
#[test]
fn flow_late_captures_counted() {
    let r = run_flow(&flow_request(
        pay_design(100_000_000, 0.0, 50),
        scenario(1_000, 1_000_000, 1_000),
        10_000,
    ));
    assert!(total(&r, PAY_TIMEOUT) > 0);
    // late captures count as captures, as in the exact engine
    assert!(total(&r, PAY_CAPTURED) > 0);
    assert!(r.engine.model().facts().late_captures > 0.0);
    assert_eq!(total(&r, CONFIRMED), 0);
}

/// The conformance case `p1-naive-restore-undersell`.
#[test]
fn flow_naive_restore_can_undersell() {
    let mut d = preset("01-naive-rmw");
    set(
        &mut d,
        "/boxes/4/latency",
        json!({"kind": "exponential", "mean_ns": 100_000_000}),
    );
    set(&mut d, "/boxes/4/fail_prob", json!(0.2));
    set(&mut d, "/boxes/4/timeout_ms", json!(5000));
    let r = run_flow(&flow_request(d, scenario_file("undersell-demo"), 60_000));
    let f = r.engine.model().facts();
    assert!(f.false_sold_out > 0.0, "{f:?}");
}

/// `tiny(conditional_update)` with the given idempotency and per-user check; half the buyers
/// double-click 1 ms later (`dc_prob`, `dc_ns` override).
fn resend_run(
    idempotency: bool,
    check: &str,
    limit: Option<u32>,
    dc_prob: f64,
    dc_ns: u64,
) -> FlowRun {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/idempotency", json!(idempotency));
    set(&mut d, "/boxes/1/per_user_limit_check", json!(check));
    let mut s = scenario(5_000, 1_000_000, 5_000);
    set(&mut s, "/buyers/double_click_prob", json!(dc_prob));
    set(
        &mut s,
        "/buyers/double_click_delay",
        json!({"kind": "constant", "ns": dc_ns}),
    );
    set(&mut s, "/skus/0/per_user_limit", json!(limit));
    run_flow(&flow_request(d, s, 20_000))
}

#[test]
fn flow_idempotency_on_has_no_duplicates() {
    let r = resend_run(true, "none", None, 0.5, 1_000_000);
    let f = r.engine.model().facts();
    assert_eq!(f.duplicates, 0.0);
    // a double click replays its original: answered, but no second order
    assert!((f.created - 5_000.0).abs() <= 1.0, "{}", f.created);
    let answered = total_prefix(&r, r#"requests_total{box="buyers","#);
    assert!(answered.abs_diff(7_500) <= 2, "{answered}");
}

#[test]
fn flow_idempotency_off_duplicates() {
    let r = resend_run(false, "none", None, 0.5, 1_000_000);
    let d = r.engine.model().facts().duplicates;
    assert!(d > 0.0, "{d}");
}

#[test]
fn flow_unique_constraint_blocks_duplicates() {
    let r = resend_run(false, "unique_constraint", Some(1), 0.5, 1_000_000);
    assert_eq!(r.engine.model().facts().duplicates, 0.0);
    let limited = total(
        &r,
        r#"requests_total{box="buyers",outcome="limit_exceeded"}"#,
    );
    assert!(limited > 0, "{limited}");
}

#[test]
fn flow_naive_limit_check_needs_overlap() {
    let close = resend_run(false, "naive", Some(1), 1.0, 1_000_000);
    let over = close.engine.model().facts().over_limit;
    assert!(over > 1.0, "{over}");
    let apart = resend_run(false, "naive", Some(1), 1.0, 5_000_000_000);
    let over = apart.engine.model().facts().over_limit;
    assert!(over < 1.0, "{over}");
}

#[test]
fn flow_payment_latency_shows_in_client_latency() {
    let r = p04_run(60_000);
    let s: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(r.summary.sim_summary).unwrap();
    assert!(s.latency.p50_ns >= 120_000_000, "{:?}", s.latency);
}

fn summary_of(r: FlowRun) -> failcraft_schema::FlashSaleSummary {
    serde_json::from_value(r.summary.sim_summary).unwrap()
}

fn check(
    s: &failcraft_schema::FlashSaleSummary,
    id: failcraft_schema::CheckId,
) -> &failcraft_schema::Check {
    s.checks.iter().find(|c| c.id == id).unwrap()
}

#[test]
fn flow_checks_are_estimates() {
    let s = summary_of(preset_run("01-naive-rmw", None));
    assert_eq!(s.checks.len(), 6);
    for c in &s.checks {
        assert!(c.estimate, "{:?}", c.id);
        assert!(c.uncertainty.is_some(), "{:?}", c.id);
        assert!(c.witnesses.is_empty(), "{:?}", c.id);
    }
    assert!(s.witness_events.is_empty());
    assert_eq!(s.checks[0].status, failcraft_schema::CheckStatus::Fail);
}

#[test]
fn flow_correct_strategies_pass_with_zero_interval() {
    use failcraft_schema::{CheckId, CheckStatus, Uncertainty};
    let s = summary_of(preset_run("04-conditional-update", None));
    for id in [CheckId::Oversold, CheckId::DuplicateOrders] {
        let c = check(&s, id);
        assert_eq!(c.value, 0.0, "{id:?}");
        assert_eq!(
            c.uncertainty,
            Some(Uncertainty { lo: 0.0, hi: 0.0 }),
            "{id:?}"
        );
        assert_eq!(c.status, CheckStatus::Pass, "{id:?}");
    }
}

#[test]
fn flow_fifo_is_fair() {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(10));
    set(&mut d, "/boxes/1/threads_per_replica", json!(1_000));
    set(&mut d, "/boxes/1/pool_size", json!(100));
    set(&mut d, "/boxes/2/max_connections", json!(10_000));
    let s = summary_of(run_flow(&flow_request(
        d,
        scenario(1_000, 100, 10_000),
        20_000,
    )));
    let f = check(&s, failcraft_schema::CheckId::Fairness);
    assert!(f.value >= 0.99, "{}", f.value);
    assert_eq!(f.status, failcraft_schema::CheckStatus::Pass);
}

#[test]
fn flow_summary_matches_schema_types() {
    let r = p04_run(5_000);
    serde_json::from_value::<failcraft_schema::FlashSaleSummary>(r.summary.sim_summary).unwrap();
}

#[test]
fn flow_degenerate_scenarios_are_defined() {
    let t = || tiny(json!({"kind": "conditional_update"}), "read_committed");
    let mut tight = scenario(1_000, 500, 1_000);
    set(&mut tight, "/buyers/timeout_ms", json!(1));
    let runs = [
        (t(), scenario(1_000, 0, 1_000)),
        (t(), scenario(1, 100, 1_000)),
        (t(), scenario(1_000, 100, 1_000)),
        (
            common::with_pay(t(), 50_000_000, 1.0, 5_000),
            scenario(1_000, 100, 1_000),
        ),
        (t(), tight),
    ];
    for (i, (d, s)) in runs.into_iter().enumerate() {
        let r = run_flow(&flow_request(d, s, 5_000));
        for b in &r.buckets {
            for (g, v) in &b.gauges {
                assert!(v.is_finite(), "run {i} {g}");
            }
        }
        let s = summary_of(r);
        for c in &s.checks {
            assert!(c.value.is_finite() && c.value >= 0.0, "run {i} {:?}", c.id);
        }
        let f = check(&s, failcraft_schema::CheckId::Fairness).value;
        assert!((0.0..=1.0).contains(&f), "run {i} fairness {f}");
    }
}

#[test]
fn flow_extreme_inputs_stay_finite() {
    let mut s = scenario_file("alibaba-2012-mini");
    set(&mut s, "/buyers/count", json!(4_294_967_295u64));
    set(&mut s, "/skus/0/stock", json!(9_007_199_254_740_991u64));
    let r = run_flow(&flow_request(preset("04-conditional-update"), s, 60_000));
    let cap = (1u64 << 53) - 1;
    for (id, n) in &r.counters {
        assert!(*n <= cap, "{id}");
    }
    for b in &r.buckets {
        for (g, v) in &b.gauges {
            assert!(v.is_finite(), "{g}");
        }
    }
    let o = check(&summary_of(r), failcraft_schema::CheckId::Oversold).status;
    assert_eq!(o, failcraft_schema::CheckStatus::Pass);
}
