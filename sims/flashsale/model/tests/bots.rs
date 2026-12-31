mod common;

use common::*;
use failcraft_schema::{RunRequest, Seed};
use failcraft_sim_flashsale::bot_schedule;
use failcraft_sim_flashsale::checks::{
    CheckFacts, OrderFacts, OrderState, SkuFacts, Undersold, evaluate,
};
use serde_json::{Value, json};

fn sample_bots() -> Value {
    json!({
        "count": 20,
        "accounts_per_bot": 25,
        "arrival": {"kind": "spike", "window_ms": 100},
        "attempts_per_account": 3,
        "gap": {"kind": "constant", "ns": 50_000_000},
        "solve_prob": 0.3,
        "adapt": true
    })
}

fn check_val(r: &Run, id: failcraft_schema::CheckId) -> (String, f64) {
    let c = summary(r).checks.into_iter().find(|c| c.id == id).unwrap();
    let status = match c.status {
        failcraft_schema::CheckStatus::Pass => "pass",
        failcraft_schema::CheckStatus::Fail => "fail",
        failcraft_schema::CheckStatus::Warn => "warn",
    };
    (status.to_owned(), c.value)
}

#[test]
fn bots_take_stock_through_many_accounts() {
    let d0 = preset("04-conditional-update");
    let s0 = scenario_file("alibaba-2012-mini");
    let without = run(&request(d0.clone(), s0.clone(), "000000000000002a", 60_000));
    let (_, fair_without) = check_val(&without, failcraft_schema::CheckId::Fairness);

    let (d, s) = with_bots(d0, s0, "lb", sample_bots());
    let with = run(&request(d, s, "000000000000002a", 60_000));
    assert!(counter(&with, r#"bot_orders_confirmed_total{sku="sku-0"}"#) > 0);
    assert_eq!(
        check_val(&with, failcraft_schema::CheckId::PerUserLimit).0,
        "fail"
    );
    assert_eq!(
        check_val(&with, failcraft_schema::CheckId::DuplicateOrders).0,
        "pass"
    );
    let (_, fair_with) = check_val(&with, failcraft_schema::CheckId::Fairness);
    assert!(fair_with < fair_without, "{fair_with} vs {fair_without}");
}

#[test]
fn bots_never_shift_humans() {
    let d0 = preset("04-conditional-update");
    let s0 = scenario_file("alibaba-2012-mini");
    let without = run(&request(d0.clone(), s0.clone(), "000000000000002a", 60_000));

    let (d, s) = with_bots(d0, s0, "lb", sample_bots());
    let with = run(&request(d.clone(), s.clone(), "000000000000002a", 60_000));
    assert_eq!(
        with.engine.model().buyer_plans()[..without.engine.model().buyer_plans().len()],
        without.engine.model().buyer_plans()[..]
    );

    let sc: failcraft_schema::Scenario = serde_json::from_value(s).unwrap();
    assert_eq!(bot_schedule(&sc, Seed(0x2a)), bot_schedule(&sc, Seed(0x2a)));
}

#[test]
fn neutral_edges_keep_outcomes() {
    let plain = run(&request(
        base_design(),
        base_scenario(),
        "000000000000002a",
        60_000,
    ));
    let edged = run(&request(
        edge_design(&[json!({
            "id": "limiter",
            "kind": "rate_limiter",
            "algorithm": "token_bucket",
            "rate_per_s": 1_000_000,
            "burst": 1_000_000,
            "window_ms": 1000,
            "scope": {"kind": "global"},
            "on_backend_down": "fail_open",
            "backend_rtt": {"kind": "constant", "ns": 0}
        })]),
        base_scenario(),
        "000000000000002a",
        60_000,
    ));
    assert_eq!(
        edged.engine.model().outcome_counts(),
        plain.engine.model().outcome_counts()
    );
}

#[test]
fn owner_groups_per_user_limit() {
    let order = |buyer: u32, key: u32, created: u64| OrderFacts {
        buyer,
        key,
        sku: 0,
        status: OrderState::Confirmed,
        needs_payment: false,
        created,
        captures: 0,
        first_capture: None,
        refunds: 0,
    };
    let mut f = CheckFacts {
        skus: vec![SkuFacts {
            initial: 100,
            per_user_limit: Some(1),
        }],
        orders: vec![order(7, 1, 10), order(8, 2, 20)],
        ranks: (0..10).collect(),
        owners: vec![],
        lost_updates: vec![],
        undersold: Undersold::Exact {
            count: 0,
            witnesses: vec![],
        },
        orphan_captures: vec![],
    };
    let limit = |c: Vec<failcraft_schema::Check>| {
        c.into_iter()
            .find(|x| x.id == failcraft_schema::CheckId::PerUserLimit)
            .unwrap()
            .status
    };
    assert_eq!(limit(evaluate(&f)), failcraft_schema::CheckStatus::Pass);
    let mut owners: Vec<u32> = (0..10).collect();
    owners[8] = 7;
    f.owners = owners;
    assert_eq!(limit(evaluate(&f)), failcraft_schema::CheckStatus::Fail);
}

/// Bots whose replies take 300 ms, behind a lb whose forwards are counted per 1 ms bucket.
fn slow_reply_bots(gap: Value) -> RunRequest {
    let mut design = base_design();
    set(&mut design, "/boxes/2/app_time/ns", json!(300_000_000));
    let mut traffic = scenario(1, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    // the one human sends after the run, so every forward is a bot's
    traffic["buyers"]["think_time"] = json!({"kind": "constant", "ns": 2_000_000_000u64});
    let (design, traffic) = with_bots(
        design,
        traffic,
        "lb",
        json!({
            "count": 2, "accounts_per_bot": 5, "arrival": {"kind": "uniform", "window_ms": 1},
            "attempts_per_account": 3, "gap": gap, "solve_prob": 1.0, "adapt": true
        }),
    );
    let mut req = request(design, traffic, "000000000000002a", 400);
    req.options.bucket_ms = 1;
    req
}

/// Bot requests forwarded per 1 ms bucket start, in ms.
fn forward_times(buckets: &[failcraft_schema::BucketSnapshot]) -> Vec<u64> {
    let id = r#"requests_total{box="lb",outcome="forwarded"}"#;
    buckets
        .iter()
        .flat_map(|b| {
            let n = b.counters.get(id).copied().unwrap_or(0);
            std::iter::repeat_n(b.start_ns / 1_000_000, n as usize)
        })
        .collect()
}

#[test]
/// Real mode's bot plan sends each account one gap after the previous account's first send,
/// whatever it was answered: slow replies leave the exact and flow schedules unchanged.
fn slow_bot_replies_keep_the_real_send_schedule() {
    // Random gaps: the exact sends land where real mode's plan puts them.
    let req =
        slow_reply_bots(json!({"kind": "uniform", "min_ns": 5_000_000, "max_ns": 15_000_000}));
    let exact = run(&req);
    let params: failcraft_schema::FlashSaleParams =
        serde_json::from_value(req.params.clone()).unwrap();
    let mut planned: Vec<u64> =
        failcraft_sim_flashsale::real::schedule(&params, req.seed, 400_000_000)
            .plans
            .iter()
            .filter(|p| p.bot)
            .map(|p| p.send_ns / 1_000_000)
            .collect();
    planned.sort_unstable();
    assert_eq!(planned.len(), 10);
    assert_eq!(forward_times(&exact.buckets), planned);

    // A constant 10 ms gap: both engines send every account by 40 ms, long before a reply.
    let req = slow_reply_bots(json!({"kind": "constant", "ns": 10_000_000}));
    let exact = forward_times(&run(&req).buckets);
    assert_eq!(exact, [0, 0, 10, 10, 20, 20, 30, 30, 40, 40]);
    let mut flow_req = req.clone();
    flow_req.engine = failcraft_schema::EngineKind::Flow;
    let flow = run_flow(&flow_req);
    let id = r#"requests_total{box="lb",outcome="forwarded"}"#;
    for t in [0u64, 10, 20, 30, 40] {
        let sent: u64 = flow
            .buckets
            .iter()
            .filter(|b| (t..t + 10).contains(&(b.start_ns / 1_000_000)))
            .map(|b| b.counters.get(id).copied().unwrap_or(0))
            .sum();
        assert_eq!(sent, 2, "flow forwards in [{t}, {}) ms", t + 10);
    }
}
