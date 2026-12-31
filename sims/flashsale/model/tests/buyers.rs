mod common;
use common::*;
use failcraft_engine_core::{Xoshiro256PlusPlus, rand_core::SeedableRng};
use failcraft_schema::{Backoff, CheckId, CheckStatus, Seed};
use failcraft_sim_flashsale::{OutcomeCounts, backoff_ns, buyer_schedule};
use serde_json::{Value, json};

fn slow_design(idempotency: bool, check: &str) -> Value {
    // conditional, app 3 s, buyer timeout 1 s → the retry overlaps the original
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":3_000_000_000u64}),
    );
    set(&mut d, "/boxes/1/idempotency", json!(idempotency));
    set(&mut d, "/boxes/1/per_user_limit_check", json!(check));
    d
}

fn one_buyer(retry: Value, timeout_ms: u32, dc: f64, dc_delay_ns: u64) -> Value {
    let mut s = scenario(1, 10, 1);
    set(&mut s, "/buyers/retry", retry);
    set(&mut s, "/buyers/timeout_ms", json!(timeout_ms));
    set(&mut s, "/buyers/double_click_prob", json!(dc));
    set(
        &mut s,
        "/buyers/double_click_delay",
        json!({"kind":"constant","ns":dc_delay_ns}),
    );
    if dc > 0.0 || timeout_ms < 3000 {
        set(&mut s, "/skus/0/per_user_limit", json!(1));
    }
    s
}

fn confirmed(d: Value, s: Value) -> (u32, OutcomeCounts) {
    let r = run(&request(d, s, "000000000000002a", 60_000));
    (
        r.engine.model().confirmed_orders_of(0),
        r.engine.model().outcome_counts(),
    )
}

const RETRY2: fn() -> Value = || json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":100}});

#[test]
fn idempotency_claim_and_finish_writes_cost_latency_only_when_enabled() {
    // tiny(): stmt 300 µs, commit 1 ms constant, so the two key writes add exactly 2.6 ms
    let p50 = |idem: bool| {
        let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
        set(&mut d, "/boxes/1/idempotency", json!(idem));
        summary(&run(&request(
            d,
            scenario(1, 10, 1),
            "000000000000002a",
            10_000,
        )))
        .latency
        .p50_ns as i64
    };
    let (on, off) = (p50(true), p50(false));
    assert!((on - off - 2_600_000).abs() <= 30_000, "on {on} off {off}");
}

#[test]
fn idempotency_key_writes_take_the_checkout_pool() {
    // the owner takes a pool connection for its claim, its purchase and its finish
    for (idem, per_request) in [(false, 1), (true, 3)] {
        let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
        set(&mut d, "/boxes/1/idempotency", json!(idem));
        let r = run(&request(
            d,
            scenario(5, 10, 1000),
            "000000000000002a",
            10_000,
        ));
        let waits: u64 = r
            .buckets
            .iter()
            .filter_map(|b| b.histograms.get(r#"pool_wait_ns{box="checkout"}"#))
            .map(|h| h.count)
            .sum();
        assert_eq!(waits, 5 * per_request, "idempotency {idem}");
    }
}

#[test]
fn idempotency_claim_fails_at_once_on_a_down_store() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/idempotency", json!(true));
    set(
        &mut d,
        "/boxes/1/retry",
        json!({"max_attempts": 3, "backoff": {"kind": "fixed", "ms": 100}}),
    );
    let mut s = scenario(5, 10, 1000);
    s["faults"] = json!([{"at_ms": 0, "target": "stock_store",
        "kind": {"kind": "down", "duration_ms": 5000}}]);
    let r = run(&request(d, s, "000000000000002a", 10_000));
    // the real claim answers 503 with no stock-retry loop (idempotency.go)
    assert_eq!(
        counter(&r, r#"requests_total{box="buyers",outcome="error"}"#),
        5
    );
    assert_eq!(counter(&r, r#"retries_total{box="checkout"}"#), 0);
}

#[test]
fn flow_idempotency_key_writes_load_the_checkout_pool() {
    // one connection at ~150 purchases/s: 2.6 ms of key writes per purchase take it near full
    let pool_p99 = |idem: bool| {
        let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
        set(&mut d, "/boxes/1/idempotency", json!(idem));
        set(&mut d, "/boxes/1/pool_size", json!(1));
        let r = run_flow(&flow_request(d, scenario(300, 1000, 2000), 10_000));
        r.buckets
            .iter()
            .filter_map(|b| b.histograms.get(r#"pool_wait_ns{box="checkout"}"#))
            .map(|h| h.p99_ns)
            .max()
            .unwrap_or(0)
    };
    let (on, off) = (pool_p99(true), pool_p99(false));
    assert!(on > 2 * off, "pool wait p99 on {on} off {off}");
}

#[test]
fn client_timeout_then_retry_duplicates_without_idempotency() {
    let (n, o) = confirmed(
        slow_design(false, "none"),
        one_buyer(RETRY2(), 1000, 0.0, 0),
    );
    assert_eq!((n, o.client_timeout, o.buyer_retries), (2, 2, 1));
}

#[test]
fn idempotency_on_retry_waits_for_in_flight_result() {
    let (n, o) = confirmed(slow_design(true, "none"), one_buyer(RETRY2(), 5000, 0.0, 0));
    assert_eq!(n, 1);
    assert_eq!(o.buyer_retries, 0);
    let (n, _) = confirmed(slow_design(true, "none"), one_buyer(RETRY2(), 1000, 0.0, 0));
    assert_eq!(n, 1);
}

#[test]
fn idempotency_waiters_all_get_the_owner_result() {
    // owner a0 (3 s); waiters: double-click a1 (+1 ms), retries a2 (1.1 s) and a3 (2.2 s).
    // Only a3 is still listening when a0 answers at ~3 s.
    let retry3 = json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":100}});
    let (n, o) = confirmed(
        slow_design(true, "none"),
        one_buyer(retry3, 1000, 1.0, 1_000_000),
    );
    assert_eq!(
        (
            n,
            o.ok,
            o.client_timeout,
            o.buyer_retries,
            o.unresolved_attempts
        ),
        (1, 1, 3, 2, 0)
    );
}

#[test]
fn double_click_same_key() {
    assert_eq!(
        double_click_run(false)
            .engine
            .model()
            .confirmed_orders_of(0),
        2
    );
    assert_eq!(
        double_click_run(true).engine.model().confirmed_orders_of(0),
        1
    );
}

#[test]
fn naive_per_user_check_races() {
    let mut d = slow_design(false, "naive");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":2_000_000}),
    );
    assert_eq!(
        confirmed(
            d,
            one_buyer(
                json!({"max_attempts":1,"backoff":{"kind":"none"}}),
                10_000,
                1.0,
                100_000
            )
        )
        .0,
        2
    );
}

#[test]
fn naive_per_user_check_blocks_a_visible_order() {
    // the second click lands after the first order committed (~3.9 ms), so the count sees it
    let mut d = slow_design(false, "naive");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":2_000_000}),
    );
    let (n, o) = confirmed(
        d,
        one_buyer(
            json!({"max_attempts":1,"backoff":{"kind":"none"}}),
            10_000,
            1.0,
            10_000_000,
        ),
    );
    assert_eq!((n, o.limit_exceeded), (1, 1));
}

#[test]
fn unique_constraint_blocks_second_order() {
    let mut d = slow_design(false, "unique_constraint");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":2_000_000}),
    );
    let (n, o) = confirmed(
        d,
        one_buyer(
            json!({"max_attempts":1,"backoff":{"kind":"none"}}),
            10_000,
            1.0,
            100_000,
        ),
    );
    assert_eq!((n, o.unique_violations, o.limit_exceeded), (1, 1, 1));
}

#[test]
fn sold_out_stops_the_buyer() {
    let mut s = scenario(20, 0, 10);
    set(
        &mut s,
        "/buyers/retry",
        json!({"max_attempts":5,"backoff":{"kind":"none"}}),
    );
    let o = run(&request(
        tiny(json!({"kind":"conditional_update"}), "read_committed"),
        s,
        "000000000000002a",
        60_000,
    ))
    .engine
    .model()
    .outcome_counts();
    assert_eq!((o.sold_out, o.buyer_retries), (20, 0));
}

#[test]
fn buyer_behaviour_is_design_independent() {
    // same seed + scenario, different designs → identical (rank, double_click) per buyer
    let mut s = scenario(500, 100, 500);
    set(&mut s, "/buyers/double_click_prob", json!(0.3));
    let a = try_build(&request(
        tiny(json!({"kind":"naive_rmw"}), "read_committed"),
        s.clone(),
        "0000000000000007",
        1,
    ))
    .unwrap();
    let b = try_build(&request(
        slow_design(true, "naive"),
        s,
        "0000000000000007",
        1,
    ))
    .unwrap();
    assert_eq!(a.model().buyer_plans(), b.model().buyer_plans());
}

/// PD1: the model takes its buyers from `buyer_schedule`, the function real mode calls too.
#[test]
fn buyer_schedule_drives_the_model() {
    let mut s = scenario(500, 100, 500);
    set(&mut s, "/buyers/double_click_prob", json!(0.3));
    set(
        &mut s,
        "/buyers/retry",
        json!({"max_attempts":3,"backoff":{"kind":"full_jitter","base_ms":10,"cap_ms":100}}),
    );
    let req = request(
        tiny(json!({"kind":"naive_rmw"}), "read_committed"),
        s.clone(),
        "0000000000000007",
        1,
    );
    let plans = buyer_schedule(&serde_json::from_value(s).unwrap(), req.seed);
    let model = try_build(&req).unwrap();
    let want: Vec<_> = plans
        .iter()
        .map(|p| (p.rank, p.double_click, p.double_click_delay_ns))
        .collect();
    assert_eq!(model.model().buyer_plans(), want);
    let mut order: Vec<_> = plans.iter().map(|p| (p.send_ns, p.buyer)).collect();
    order.sort_unstable();
    assert_eq!(model.model().arrival_order(), order);
    assert!(plans.iter().any(|p| p.double_click) && plans.iter().any(|p| !p.double_click));
    assert!(plans.iter().all(|p| p.retry_backoff_ns.len() == 2));
}

#[test]
fn decorrelated_jitter_stays_in_bounds_and_grows() {
    let b = Backoff::DecorrelatedJitter {
        base_ms: 10,
        cap_ms: 1000,
    };
    let mut r = Xoshiro256PlusPlus::seed_from_u64(42);
    let mut prev = 10_000_000u64;
    let mut max_s = 0u64;
    for n in 1..=200 {
        let s = backoff_ns(&b, n, prev, &mut r);
        assert!(
            s >= 10_000_000 && s <= 1_000_000_000u64.min(prev.saturating_mul(3)),
            "draw {n}: s={s}, prev={prev}"
        );
        max_s = max_s.max(s);
        prev = s;
    }
    assert!(max_s > 100_000_000, "max_s={max_s}");
    assert_eq!(
        backoff_ns(&Backoff::Fixed { ms: 5 }, 1, 999, &mut r),
        5_000_000
    );
}

#[test]
fn skew_moves_sends_not_ranks() {
    let seed = Seed(0x2a);
    let base = scenario(2000, 100, 10_000);
    let mut no_skew = base.clone();
    no_skew["sale"] = json!({"start_ms": 10_000, "clock_skew_max_ms": 0});
    let mut with_skew = base.clone();
    with_skew["sale"] = json!({"start_ms": 10_000, "clock_skew_max_ms": 3000});

    let p0 = buyer_schedule(&serde_json::from_value(no_skew).unwrap(), seed);
    let p1 = buyer_schedule(&serde_json::from_value(with_skew).unwrap(), seed);
    assert_eq!(
        p0.iter().map(|p| p.rank).collect::<Vec<_>>(),
        p1.iter().map(|p| p.rank).collect::<Vec<_>>()
    );
    assert!(p1.iter().any(|p| p.send_ns < 10_000_000_000));
    for (a, b) in p0.iter().zip(&p1) {
        assert!(
            b.send_ns.abs_diff(a.send_ns) <= 3_000_000_000,
            "diff too large: {} vs {}",
            b.send_ns,
            a.send_ns
        );
    }
}

#[test]
fn skew_clamps_at_zero_and_zero_skew_keeps_ranks() {
    let seed = Seed(0x2a);
    let base = scenario(200, 50, 1000);
    let mut huge = base.clone();
    huge["sale"] = json!({"start_ms": 1000, "clock_skew_max_ms": 3_600_000});
    let r = run(&request(
        tiny(json!({"kind":"conditional_update"}), "read_committed"),
        huge,
        "000000000000002a",
        60_000,
    ));
    assert!(!r.summary.truncated);

    let mut zero = base.clone();
    zero["sale"] = json!({"start_ms": 0, "clock_skew_max_ms": 0});
    assert_eq!(
        buyer_schedule(&serde_json::from_value(zero).unwrap(), seed),
        buyer_schedule(&serde_json::from_value(base).unwrap(), seed)
    );
}

#[test]
fn trusted_clocks_sell_before_start() {
    let mut d = preset("04-conditional-update");
    let mut s = scenario(200, 50, 1000);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    s["sale"] = json!({"start_ms": 10_000, "clock_skew_max_ms": 3000});

    let r1 = run(&request(d.clone(), s.clone(), "000000000000002a", 60_000));
    assert!(
        r1.engine.model().first_order_ns() < Some(10_000_000_000),
        "expected early order, got {:?}",
        r1.engine.model().first_order_ns()
    );

    set(&mut d, "/boxes/2/reject_before_start", json!(true));
    let r2 = run(&request(d, s, "000000000000002a", 60_000));
    assert!(
        r2.engine.model().first_order_ns() >= Some(10_000_000_000),
        "expected order >= start, got {:?}",
        r2.engine.model().first_order_ns()
    );
    assert!(
        counter(
            &r2,
            r#"requests_total{box="checkout",outcome="not_started"}"#
        ) > 0
    );
}

#[test]
fn refresh_storm_is_bounded() {
    let run_case = |idem: bool| {
        let mut d = slow_design(idem, "none");
        set(&mut d, "/boxes/1/threads_per_replica", json!(1000));
        set(&mut d, "/boxes/1/pool_size", json!(1000));
        set(&mut d, "/boxes/2/max_connections", json!(1000));
        let mut s = scenario(200, 1000, 1000);
        set(&mut s, "/buyers/timeout_ms", json!(10_000));
        set(
            &mut s,
            "/buyers/refresh",
            json!({"after_ms": 500, "max": 3}),
        );
        set(&mut s, "/skus/0/per_user_limit", json!(1));
        run(&request(d, s, "000000000000002a", 60_000))
    };

    let r_off = run_case(false);
    assert_eq!(counter(&r_off, r#"refreshes_total{box="buyers"}"#), 600);
    assert_eq!(
        summary(&r_off)
            .checks
            .iter()
            .find(|c| c.id == CheckId::DuplicateOrders)
            .unwrap()
            .status,
        CheckStatus::Fail
    );
    assert!(!r_off.summary.truncated);
    assert_eq!(r_off.engine.model().outcome_counts().unresolved_attempts, 0);

    let r_on = run_case(true);
    assert_eq!(
        summary(&r_on)
            .checks
            .iter()
            .find(|c| c.id == CheckId::DuplicateOrders)
            .unwrap()
            .status,
        CheckStatus::Pass
    );
}

/// The loadgen checks patience only before a waiting-room poll, so a retry past it still goes out.
#[test]
fn patience_never_cuts_retries() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/db_timeout_ms", json!(1));
    set(&mut d, "/boxes/1/pool_size", json!(1));
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":50_000_000}),
    );
    let mut s = scenario(50, 50, 100);
    set(
        &mut s,
        "/buyers/retry",
        json!({"max_attempts": 5, "backoff": {"kind": "fixed", "ms": 200}}),
    );
    set(&mut s, "/buyers/patience_ms", json!(100));

    let r = run(&request(d, s, "000000000000002a", 60_000));
    let o = r.engine.model().outcome_counts();
    assert!(o.error > 0);
    assert_eq!(o.abandoned, 0);
    assert!(o.buyer_retries > 0);
    assert_eq!(counter(&r, r#"abandoned_total{box="buyers"}"#), 0);
}
