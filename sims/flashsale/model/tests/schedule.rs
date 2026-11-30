//! P6a Task 2: the wire buyer schedule the real-mode traffic generator replays.

mod common;

use std::str::FromStr;

use common::{preset, request, scenario_file, set, try_build};
use failcraft_schema::{BuyerSchedule, FlashSaleParams, Seed};
use failcraft_sim_flashsale::real::schedule;
use serde_json::{Value, json};

const SEED: &str = "000000000000002a";

fn params(design: &str, scenario: Value) -> FlashSaleParams {
    serde_json::from_value(json!({"design": preset(design), "scenario": scenario})).unwrap()
}

fn default_params() -> FlashSaleParams {
    params("01-naive-rmw", scenario_file("alibaba-2012-mini"))
}

fn sched(p: &FlashSaleParams, seed: &str, end_ns: u64) -> BuyerSchedule {
    schedule(p, Seed::from_str(seed).unwrap(), end_ns)
}

#[test]
fn schedule_is_design_independent() {
    let s = scenario_file("alibaba-2012-mini");
    let a = sched(&params("01-naive-rmw", s.clone()), SEED, u64::MAX);
    let b = sched(&params("04-conditional-update", s), SEED, u64::MAX);
    assert_eq!(a, b);
}

#[test]
fn schedule_is_seed_sensitive() {
    let p = default_params();
    assert_ne!(
        sched(&p, "0000000000000001", u64::MAX).plans,
        sched(&p, "0000000000000002", u64::MAX).plans
    );
}

#[test]
fn plans_are_sorted_and_complete() {
    let p = default_params();
    let s = sched(&p, SEED, u64::MAX);
    assert_eq!(s.plans.len(), p.scenario.buyers.count as usize);
    assert_eq!(s.timeout_ns, 10_000_000_000);
    assert!(
        s.plans
            .windows(2)
            .all(|w| (w[0].send_ns, w[0].buyer) < (w[1].send_ns, w[1].buyer))
    );
    let mut seen: Vec<u32> = s.plans.iter().map(|p| p.buyer).collect();
    seen.sort_unstable();
    assert!(seen.iter().copied().eq(0..p.scenario.buyers.count));
    for (i, pl) in s.plans.iter().enumerate() {
        assert_eq!(pl.rank as usize, i);
        assert!(pl.send_ns >= pl.arrive_ns);
        assert_eq!(pl.key, format!("b{}-i0", pl.buyer));
        assert_eq!(pl.sku, "sku-0");
    }
}

#[test]
fn backoffs_follow_the_policy() {
    let with = |max_attempts: u32, backoff: Value| {
        let mut sc = scenario_file("alibaba-2012-mini");
        set(
            &mut sc,
            "/buyers/retry",
            json!({"max_attempts": max_attempts, "backoff": backoff}),
        );
        sched(&params("01-naive-rmw", sc), SEED, u64::MAX)
    };
    let exp = with(
        3,
        json!({"kind": "exponential", "base_ms": 10, "cap_ms": 100}),
    );
    assert!(
        exp.plans
            .iter()
            .all(|p| p.retry_backoff_ns == [10_000_000, 20_000_000])
    );

    let jit = with(
        3,
        json!({"kind": "full_jitter", "base_ms": 10, "cap_ms": 100}),
    );
    assert!(jit.plans.iter().all(|p| p.retry_backoff_ns.len() == 2
        && p.retry_backoff_ns[0] <= 10_000_000
        && p.retry_backoff_ns[1] <= 20_000_000));
    let first = jit.plans[0].retry_backoff_ns.clone();
    assert!(
        jit.plans.iter().any(|p| p.retry_backoff_ns != first),
        "jitter must differ across buyers"
    );

    let one = with(1, json!({"kind": "none"}));
    assert!(one.plans.iter().all(|p| p.retry_backoff_ns.is_empty()));
}

#[test]
fn double_click_share_matches_probability() {
    let mut sc = scenario_file("alibaba-2012-mini");
    set(&mut sc, "/buyers/count", json!(20_000));
    set(&mut sc, "/buyers/double_click_prob", json!(0.25));
    let s = sched(&params("01-naive-rmw", sc), SEED, u64::MAX);
    let share = s
        .plans
        .iter()
        .filter(|p| p.double_click_ns.is_some())
        .count() as f64
        / s.plans.len() as f64;
    assert!((0.23..=0.27).contains(&share), "share {share}");
    assert!(
        s.plans
            .iter()
            .filter_map(|p| p.double_click_ns.map(|d| d >= p.send_ns))
            .all(|ok| ok)
    );
}

#[test]
fn schedule_cuts_at_the_end() {
    let p = default_params();
    let end = 1_000_000_000;
    let s = sched(&p, SEED, end);
    assert!(!s.plans.is_empty() && s.plans.len() < p.scenario.buyers.count as usize);
    assert!(s.plans.iter().all(|p| p.send_ns < end));
    assert!(
        s.plans
            .iter()
            .filter_map(|p| p.double_click_ns)
            .all(|d| d < end)
    );
    // some double click was cut while its buyer stayed
    let full = sched(&p, SEED, u64::MAX);
    assert!(
        s.plans.iter().any(|p| p.double_click_ns.is_none()
            && full.plans[p.rank as usize].double_click_ns.is_some())
    );
}

#[test]
fn wire_schedule_matches_model_buyers() {
    let design = preset("01-naive-rmw");
    let sc = scenario_file("alibaba-2012-mini");
    let model = try_build(&request(design.clone(), sc.clone(), SEED, 60_000)).unwrap();
    let s = sched(&params("01-naive-rmw", sc), SEED, u64::MAX);
    let order: Vec<(u64, u32)> = s.plans.iter().map(|p| (p.send_ns, p.buyer)).collect();
    assert_eq!(model.model().arrival_order(), order);
    let bp = model.model().buyer_plans();
    for p in &s.plans {
        let (rank, dc, delay) = bp[p.buyer as usize];
        assert_eq!(rank, p.rank);
        assert_eq!(dc, p.double_click_ns.is_some());
        if let Some(d) = p.double_click_ns {
            assert_eq!(delay, d - p.send_ns);
        }
    }
}
