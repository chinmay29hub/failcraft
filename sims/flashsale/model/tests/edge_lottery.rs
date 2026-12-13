mod common;

use common::{
    base_scenario, counter, edge_design, go, push_box, push_link, request, run, set, summary,
    with_bots,
};
use failcraft_schema::{CheckId, CheckStatus};
use serde_json::{Value, json};

fn lottery_box(dedupe: bool, token_ttl_ms: u32, notify_max_ns: u64, verify: bool) -> Value {
    json!({
        "id": "lottery",
        "kind": "lottery",
        "entry_window_ms": 5000,
        "tokens": 600,
        "dedupe": dedupe,
        "token_ttl_ms": token_ttl_ms,
        "notify": {"kind": "uniform", "min_ns": 0, "max_ns": notify_max_ns},
        "verify_at_checkout": verify
    })
}

fn lottery_scenario(arrival_window_ms: u32, dc_prob: f64) -> Value {
    let mut s = base_scenario();
    set(
        &mut s,
        "/buyers/arrival",
        json!({"kind": "uniform", "window_ms": arrival_window_ms}),
    );
    set(&mut s, "/buyers/double_click_prob", json!(dc_prob));
    s
}

fn check(r: &common::Run, id: CheckId) -> CheckStatus {
    summary(r)
        .checks
        .into_iter()
        .find(|c| c.id == id)
        .unwrap()
        .status
}

#[test]
fn lottery_issues_tokens_and_decouples() {
    let d = edge_design(&[lottery_box(true, 60_000, 2_000_000_000, true)]);
    let r = go(d, lottery_scenario(4000, 0.05), 30_000);
    assert_eq!(counter(&r, r#"entries_total{box="lottery"}"#), 2000);
    assert_eq!(
        counter(&r, r#"tokens_issued_total{box="lottery",who="human"}"#),
        600
    );
    assert_eq!(counter(&r, r#"losers_total{box="lottery"}"#), 1400);
    assert!(counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#) <= 500);
    assert_eq!(check(&r, CheckId::Oversold), CheckStatus::Pass);
}

#[test]
fn no_dedupe_inflates_entries() {
    let d = edge_design(&[lottery_box(false, 60_000, 2_000_000_000, true)]);
    let r = go(d, lottery_scenario(4000, 0.5), 30_000);
    assert!(counter(&r, r#"entries_total{box="lottery"}"#) > 2000);
    assert!(counter(&r, r#"tokens_issued_total{box="lottery",who="human"}"#) < 600);
}

#[test]
fn token_ttl_expires_slow_winners() {
    let d = edge_design(&[lottery_box(true, 1000, 3_000_000_000, true)]);
    let r = go(d, lottery_scenario(4000, 0.05), 30_000);
    assert!(
        counter(
            &r,
            r#"requests_total{box="lottery",outcome="token_expired"}"#
        ) > 0
    );
}

#[test]
fn late_entries_are_not_selected() {
    let d = edge_design(&[lottery_box(true, 60_000, 2_000_000_000, true)]);
    let r = go(d, lottery_scenario(8000, 0.05), 30_000);
    assert!(
        counter(
            &r,
            r#"requests_total{box="lottery",outcome="not_selected"}"#
        ) > 0
    );
    assert!(!r.summary.truncated);
    assert_eq!(check(&r, CheckId::PaymentOrderMatch), CheckStatus::Pass);
}

#[test]
fn filter_before_the_draw_keeps_bots_out() {
    let filter = json!({
        "id": "filter",
        "kind": "bot_filter",
        "inspect_time": {"kind": "constant", "ns": 1_000_000},
        "detect_prob": 0.9,
        "false_positive_prob": 0.0,
        "action": {"kind": "deny"}
    });
    let lottery = lottery_box(true, 60_000, 2_000_000_000, true);
    let bots = json!({
        "count": 20,
        "accounts_per_bot": 25,
        "arrival": {"kind": "spike", "window_ms": 100},
        "attempts_per_account": 1,
        "gap": {"kind": "constant", "ns": 50_000_000},
        "solve_prob": 0.3,
        "adapt": false
    });

    let d1 = edge_design(&[filter.clone(), lottery.clone()]);
    let (d1, s1) = with_bots(d1, lottery_scenario(4000, 0.0), "filter", bots.clone());
    let r1 = run(&request(d1, s1, "000000000000002a", 30_000));

    let mut d2 = edge_design(&[lottery, filter]);
    push_box(&mut d2, json!({"id": "bots", "kind": "bots"}));
    push_link(&mut d2, "bots", "lottery", "http");
    let mut s2 = lottery_scenario(4000, 0.0);
    s2["bots"] = bots;
    let r2 = run(&request(d2, s2, "000000000000002a", 30_000));

    let bot_tokens_1 = counter(&r1, r#"tokens_issued_total{box="lottery",who="bot"}"#);
    let bot_tokens_2 = counter(&r2, r#"tokens_issued_total{box="lottery",who="bot"}"#);
    assert!(
        bot_tokens_1 < bot_tokens_2,
        "expected filter-first bot tokens ({bot_tokens_1}) < lottery-first ({bot_tokens_2})"
    );
}
