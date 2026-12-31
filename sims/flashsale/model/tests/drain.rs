//! `options.drain_ms`: the model keeps handling in-flight work past `duration_ms`, as a real run
//! drains, but starts no client send after it.
mod common;

use common::*;
use serde_json::{Value, json};

fn buyer_replies(r: &Run) -> u64 {
    r.counters
        .iter()
        .filter(|(id, _)| id.starts_with(r#"requests_total{box="buyers","#))
        .map(|(_, n)| n)
        .sum()
}

#[test]
fn drain_finishes_in_flight_work_and_starts_no_send() {
    let d = store_design(pg_box(
        "pg",
        json!({"kind": "conditional_update"}),
        "read_committed",
    ));
    let s = scenario(2000, 1_000_000, 2000); // arrivals spread over 2 s, stock never runs out
    let req = |duration_ms, drain_ms| {
        let mut r = request(d.clone(), s.clone(), "000000000000002a", duration_ms);
        r.options.drain_ms = drain_ms;
        r
    };
    let cut = run(&req(1000, 0));
    let drained = run(&req(1000, 9000));
    let longer = run(&req(10_000, 0));
    let (c, dr, l) = (
        buyer_replies(&cut),
        buyer_replies(&drained),
        buyer_replies(&longer),
    );
    assert!(
        dr > c,
        "the drain finishes the requests in flight at 1 s: {dr} vs {c}"
    );
    assert!(
        dr < l,
        "no buyer arrives after 1 s: {dr} vs {l} with a 10 s run"
    );
    assert_eq!(l, 2000, "every buyer of the longer run gets a reply");
}

/// Counter `id` summed over the buckets that start at or after `from_ms`.
fn counter_from(r: &Run, id: &str, from_ms: u64) -> u64 {
    r.buckets
        .iter()
        .filter(|b| b.start_ns >= from_ms * 1_000_000)
        .map(|b| b.counters.get(id).copied().unwrap_or(0))
        .sum()
}

fn fifo_room_request(duration_ms: u64, drain_ms: u64) -> failcraft_schema::RunRequest {
    let room = json!({
        "id": "room", "kind": "waiting_room", "mode": "fifo", "outflow_per_s": 100,
        "session_ms": 60_000, "poll_ms": 1000, "datacenters": 1, "sync_ms": 500,
        "verify_at_checkout": false
    });
    let mut s = base_scenario(); // double clicks and client retries
    set(
        &mut s,
        "/buyers/arrival",
        json!({"kind": "uniform", "window_ms": 2000}),
    );
    set(&mut s, "/buyers/patience_ms", json!(2500));
    let mut r = request(edge_design(&[room]), s, "000000000000002a", duration_ms);
    r.options.drain_ms = drain_ms;
    r
}

#[test]
fn drain_admits_no_held_room_buyer_and_records_no_give_up() {
    // checkout replies in the buckets from 3 s
    let checkouts = |r: &Run| -> u64 {
        r.buckets
            .iter()
            .filter(|b| b.start_ns >= 3_000_000_000)
            .flat_map(|b| &b.counters)
            .filter(|(id, _)| id.starts_with(r#"requests_total{box="checkout","#))
            .map(|(_, n)| n)
            .sum()
    };
    // without a drain the room keeps admitting 100/s from its queue long after 2 s
    let longer = run(&fifo_room_request(10_000, 0));
    assert!(checkouts(&longer) > 0, "the room still holds buyers at 2 s");
    let drained = run(&fifo_room_request(2000, 8000));
    // what was sent before 2 s finishes within milliseconds; nothing reaches checkout later
    assert_eq!(checkouts(&drained), 0);
    // held buyers give up from 2.5 s after they queue: never in the drain
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    assert!(counter_from(&longer, abandoned, 2000) > 0);
    assert_eq!(counter_from(&drained, abandoned, 2000), 0);
}

#[test]
fn drain_ends_running_faults_and_starts_none() {
    let mut s = base_scenario();
    set(&mut s, "/buyers/timeout_ms", json!(2000));
    s["faults"] = json!([
        {"at_ms": 500, "target": "stock_store", "kind": {"kind": "kill"}},
        {"at_ms": 8000, "target": "payment_provider", "kind": {"kind": "latency", "latency_ms": 50, "duration_ms": 100}}
    ]);
    let mut req = request(base_design(), s, "000000000000002a", 1000);
    req.options.drain_ms = 9000;
    let r = run(&req);
    let kill = r#"fault_active{kind="kill",role="stock_store"}"#;
    let latency = r#"fault_active{kind="latency",role="payment_provider"}"#;
    assert_eq!(max_gauge(&r, kill), 1.0, "the kill starts before the end");
    // requests sent before 1 s still wait on the dead store; the kill is undone once the last
    // one has timed out, by 3 s (the fault cut)
    assert_eq!(
        gauge_at(&r, kill, 1000),
        Some(1.0),
        "the kill outlives the end"
    );
    assert_eq!(gauge_at(&r, kill, 3000), Some(0.0), "until the cut");
    assert_eq!(
        max_gauge(&r, latency),
        0.0,
        "a fault due after the cut never starts"
    );
    // the kill fails checkouts, which buyers retry; none due after the end is counted
    let retries = r#"retries_total{box="buyers"}"#;
    assert!(counter(&r, retries) > 0);
    assert_eq!(counter_from(&r, retries, 1000), 0);
}

/// Counters whose id contains `pat`, summed over the buckets in `[from_ms, to_ms)`.
fn sum_between(r: &Run, pat: &str, from_ms: u64, to_ms: u64) -> u64 {
    r.buckets
        .iter()
        .filter(|b| (from_ms * 1_000_000..to_ms * 1_000_000).contains(&b.start_ns))
        .flat_map(|b| &b.counters)
        .filter(|(id, _)| id.contains(pat))
        .map(|(_, n)| n)
        .sum()
}

#[test]
fn drain_sends_no_bot_request_after_the_end() {
    let bots = json!({
        "count": 20, "accounts_per_bot": 25, "arrival": {"kind": "spike", "window_ms": 100},
        "attempts_per_account": 3, "gap": {"kind": "constant", "ns": 50_000_000},
        "solve_prob": 0.3, "adapt": true
    });
    // a light load, no stock conflicts and a slow payment: bot requests are in flight at the end
    // and all done 30 ms later
    let mut d0 = base_design();
    set(
        &mut d0,
        "/boxes/3/strategy",
        json!({"kind": "conditional_update"}),
    );
    set(&mut d0, "/boxes/4/latency/ns", json!(30_000_000));
    let mut s0 = scenario(10, 1_000_000, 100);
    set(&mut s0, "/skus/0/per_user_limit", json!(1));
    let (d, s) = with_bots(d0, s0, "lb", bots);
    let req = |duration_ms, drain_ms| {
        let mut r = request(d.clone(), s.clone(), "000000000000002a", duration_ms);
        r.options.drain_ms = drain_ms;
        r
    };
    let bot = r#"box="bots""#;
    let (cut, drained, longer) = (
        run(&req(500, 0)),
        run(&req(500, 9500)),
        run(&req(10_000, 0)),
    );
    assert!(
        sum_between(&longer, bot, 600, 10_000) > 0,
        "bots still send after 0.5 s"
    );
    // replies to bot requests in flight at 0.5 s land within the payment's 30 ms
    assert!(sum_between(&drained, bot, 0, 10_000) > sum_between(&cut, bot, 0, 10_000));
    assert_eq!(sum_between(&drained, bot, 600, 10_000), 0);
}

#[test]
fn drain_admits_no_polling_room_buyer() {
    let room = json!({
        "id": "room", "kind": "waiting_room", "mode": "fair_timestamp", "outflow_per_s": 100,
        "session_ms": 60_000, "poll_ms": 1000, "datacenters": 1, "sync_ms": 500,
        "verify_at_checkout": false
    });
    let d = edge_design(&[room]);
    let req = |duration_ms, drain_ms| {
        let mut r = request(d.clone(), base_scenario(), "000000000000002a", duration_ms);
        r.options.drain_ms = drain_ms;
        r
    };
    let after = |r: &Run, from_ns| {
        r.engine
            .model()
            .room_admissions()
            .iter()
            .filter(|(t, _)| *t >= from_ns)
            .count()
    };
    let checkout = r#"requests_total{box="checkout","#;
    let longer = run(&req(10_000, 0));
    assert!(
        after(&longer, 2_000_000_000) > 0,
        "polls admit buyers after 2 s"
    );
    assert!(sum_between(&longer, checkout, 3000, 10_000) > 0);
    let drained = run(&req(2000, 8000));
    assert!(after(&drained, 0) > 0, "polls admit buyers before 2 s");
    assert_eq!(after(&drained, 2_000_000_000), 0);
    // server-side retries of requests sent before 2 s are over by 3 s
    assert_eq!(sum_between(&drained, checkout, 3000, 10_000), 0);
}

/// Gauge `id` at the end of the bucket that starts at `ms`.
fn gauge_at(r: &Run, id: &str, ms: u64) -> Option<f64> {
    r.buckets
        .iter()
        .take_while(|b| b.start_ns <= ms * 1_000_000)
        .filter_map(|b| b.gauges.get(id).copied())
        .last()
}

#[test]
fn drain_keeps_a_pause_until_in_flight_requests_resolve() {
    // As a real run reverts its faults only once the last request sent before the end has its
    // reply or timed out: here the 1 s timeouts of the requests blocked by the pause, at ~2 s.
    let mut s = base_scenario();
    set(&mut s, "/buyers/timeout_ms", json!(1000));
    s["faults"] = json!([
        {"at_ms": 500, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 5000}},
        {"at_ms": 1500, "target": "payment_provider", "kind": {"kind": "latency", "latency_ms": 50, "duration_ms": 5000}},
        {"at_ms": 7000, "target": "payment_provider", "kind": {"kind": "down", "duration_ms": 100}}
    ]);
    let mut req = request(base_design(), s, "000000000000002a", 1000);
    req.options.drain_ms = 9000;
    let r = run(&req);
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let timeouts = r#"requests_total{box="buyers",outcome="timeout"}"#;
    assert_eq!(
        sum_between(&r, confirmed, 600, 1900),
        0,
        "the pause holds past the end"
    );
    assert!(
        sum_between(&r, timeouts, 1500, 2000) > 0,
        "requests blocked by it time out"
    );
    // the statements it blocked go on at the cut, not at its scheduled end at 5.5 s
    assert!(sum_between(&r, confirmed, 2000, 3000) > 0);
    // so do the statements sent to it while paused: released at the cut, the backlog (three
    // commits a request with the idempotency key writes) drains by ~6 s, where one released at
    // the scheduled 5.5 s end would only start
    assert_eq!(sum_between(&r, r#"box="pg""#, 7000, 10_000), 0);
    let pause = r#"fault_active{kind="pause",role="stock_store"}"#;
    let latency = r#"fault_active{kind="latency",role="payment_provider"}"#;
    let down = r#"fault_active{kind="down",role="payment_provider"}"#;
    assert_eq!(gauge_at(&r, pause, 1500), Some(1.0));
    assert_eq!(gauge_at(&r, pause, 2100), Some(0.0));
    assert_eq!(
        max_gauge(&r, latency),
        1.0,
        "a fault due after the end but before the cut starts"
    );
    assert_eq!(
        gauge_at(&r, latency, 2100),
        Some(0.0),
        "and ends at the cut"
    );
    assert_eq!(
        max_gauge(&r, down),
        0.0,
        "a fault due after the cut never starts"
    );
}

#[test]
fn drain_cuts_faults_soon_after_the_end_when_in_flight_requests_finish() {
    // a light load and a 100 ms payment latency: the requests in flight at 1 s all have their
    // replies by ~1.2 s
    let mut s = scenario(100, 1_000_000, 1000);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    s["faults"] = json!([
        {"at_ms": 500, "target": "payment_provider", "kind": {"kind": "latency", "latency_ms": 100, "duration_ms": 5000}},
        {"at_ms": 2000, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 100}}
    ]);
    let mut req = request(base_design(), s, "000000000000002a", 1000);
    req.options.drain_ms = 9000;
    let r = run(&req);
    let latency = r#"fault_active{kind="latency",role="payment_provider"}"#;
    let pause = r#"fault_active{kind="pause",role="stock_store"}"#;
    assert_eq!(
        gauge_at(&r, latency, 1000),
        Some(1.0),
        "still on after the end"
    );
    assert_eq!(gauge_at(&r, latency, 1500), Some(0.0), "off at the cut");
    assert_eq!(max_gauge(&r, pause), 0.0);
}

#[test]
fn zero_drain_hashes_as_no_drain_option() {
    let req = fifo_room_request(3000, 0);
    let mut v = serde_json::to_value(&req).unwrap();
    assert!(v["options"].get("drain_ms").is_none());
    v["options"]["drain_ms"] = json!(0);
    let explicit: failcraft_schema::RunRequest = serde_json::from_value(v).unwrap();
    let (a, b) = (run(&req), run(&explicit));
    assert_eq!(a.summary.result_hash, b.summary.result_hash);
    assert_eq!(a.summary.output_hash, b.summary.output_hash);
}

#[test]
fn flow_refuses_a_drain() {
    let mut r = flow_request(
        store_design(pg_box(
            "pg",
            json!({"kind": "conditional_update"}),
            "read_committed",
        )),
        scenario(10, 10, 100),
        1000,
    );
    r.options.drain_ms = 10;
    assert!(
        try_build_flow(&r)
            .err()
            .is_some_and(|e| e.contains("drain_ms works only with the exact engine"))
    );
}

/// Start of the last bucket with a buyer reply (or give-up), in ms.
fn last_reply_ms(r: &Run) -> u64 {
    r.buckets
        .iter()
        .filter(|b| {
            b.counters
                .iter()
                .any(|(id, &n)| id.starts_with(r#"requests_total{box="buyers","#) && n > 0)
        })
        .map(|b| b.start_ns / 1_000_000)
        .max()
        .expect("buyers got replies")
}

#[test]
fn drain_cuts_faults_before_the_end_once_every_buyer_is_done() {
    // as the real generator returns once every buyer is done, even long before its end
    let mut s = scenario(200, 1_000_000, 1000);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    set(&mut s, "/buyers/timeout_ms", json!(1000));
    s["faults"] = json!([
        {"at_ms": 500, "target": "stock_store", "kind": {"kind": "kill"}},
        {"at_ms": 8000, "target": "payment_provider", "kind": {"kind": "latency", "latency_ms": 50, "duration_ms": 100}}
    ]);
    let mut req = request(base_design(), s, "000000000000002a", 10_000);
    req.options.drain_ms = 1000;
    let r = run(&req);
    let kill = r#"fault_active{kind="kill",role="stock_store"}"#;
    let latency = r#"fault_active{kind="latency",role="payment_provider"}"#;
    let last = last_reply_ms(&r);
    assert!(last < 3000, "every buyer is done by {last} ms");
    assert_eq!(gauge_at(&r, kill, last - 100), Some(1.0));
    assert_eq!(
        gauge_at(&r, kill, last),
        Some(0.0),
        "undone with the last reply"
    );
    assert_eq!(
        max_gauge(&r, latency),
        0.0,
        "a fault due after that never starts"
    );
}

#[test]
fn drain_cuts_faults_when_the_rest_of_the_arrivals_fall_after_the_end() {
    // the real generator never sends a plan due after its end, so it cannot hold faults on
    let mut s = scenario(6, 1_000_000, 12_000);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    s["faults"] = json!([
        {"at_ms": 0, "target": "payment_provider", "kind": {"kind": "latency", "latency_ms": 50, "duration_ms": 20000}}
    ]);
    let mut req = request(base_design(), s, "000000000000002a", 5000);
    req.options.drain_ms = 5000;
    let r = run(&req);
    let latency = r#"fault_active{kind="latency",role="payment_provider"}"#;
    let last = last_reply_ms(&r);
    assert!(
        last < 4900,
        "the last buyer before the end is done by {last} ms"
    );
    assert_eq!(gauge_at(&r, latency, last - 100), Some(1.0));
    assert_eq!(
        gauge_at(&r, latency, last),
        Some(0.0),
        "undone with the last reply"
    );
}

#[test]
fn drain_keeps_faults_while_buyers_wait_in_a_room() {
    // a fifo room admits 100/s: 300 buyers queued in the first 0.5 s get in over ~3 s, each
    // served within a tick, so no reply is awaited between admissions
    let room = json!({
        "id": "room", "kind": "waiting_room", "mode": "fifo", "outflow_per_s": 100,
        "session_ms": 60_000, "poll_ms": 1000, "datacenters": 1, "sync_ms": 500,
        "verify_at_checkout": false
    });
    let mut s = scenario(300, 1_000_000, 500);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    s["faults"] = json!([
        {"at_ms": 0, "target": "payment_provider", "kind": {"kind": "latency", "latency_ms": 1, "duration_ms": 9000}}
    ]);
    let mut req = request(edge_design(&[room]), s, "000000000000002a", 10_000);
    req.options.drain_ms = 1000;
    let r = run(&req);
    let latency = r#"fault_active{kind="latency",role="payment_provider"}"#;
    let last = last_reply_ms(&r);
    assert!(
        (2500..4000).contains(&last),
        "the room admits the last buyer at {last} ms"
    );
    assert_eq!(
        gauge_at(&r, latency, last - 100),
        Some(1.0),
        "on while buyers wait"
    );
    assert_eq!(gauge_at(&r, latency, last), Some(0.0));
}

#[test]
fn drain_rolls_an_argo_rollout_back_at_the_cut() {
    let canary = |at_ms: u32| {
        json!({"kind": "canary", "at_ms": at_ms, "error_rate": 1.0,
            "steps": [{"kind": "set_weight", "weight_pct": 50}, {"kind": "pause"}]})
    };
    let go = |rollout| {
        let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
        set(&mut d, "/boxes/1/replicas", json!(4));
        let mut d = with_deployment(d, Some(500), (0, 0, 0));
        set_box(&mut d, "dep", "/rollout", rollout);
        let mut req = request(d, scenario(100, 1_000_000, 1000), "000000000000002a", 1000);
        req.options.drain_ms = 9000;
        run(&req)
    };
    let ready = r#"pods{box="dep",state="ready"}"#;
    let bad = r#"errors_total{box="checkout",code="bad_release"}"#;
    let r = go(canary(0));
    assert_eq!(
        max_gauge(&r, ready),
        6.0,
        "2 canary pods next to the 4 stable ones"
    );
    assert!(counter(&r, bad) > 0);
    assert_eq!(
        gauge_at(&r, ready, 9900),
        Some(4.0),
        "the cut rolls it back"
    );
    let late = go(canary(5000));
    assert_eq!(
        max_gauge(&late, ready),
        4.0,
        "a rollout due after the cut never starts"
    );
}

#[test]
fn drain_keeps_a_cdn_held_requests_deadline_from_its_send() {
    // the origin answers after 1.5 s; the clients gave up 1 s after their send
    let cdn = json!({
        "id": "cdn", "kind": "cdn", "edge_time": {"kind": "constant", "ns": 2_000_000},
        "ttl_ms": 500, "stale_ms": 0, "swr": "none", "collapsing": true, "cacheable": true,
        "hit_for_miss": false, "origin_time": {"kind": "constant", "ns": 1_500_000_000},
        "origin_concurrency": 4
    });
    let mut s = scenario(20, 1_000_000, 100);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    set(&mut s, "/buyers/timeout_ms", json!(1000));
    let req = |drain_ms| {
        let mut d = edge_design(std::slice::from_ref(&cdn));
        set_box(
            &mut d,
            "pg",
            "/strategy",
            json!({"kind": "conditional_update"}),
        );
        let mut r = request(d, s.clone(), "000000000000002a", 5000);
        r.options.drain_ms = drain_ms;
        r
    };
    let timeouts = r#"requests_total{box="buyers",outcome="timeout"}"#;
    // without a drain the deadline restarts after the fetch (kept for the hashes)
    assert_eq!(counter(&run(&req(0)), timeouts), 0);
    assert_eq!(counter(&run(&req(5000)), timeouts), 20);
}

#[test]
fn drain_keeps_faults_until_a_lottery_draws() {
    // entrants are answered at once, then poll at the draw at 3 s; winners buy after it
    let lottery = json!({
        "id": "lottery", "kind": "lottery", "entry_window_ms": 3000, "tokens": 50,
        "dedupe": true, "token_ttl_ms": 60_000,
        "notify": {"kind": "uniform", "min_ns": 0, "max_ns": 200_000_000},
        "verify_at_checkout": false
    });
    let mut s = scenario(100, 1_000_000, 500);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    s["faults"] = json!([
        {"at_ms": 0, "target": "payment_provider", "kind": {"kind": "latency", "latency_ms": 1, "duration_ms": 9000}}
    ]);
    let mut req = request(edge_design(&[lottery]), s, "000000000000002a", 10_000);
    req.options.drain_ms = 1000;
    let r = run(&req);
    let latency = r#"fault_active{kind="latency",role="payment_provider"}"#;
    let last = last_reply_ms(&r);
    assert!(
        (3000..5000).contains(&last),
        "the last winner buys at {last} ms"
    );
    assert_eq!(
        gauge_at(&r, latency, 2000),
        Some(1.0),
        "on while entrants wait"
    );
    assert_eq!(gauge_at(&r, latency, last - 100), Some(1.0));
    assert_eq!(gauge_at(&r, latency, last), Some(0.0));
}

/// A drain run of `d` whose `target` pauses from 0.5 s for 20 s: buyers time out at 1 s, so the
/// fault cut lands at ~2 s, long before the pause's scheduled end at 20.5 s.
fn paused_drain(d: Value, target: &str, count: u32) -> Run {
    let mut s = scenario(count, 1_000_000, 1000);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    set(&mut s, "/buyers/timeout_ms", json!(1000));
    s["faults"] = json!([
        {"at_ms": 500, "target": target, "kind": {"kind": "pause", "duration_ms": 20_000}}
    ]);
    let mut req = request(d, s, "000000000000002a", 1000);
    req.options.drain_ms = 30_000;
    run(&req)
}

/// What a pause held goes on at the cut (~2 s), and its late copy at the pause's end never runs.
fn released_once_at_the_cut(r: &Run, pat: &str) {
    let at_cut = sum_between(r, pat, 2000, 3000);
    let later = sum_between(r, pat, 20_000, 40_000);
    assert!(at_cut > 0, "{pat}: released at the cut");
    assert_eq!(later, 0, "{pat}: nothing runs again at the pause's end");
}

#[test]
fn drain_cut_releases_a_paused_payment_call_once() {
    // a payment timeout past the pause: the call waits out the pause rather than timing out
    let mut d = base_design();
    set(&mut d, "/boxes/4/timeout_ms", json!(60_000));
    let r = paused_drain(d, "payment_provider", 200);
    released_once_at_the_cut(&r, r#"box="pay""#);
}

#[test]
fn drain_cut_releases_a_paused_rate_limiter_backend_hop_once() {
    let limiter = json!({
        "id": "limiter", "kind": "rate_limiter", "algorithm": "token_bucket",
        "rate_per_s": 10_000, "burst": 10_000, "window_ms": 1000, "scope": {"kind": "global"},
        "on_backend_down": "fail_open", "backend_rtt": {"kind": "constant", "ns": 1_000_000}
    });
    let mut d = edge_design(&[limiter]);
    push_box(
        &mut d,
        json!({"id": "backend", "kind": "cache_kv", "flavor": "valkey",
               "cmd_time": {"kind": "constant", "ns": 20_000},
               "script_time": {"kind": "constant", "ns": 50_000},
               "strategy": {"kind": "lua_reservation"}}),
    );
    push_link(&mut d, "limiter", "backend", "ratelimit_backend");
    let r = paused_drain(d, "ratelimit_backend", 200);
    released_once_at_the_cut(&r, r#"box="checkout""#);
}

#[test]
fn drain_cut_releases_a_paused_group_commit_writer_once() {
    let d = store_design(pg_box(
        "pg",
        json!({"kind": "group_commit", "max_batch": 32, "max_wait_us": 500}),
        "read_committed",
    ));
    let r = paused_drain(d, "stock_store", 200);
    released_once_at_the_cut(&r, r#"box="pg""#);
}

#[test]
fn drain_cut_keeps_work_whose_pause_ended_before_the_cut_on_time() {
    // the pause ends at 1.5 s, before the cut (~2 s): calls it held finish at 1.5 + 1.2 s, not
    // the cut + 1.2 s
    let mut d = base_design();
    set(&mut d, "/boxes/2/threads_per_replica", json!(500));
    set(
        &mut d,
        "/boxes/4/latency",
        json!({"kind": "constant", "ns": 1_200_000_000u64}),
    );
    set(&mut d, "/boxes/4/timeout_ms", json!(60_000));
    let mut s = scenario(200, 1_000_000, 1000);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    set(&mut s, "/buyers/timeout_ms", json!(1000));
    s["faults"] = json!([
        {"at_ms": 500, "target": "payment_provider", "kind": {"kind": "pause", "duration_ms": 1000}}
    ]);
    let mut req = request(d, s, "000000000000002a", 1000);
    req.options.drain_ms = 30_000;
    let r = run(&req);
    let on_time = sum_between(&r, r#"box="pay""#, 2700, 2800);
    let late = sum_between(&r, r#"box="pay""#, 3000, 3300);
    assert!(
        on_time > 100,
        "held calls finish at the pause's end + service: {on_time}"
    );
    assert!(late < 10, "the cut does not push them later: {late}");
}
