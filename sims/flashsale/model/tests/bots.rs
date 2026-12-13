mod common;

use common::*;
use failcraft_schema::Seed;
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
