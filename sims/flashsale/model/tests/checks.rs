mod common;

use common::*;
use failcraft_schema::{Check, CheckId::*, CheckStatus, DomainEventKind};
use failcraft_sim_flashsale::WITNESS_CAP;
use failcraft_sim_flashsale::checks::{
    self, CheckFacts, OrderFacts, OrderState, SkuFacts, evaluate,
};
use serde_json::json;

#[test]
fn summary_has_six_checks_in_order() {
    let s = summary(&run(&request(
        tiny(json!({"kind":"conditional_update"}), "read_committed"),
        scenario(10, 5, 10),
        "000000000000002a",
        60_000,
    )));
    assert_eq!(
        s.checks.iter().map(|c| c.id).collect::<Vec<_>>(),
        [
            Oversold,
            Undersold,
            DuplicateOrders,
            PerUserLimit,
            PaymentOrderMatch,
            Fairness
        ]
    );
    assert!(
        s.checks
            .iter()
            .all(|c| c.status == CheckStatus::Pass && c.witnesses.is_empty())
    );
}

#[test]
fn oversold_with_lost_update_witnesses() {
    let s = summary(&run(&request(
        tiny(json!({"kind":"naive_rmw"}), "read_committed"),
        scenario(2, 1, 1),
        "000000000000002a",
        60_000,
    )));
    let c = &s.checks[0];
    assert_eq!(
        (c.status, c.value, c.witnesses.len()),
        (CheckStatus::Fail, 1.0, 1)
    );
    let kinds: Vec<&str> = c.witnesses[0]
        .iter()
        .map(|id| kind_name(&s.witness_events, *id))
        .collect();
    assert_eq!(kinds, ["read", "read", "write", "write"]);
    let ids: Vec<u64> = s.witness_events.iter().map(|e| e.id).collect();
    assert!(ids.windows(2).all(|w| w[0] < w[1]));
    assert!(c.witnesses[0].iter().all(|id| {
        s.witness_events
            .iter()
            .any(|e| e.id == *id && e.box_id.as_str() == "pg")
    }));
    assert_eq!(s.checks[5].status, CheckStatus::Warn); // 2 winners for 1 unit → share 0.5
}

#[test]
fn duplicate_and_per_user_checks() {
    // Task 9 double-click without idempotency or limit check, limit 1
    let s = summary(&double_click_run(false));
    assert_eq!(
        (
            s.checks[2].status,
            s.checks[2].value,
            s.checks[2].witnesses[0].len()
        ),
        (CheckStatus::Fail, 1.0, 2)
    );
    assert_eq!(
        (s.checks[3].status, s.checks[3].value),
        (CheckStatus::Fail, 1.0)
    );
    assert_eq!(
        summary(&double_click_run(true)).checks[2].status,
        CheckStatus::Pass
    );
}

#[test]
fn payment_order_match_flags_late_capture() {
    // Task 8 timeout scenario
    let s = summary(&late_capture_run());
    let c = &s.checks[4];
    assert_eq!((c.status, c.value), (CheckStatus::Fail, 1.0));
    let kinds: Vec<&str> = c.witnesses[0]
        .iter()
        .map(|id| kind_name(&s.witness_events, *id))
        .collect();
    assert_eq!(kinds, ["order_created", "payment_captured"]);
}

#[test]
fn degenerate_scenarios_have_defined_checks() {
    for (stock, buyers) in [(0u64, 50u32), (10, 1)] {
        let s = summary(&run(&request(
            tiny(json!({"kind":"conditional_update"}), "read_committed"),
            scenario(buyers, stock, 10),
            "000000000000002a",
            60_000,
        )));
        assert!(
            s.checks.iter().all(|c| c.status == CheckStatus::Pass),
            "{stock}/{buyers}: {:?}",
            s.checks
        );
        assert_eq!(s.checks[5].value, 1.0);
    }
}

#[test]
fn cut_off_run_judges_only_settled_state() {
    let d = with_pay(
        tiny(json!({"kind":"conditional_update"}), "read_committed"),
        100_000_000,
        0.0,
        2000,
    );
    // ends while payments are in flight
    let s = summary(&run(&request(
        d,
        scenario(5, 10, 1),
        "000000000000002a",
        50,
    )));
    assert!(
        s.checks.iter().all(|c| c.status == CheckStatus::Pass),
        "{:?}",
        s.checks
    );
}

/// A4: a lost restore (A wrote read + 1) gives the unit back, so it is no oversold evidence;
/// every witness is a lost decrement.
#[test]
fn oversold_witnesses_are_lost_decrements_only() {
    let mut d = with_pay(
        tiny(json!({"kind":"naive_rmw"}), "read_committed"),
        1_000_000,
        0.5,
        2000,
    );
    set(&mut d, "/boxes/1/threads_per_replica", json!(16));
    set(&mut d, "/boxes/1/pool_size", json!(16));
    let s = summary(&run(&request(
        d,
        scenario(2000, 100, 200),
        "000000000000002a",
        60_000,
    )));
    let c = &s.checks[0];
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(!c.witnesses.is_empty());
    let value = |id: u64| match &s.witness_events.iter().find(|e| e.id == id).unwrap().kind {
        DomainEventKind::Read { value, .. } | DomainEventKind::Write { value, .. } => *value,
        k => panic!("{k:?} in a lost-update witness"),
    };
    for w in &c.witnesses {
        // [read_A, read_B, write_A, write_B]: A wrote = read - 1
        assert_eq!(value(w[2]), value(w[0]) - 1, "{w:?}");
    }
}

#[test]
fn witness_lists_are_capped() {
    let mut d = tiny(json!({"kind":"naive_rmw"}), "read_committed");
    set(&mut d, "/boxes/1/threads_per_replica", json!(16));
    set(&mut d, "/boxes/1/pool_size", json!(16));
    let s = summary(&run(&request(
        d,
        scenario(2000, 100, 200),
        "000000000000002a",
        60_000,
    )));
    assert_eq!(s.checks[0].status, CheckStatus::Fail);
    assert_eq!(s.checks[0].witnesses.len(), WITNESS_CAP);
}

#[test]
fn model_summary_has_latency_skus_and_no_estimate() {
    let r = run(&request(
        tiny(json!({"kind":"conditional_update"}), "read_committed"),
        scenario(10, 5, 10),
        "000000000000002a",
        60_000,
    ));
    let s = summary(&r);
    let o = r.engine.model().outcome_counts();
    assert_eq!(s.latency.count, o.ok + o.sold_out); // one per answered attempt
    assert!(s.latency.p50_ns > 0 && s.latency.p50_ns <= s.latency.max_ns);
    assert_eq!(
        (s.skus.len(), s.skus[0].id.as_str(), s.skus[0].initial),
        (1, "sku-0", 5)
    );
    assert_eq!(
        (
            s.skus[0].confirmed,
            s.skus[0].true_remaining,
            s.skus[0].row_value
        ),
        (5, 0, 0)
    );
    assert!(!r.summary.sim_summary.to_string().contains("estimate"));
}

// PD2: `evaluate` over hand-built facts, one test per check.

fn order(buyer: u32, status: OrderState, created: u64) -> OrderFacts {
    OrderFacts {
        buyer,
        key: buyer,
        sku: 0,
        status,
        needs_payment: false,
        created,
        captures: 0,
        first_capture: None,
        refunds: 0,
    }
}

/// One SKU, buyer `i` has rank `i`, nothing undersold.
fn facts(stock: u64, limit: Option<u32>, orders: Vec<OrderFacts>) -> CheckFacts {
    CheckFacts {
        skus: vec![SkuFacts {
            initial: stock,
            per_user_limit: limit,
        }],
        orders,
        ranks: (0..10).collect(),
        owners: vec![],
        lost_updates: vec![],
        undersold: checks::Undersold::Exact {
            count: 0,
            witnesses: vec![],
        },
        orphan_captures: vec![],
    }
}

fn verdict(c: &Check) -> (CheckStatus, f64, Vec<Vec<u64>>) {
    (c.status, c.value, c.witnesses.clone())
}

#[test]
fn evaluate_clean_facts_pass() {
    use OrderState::*;
    let cs = evaluate(&facts(
        2,
        Some(1),
        vec![
            order(0, Confirmed, 1),
            order(1, Confirmed, 2),
            order(2, Pending, 3),
        ],
    ));
    assert_eq!(
        cs.iter().map(|c| c.id).collect::<Vec<_>>(),
        [
            Oversold,
            Undersold,
            DuplicateOrders,
            PerUserLimit,
            PaymentOrderMatch,
            Fairness
        ]
    );
    for c in &cs {
        assert_eq!(
            (c.status, c.witnesses.len(), c.estimate),
            (CheckStatus::Pass, 0, false)
        );
    }
    assert_eq!(
        cs.iter().map(|c| c.value).collect::<Vec<_>>(),
        [0.0, 0.0, 0.0, 0.0, 0.0, 1.0]
    );
}

#[test]
fn evaluate_oversold_counts_confirmed_over_initial() {
    use OrderState::*;
    let mut f = facts(
        2,
        None,
        vec![
            order(0, Confirmed, 1),
            order(1, Confirmed, 2),
            order(2, Confirmed, 3),
            order(3, Pending, 4),
            order(4, Cancelled, 5),
        ],
    );
    f.lost_updates = vec![vec![10, 11, 12, 13]];
    assert_eq!(
        verdict(&evaluate(&f)[0]),
        (CheckStatus::Fail, 1.0, vec![vec![10, 11, 12, 13]])
    );
    f.orders.pop(); // no excess once only initial stock is confirmed
    f.orders.remove(2);
    assert_eq!(verdict(&evaluate(&f)[0]), (CheckStatus::Pass, 0.0, vec![]));
}

#[test]
fn evaluate_undersold_exact_fails_with_witnesses() {
    let mut f = facts(1, None, vec![]);
    f.undersold = checks::Undersold::Exact {
        count: 3,
        witnesses: vec![vec![5, 6]],
    };
    let c = &evaluate(&f)[1];
    assert_eq!(
        (verdict(c), c.estimate),
        ((CheckStatus::Fail, 3.0, vec![vec![5, 6]]), false)
    );
}

#[test]
fn evaluate_estimate_warns() {
    let mut f = facts(1, None, vec![]);
    f.undersold = checks::Undersold::Estimate(2);
    let c = &evaluate(&f)[1];
    assert_eq!(
        (verdict(c), c.estimate),
        ((CheckStatus::Warn, 2.0, vec![]), true)
    );
    f.undersold = checks::Undersold::Estimate(0);
    assert_eq!(evaluate(&f)[1].status, CheckStatus::Pass);
    let mut f = facts(1, None, vec![]);
    f.orphan_captures = vec![42];
    assert_eq!(
        verdict(&evaluate(&f)[4]),
        (CheckStatus::Fail, 1.0, vec![vec![42]])
    );
}

#[test]
fn evaluate_duplicates_group_confirmed_orders_by_key() {
    use OrderState::*;
    let keyed = |key, status, created| OrderFacts {
        key,
        ..order(key, status, created)
    };
    let f = facts(
        9,
        None,
        vec![
            keyed(5, Confirmed, 20),
            keyed(3, Confirmed, 30),
            keyed(5, Confirmed, 21),
            keyed(3, Confirmed, 31),
            keyed(5, Confirmed, 22),
            keyed(7, Confirmed, 40),
            keyed(7, Cancelled, 41),
        ],
    );
    // groups in order-id order of their first order; value = Σ(count − 1)
    assert_eq!(
        verdict(&evaluate(&f)[2]),
        (CheckStatus::Fail, 3.0, vec![vec![20, 21, 22], vec![30, 31]])
    );
}

#[test]
fn evaluate_per_user_limit_counts_buyers_over_the_limit() {
    use OrderState::*;
    let other_key = |buyer, created| OrderFacts {
        key: 100 + created as u32,
        ..order(buyer, Confirmed, created)
    };
    let mut f = facts(
        9,
        Some(1),
        vec![
            other_key(0, 1),
            other_key(1, 2),
            other_key(0, 3),
            order(1, Pending, 4),
        ],
    );
    assert_eq!(
        verdict(&evaluate(&f)[3]),
        (CheckStatus::Fail, 1.0, vec![vec![1, 3]])
    );
    f.skus[0].per_user_limit = None;
    assert_eq!(verdict(&evaluate(&f)[3]), (CheckStatus::Pass, 0.0, vec![]));
}

#[test]
fn evaluate_payment_judges_settled_orders_only() {
    use OrderState::*;
    let paid = |status, created, captures: u32| OrderFacts {
        needs_payment: true,
        captures,
        first_capture: (captures > 0).then_some(created + 100),
        ..order(created as u32, status, created)
    };
    let f = facts(
        9,
        None,
        vec![
            paid(Cancelled, 1, 1),  // capture on a cancelled order
            paid(Confirmed, 2, 0),  // confirmed without capture
            paid(Confirmed, 3, 2),  // captured twice
            paid(Pending, 4, 0),    // not settled: not judged
            paid(Confirmed, 5, 1),  // fine
            paid(Cancelled, 6, 0),  // fine
            order(7, Confirmed, 7), // no payment needed
        ],
    );
    assert_eq!(
        verdict(&evaluate(&f)[4]),
        (
            CheckStatus::Fail,
            3.0,
            vec![vec![1, 101], vec![2], vec![3, 103]]
        )
    );
}

#[test]
fn refunds_settle_captures_on_cancelled_orders() {
    use OrderState::*;
    let paid = |status, captures, refunds| OrderFacts {
        needs_payment: true,
        captures,
        refunds,
        first_capture: Some(101),
        ..order(0, status, 1)
    };
    let pom = |o| evaluate(&facts(9, None, vec![o]))[4].status;
    assert_eq!(pom(paid(Cancelled, 1, 1)), CheckStatus::Pass);
    assert_eq!(pom(paid(Confirmed, 2, 1)), CheckStatus::Pass);
    assert_eq!(pom(paid(Confirmed, 1, 1)), CheckStatus::Fail);
}

#[test]
fn evaluate_fairness_warns_with_out_of_cutoff_winners() {
    use OrderState::*;
    let mut f = facts(
        2,
        None,
        vec![
            order(0, Confirmed, 1),
            order(0, Confirmed, 2), // a winner counts once
            order(7, Confirmed, 3),
            order(1, Cancelled, 4), // not a winner
        ],
    );
    assert_eq!(
        verdict(&evaluate(&f)[5]),
        (CheckStatus::Warn, 0.5, vec![vec![3]])
    );
    f.ranks[7] = 1; // within the cutoff now
    assert_eq!(verdict(&evaluate(&f)[5]), (CheckStatus::Pass, 1.0, vec![]));
}

#[test]
fn evaluate_caps_witness_lists() {
    use OrderState::*;
    let mut f = facts(0, None, vec![order(0, Confirmed, 1)]);
    f.lost_updates = (0..150).map(|i| vec![i]).collect();
    let c = &evaluate(&f)[0];
    assert_eq!(
        (c.status, c.witnesses.len()),
        (CheckStatus::Fail, WITNESS_CAP)
    );
    assert_eq!(c.witnesses[WITNESS_CAP - 1], [WITNESS_CAP as u64 - 1]);
}

#[test]
fn check_facts_round_trip_as_json() {
    use OrderState::*;
    let mut f = facts(2, Some(1), vec![order(0, Confirmed, 1)]);
    f.undersold = checks::Undersold::Estimate(1);
    let v = serde_json::to_value(&f).unwrap();
    assert_eq!(serde_json::from_value::<CheckFacts>(v.clone()).unwrap(), f);
    let mut bad = v;
    bad["extra"] = json!(1);
    assert!(serde_json::from_value::<CheckFacts>(bad).is_err());
}
