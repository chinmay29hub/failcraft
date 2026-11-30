mod common;
use common::*;
use failcraft_sim_flashsale::{OutcomeCounts, buyer_schedule};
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
