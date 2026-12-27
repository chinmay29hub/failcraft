mod common;

use common::{
    base_scenario, counter, edge_design, go, max_gauge, request, run, set, summary, with_bots,
};
use failcraft_schema::{CheckId, CheckStatus};
use serde_json::{Value, json};

fn room_box(mode: &str, outflow_per_s: u32, max_active: Option<u32>, verify: bool) -> Value {
    let mut b = json!({
        "id": "room",
        "kind": "waiting_room",
        "mode": mode,
        "outflow_per_s": outflow_per_s,
        "session_ms": 60_000,
        "poll_ms": 1000,
        "datacenters": 1,
        "sync_ms": 500,
        "verify_at_checkout": verify
    });
    if let Some(m) = max_active {
        b["max_active"] = json!(m);
    }
    b
}

fn room_design(mode: &str, outflow: u32, max_active: Option<u32>, verify: bool) -> Value {
    edge_design(&[room_box(mode, outflow, max_active, verify)])
}

fn room_scenario() -> Value {
    let mut s = base_scenario();
    set(
        &mut s,
        "/buyers/arrival",
        json!({"kind": "uniform", "window_ms": 4000}),
    );
    s
}

fn check(r: &common::Run, id: CheckId) -> (CheckStatus, f64) {
    let c = summary(r).checks.into_iter().find(|c| c.id == id).unwrap();
    (c.status, c.value)
}

#[test]
fn fifo_and_fair_timestamp_are_fair_random_is_not() {
    let run_mode = |mode| go(room_design(mode, 100, None, false), room_scenario(), 30_000);
    let r_fifo = run_mode("fifo");
    let r_fair = run_mode("fair_timestamp");
    let r_rand = run_mode("random");

    for (name, r) in [("fifo", &r_fifo), ("fair", &r_fair), ("rand", &r_rand)] {
        assert_eq!(
            check(r, CheckId::Oversold).0,
            CheckStatus::Pass,
            "{name} oversold"
        );
    }
    let (_, f_fifo) = check(&r_fifo, CheckId::Fairness);
    let (_, f_fair) = check(&r_fair, CheckId::Fairness);
    let (_, f_rand) = check(&r_rand, CheckId::Fairness);
    assert!(f_fifo >= 0.9, "fifo fairness {f_fifo}");
    assert!(f_fair >= 0.9, "fair_timestamp fairness {f_fair}");
    assert!(f_rand < 0.9, "random fairness {f_rand}");
    assert!(f_rand < f_fair, "random {f_rand} < fair {f_fair}");
}

#[test]
fn shuffled_prequeue_randomises_only_early_arrivals() {
    let mut s = room_scenario();
    set(
        &mut s,
        "/sale",
        json!({"start_ms": 2000, "clock_skew_max_ms": 0}),
    );
    let r_shuf = go(
        room_design("shuffled_prequeue", 100, None, false),
        s.clone(),
        30_000,
    );
    let r_fifo = go(room_design("fifo", 100, None, false), s, 30_000);

    let (_, f_shuf) = check(&r_shuf, CheckId::Fairness);
    let (_, f_fifo) = check(&r_fifo, CheckId::Fairness);
    assert!(
        f_shuf < f_fifo,
        "shuffled fairness ({f_shuf}) < fifo ({f_fifo})"
    );

    let plans = r_shuf.engine.model().buyer_plans();
    let arr: std::collections::HashMap<u32, u64> = r_shuf
        .engine
        .model()
        .arrival_order()
        .iter()
        .map(|&(t, id)| (id, t))
        .collect();
    let _ = plans;
    let post: Vec<(u64, u32)> = r_shuf
        .engine
        .model()
        .room_admissions()
        .into_iter()
        .filter(|&(_, id)| arr[&id] > 2_000_000_000)
        .collect();
    let mut by_arrival: Vec<u32> = post.iter().map(|&(_, id)| id).collect();
    by_arrival.sort_by_key(|id| arr[id]);
    let in_admission: Vec<u32> = post.iter().map(|&(_, id)| id).collect();
    assert!(!post.is_empty());
    assert_eq!(in_admission, by_arrival, "post-start arrivals must be FIFO");
}

#[test]
fn room_shields_checkout() {
    let r_with = go(
        room_design("fifo", 100, None, false),
        room_scenario(),
        30_000,
    );
    let r_without = go(edge_design(&[]), room_scenario(), 30_000);
    let q_with = max_gauge(&r_with, r#"queue_depth{box="checkout"}"#);
    let q_without = max_gauge(&r_without, r#"queue_depth{box="checkout"}"#);
    assert!(
        q_with < q_without,
        "expected checkout queue {q_with} < {q_without}"
    );
}

#[test]
fn session_expiry_requeues() {
    let mut b = room_box("fifo", 100, None, false);
    b["session_ms"] = json!(500);
    let mut d = edge_design(&[b]);
    set(
        &mut d,
        "/boxes/3/app_time",
        json!({"kind": "constant", "ns": 1_000_000_000}),
    );
    let s = room_scenario();
    let r = go(d, s, 30_000);
    assert!(counter(&r, r#"sessions_expired_total{box="room"}"#) > 0);
}

#[test]
fn held_attempts_end_with_the_run() {
    let r = go(room_design("fifo", 1, None, false), room_scenario(), 20_000);
    assert!(!r.summary.truncated);
    assert_eq!(check(&r, CheckId::Oversold).0, CheckStatus::Pass);
    assert_eq!(check(&r, CheckId::PaymentOrderMatch).0, CheckStatus::Pass);
    assert_eq!(check(&r, CheckId::Undersold).0, CheckStatus::Pass);
}

#[test]
fn verify_blocks_bypassing_bots() {
    let bots = json!({
        "count": 20,
        "accounts_per_bot": 25,
        "arrival": {"kind": "spike", "window_ms": 100},
        "attempts_per_account": 1,
        "gap": {"kind": "constant", "ns": 50_000_000},
        "solve_prob": 0.3,
        "adapt": false
    });
    let (d1, s1) = with_bots(
        room_design("fifo", 100, None, true),
        room_scenario(),
        "lb",
        bots.clone(),
    );
    let r1 = run(&request(d1, s1, "000000000000002a", 30_000));
    assert_eq!(
        counter(&r1, r#"bot_orders_confirmed_total{sku="sku-0"}"#),
        0
    );
    assert!(counter(&r1, r#"requests_total{box="checkout",outcome="blocked"}"#) > 0);

    let (d0, s0) = with_bots(
        room_design("fifo", 100, None, false),
        room_scenario(),
        "lb",
        bots,
    );
    let r0 = run(&request(d0, s0, "000000000000002a", 30_000));
    assert!(counter(&r0, r#"bot_orders_confirmed_total{sku="sku-0"}"#) > 0);
}

#[test]
fn patience_abandons_in_room() {
    let mut s = room_scenario();
    s["buyers"]["patience_ms"] = json!(2000);
    let r = go(room_design("fifo", 10, None, false), s, 30_000);
    assert!(counter(&r, r#"abandoned_total{box="buyers"}"#) > 0);
}

#[test]
fn overshoot_with_many_datacenters() {
    let run_dc = |dcs| {
        let mut b = room_box("fifo", 500, Some(50), false);
        b["datacenters"] = json!(dcs);
        b["sync_ms"] = json!(2000);
        let r = go(edge_design(&[b]), room_scenario(), 30_000);
        max_gauge(&r, r#"overshoot{box="room"}"#)
    };
    assert!(run_dc(8) > 0.0);
    assert_eq!(run_dc(1), 0.0);
}
