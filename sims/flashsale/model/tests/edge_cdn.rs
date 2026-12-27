mod common;

use common::{base_scenario, counter, edge_design, go, request, run, summary, with_bots};
use serde_json::{Value, json};

fn cdn_box(
    swr: &str,
    stale_ms: u32,
    collapsing: bool,
    cacheable: bool,
    hit_for_miss: bool,
) -> Value {
    json!({
        "id": "cdn",
        "kind": "cdn",
        "edge_time": {"kind": "constant", "ns": 2_000_000},
        "ttl_ms": 500,
        "stale_ms": stale_ms,
        "swr": swr,
        "collapsing": collapsing,
        "cacheable": cacheable,
        "hit_for_miss": hit_for_miss,
        "origin_time": {"kind": "constant", "ns": 50_000_000},
        "origin_concurrency": 4
    })
}

#[test]
fn stampede_without_collapsing() {
    let run_ms = 30_000u64;
    let r_collapsed = go(
        edge_design(&[cdn_box("none", 0, true, true, false)]),
        base_scenario(),
        run_ms,
    );
    let r_stampede = go(
        edge_design(&[cdn_box("none", 0, false, true, false)]),
        base_scenario(),
        run_ms,
    );
    let f_col = counter(&r_collapsed, r#"origin_fetches_total{box="cdn"}"#);
    let f_stam = counter(&r_stampede, r#"origin_fetches_total{box="cdn"}"#);
    assert!(
        f_stam >= f_col * 10,
        "expected stampede ({f_stam}) >= 10x collapsed ({f_col})"
    );
    assert!(
        f_col <= 2 * (run_ms / 500) + 2,
        "expected collapsed fetches ({f_col}) <= {}",
        2 * (run_ms / 500) + 2
    );
}

#[test]
fn convoy_when_uncacheable() {
    let mut s = base_scenario();
    s["buyers"]["timeout_ms"] = json!(120_000);
    let r_convoy = go(
        edge_design(&[cdn_box("none", 0, true, false, false)]),
        s.clone(),
        120_000,
    );
    let r_hfm = go(
        edge_design(&[cdn_box("none", 0, true, false, true)]),
        s,
        120_000,
    );
    let p99_convoy = summary(&r_convoy).latency.p99_ns;
    let p99_hfm = summary(&r_hfm).latency.p99_ns;
    assert!(
        p99_convoy > p99_hfm * 3,
        "expected convoy p99 ({p99_convoy}) > 3x hit_for_miss p99 ({p99_hfm})"
    );
}

#[test]
fn async_swr_hides_origin_latency() {
    let setup = |swr, stale| {
        let mut d = edge_design(&[cdn_box(swr, stale, true, true, false)]);
        d["boxes"][3]["threads_per_replica"] = json!(64);
        d["boxes"][3]["pool_size"] = json!(64);
        d["boxes"][4]["strategy"] = json!({"kind": "conditional_update"});
        d
    };
    let mut s = base_scenario();
    s["buyers"]["arrival"] = json!({"kind": "uniform", "window_ms": 10_000});
    let r_async = go(setup("async", 10_000), s.clone(), 30_000);
    let r_none = go(setup("none", 0), s, 30_000);
    let p99_async = summary(&r_async).latency.p99_ns;
    let p99_none = summary(&r_none).latency.p99_ns;
    assert!(
        p99_async < p99_none,
        "expected async swr p99 ({p99_async}) < swr none p99 ({p99_none})"
    );
}

#[test]
fn bots_and_retries_skip_the_page() {
    let d_no = edge_design(&[cdn_box("none", 0, true, true, false)]);
    let r_no = go(d_no.clone(), base_scenario(), 30_000);
    let bots = json!({
        "count": 20,
        "accounts_per_bot": 25,
        "arrival": {"kind": "spike", "window_ms": 100},
        "attempts_per_account": 3,
        "gap": {"kind": "constant", "ns": 50_000_000},
        "solve_prob": 0.3,
        "adapt": false
    });
    let (d_bots, s_bots) = with_bots(d_no, base_scenario(), "cdn", bots);
    let r_bots = run(&request(d_bots, s_bots, "000000000000002a", 30_000));
    assert_eq!(
        counter(&r_bots, r#"origin_fetches_total{box="cdn"}"#),
        counter(&r_no, r#"origin_fetches_total{box="cdn"}"#)
    );
}
