//! P6a Task 3: judging a real run with the model's checks.

mod common;

use common::{preset, request, run, scenario_file, testdata, try_build};
use failcraft_engine_core::StepOutcome;
use failcraft_schema::{
    CheckId, CheckStatus, DomainEvent, DomainEventKind, FlashSaleParams, FlashSaleSummary,
    RealRunInput,
};
use failcraft_sim_flashsale::buyer_schedule;
use failcraft_sim_flashsale::real::{output_hash, real_summary};
use serde_json::json;

fn fixture() -> serde_json::Value {
    testdata("real/real-run-input.json")
}

fn judge(v: serde_json::Value) -> (failcraft_schema::RunSummary, FlashSaleSummary) {
    let input: RealRunInput = serde_json::from_value(v).unwrap();
    let s = real_summary(&input, "test").unwrap();
    let sim = serde_json::from_value(s.sim_summary.clone()).unwrap();
    (s, sim)
}

fn event(sim: &FlashSaleSummary, id: u64) -> &DomainEvent {
    sim.witness_events.iter().find(|e| e.id == id).unwrap()
}

#[test]
fn fixture_checks_match_expected() {
    let v = fixture();
    let params: FlashSaleParams = serde_json::from_value(v["request"]["params"].clone()).unwrap();
    let ranks: Vec<u32> = {
        let mut r = vec![0; 4];
        for p in buyer_schedule(&params.scenario, "000000000000002a".parse().unwrap()) {
            r[p.buyer as usize] = p.rank;
        }
        r
    };
    let (_, sim) = judge(v);
    let check = |id| sim.checks.iter().find(|c| c.id == id).unwrap();

    for (id, value) in [
        (CheckId::Oversold, 1.0),
        (CheckId::DuplicateOrders, 1.0),
        (CheckId::PerUserLimit, 1.0),
        (CheckId::PaymentOrderMatch, 1.0),
    ] {
        let c = check(id);
        assert_eq!(
            (c.status, c.value, c.estimate),
            (CheckStatus::Fail, value, false),
            "{id:?}"
        );
    }
    // the orphan capture of pay_4 is the 4th captured payment: event id 13
    let pm = check(CheckId::PaymentOrderMatch);
    assert_eq!(pm.witnesses, vec![vec![13]]);
    assert!(matches!(
        event(&sim, 13).kind,
        DomainEventKind::PaymentCaptured
    ));
    assert_eq!(event(&sim, 13).box_id.as_str(), "pay");

    let u = check(CheckId::Undersold);
    assert_eq!(
        (u.status, u.value, u.estimate),
        (CheckStatus::Pass, 0.0, true)
    );
    assert!(u.witnesses.is_empty());

    let share = f64::from(u32::from(ranks[0] < 2) + u32::from(ranks[1] < 2)) / 2.0;
    assert_eq!(check(CheckId::Fairness).value, share);

    let s = &sim.skus[0];
    assert_eq!(
        (s.initial, s.confirmed, s.true_remaining, s.row_value),
        (2, 3, -1, 0)
    );
    // Gate ("queued") replies and bots are not buyer checkout latency.
    assert_eq!(sim.latency.count, 5);
}

#[test]
fn gate_replies_leave_purchase_checks_unchanged() {
    let mut v = fixture();
    let (_, with_poll) = judge(v.clone());
    let ledger = v["ledger"].as_array_mut().unwrap();
    let gate = ledger.remove(3);
    let (_, old) = judge(v.clone());
    assert_eq!(old.checks, with_poll.checks);
    assert_eq!(old.skus, with_poll.skus);
    for (i, outcome) in ["queued", "entered", "not_drawn", "blocked"]
        .iter()
        .enumerate()
    {
        let mut entry = gate.clone();
        entry["req"] = (7 + i as u64).into();
        entry["outcome"] = (*outcome).into();
        v["ledger"].as_array_mut().unwrap().push(entry);
    }
    let (_, with_gate) = judge(v);
    assert_eq!(old.checks, with_gate.checks);
    assert_eq!(old.skus, with_gate.skus);
}

#[test]
fn lost_update_witness_names_both_reads() {
    let (_, sim) = judge(fixture());
    let oversold = sim
        .checks
        .iter()
        .find(|c| c.id == CheckId::Oversold)
        .unwrap();
    // events: order 1 = created 1, read 2, write 3; order 2 = created 4, read 5, write 6
    assert_eq!(oversold.witnesses, vec![vec![2, 5, 3, 6]]);
    let want = [
        (2, "read", 2),
        (5, "read", 2),
        (3, "write", 1),
        (6, "write", 1),
    ];
    for (id, kind, value) in want {
        let e = event(&sim, id);
        assert_eq!(e.box_id.as_str(), "pg");
        match (&e.kind, kind) {
            (DomainEventKind::Read { sku, value: v }, "read")
            | (DomainEventKind::Write { sku, value: v }, "write") => {
                assert_eq!((sku.as_str(), *v), ("sku-0", value));
            }
            (k, _) => panic!("event {id}: {k:?}"),
        }
    }
    assert_eq!((event(&sim, 2).buyer, event(&sim, 5).buyer), (0, 1));
    assert_eq!(
        (event(&sim, 2).t_ns, event(&sim, 3).t_ns),
        (1_000_000, 1_500_000)
    );
}

#[test]
fn undersold_estimate_warns_when_positive() {
    let mut v = fixture();
    v["db"]["skus"][0]["stock_initial"] = 4.into();
    v["request"]["params"]["scenario"]["skus"][0]["stock"] = 4.into();
    let (_, sim) = judge(v);
    let u = sim
        .checks
        .iter()
        .find(|c| c.id == CheckId::Undersold)
        .unwrap();
    // 4 - 3 confirmed = 1 unsold; 2 sold-out rejections
    assert_eq!(
        (u.status, u.value, u.estimate),
        (CheckStatus::Warn, 1.0, true)
    );
    assert!(u.witnesses.is_empty());
}

#[test]
fn model_output_has_no_estimate_field() {
    let r = run(&request(
        preset("04-conditional-update"),
        scenario_file("alibaba-2012-mini"),
        "000000000000002a",
        10_000,
    ));
    assert!(!r.summary.sim_summary.to_string().contains("estimate"));
}

#[test]
fn rows_without_reads_fall_back_to_excess_orders() {
    let mut v = fixture();
    for o in v["db"]["orders"].as_array_mut().unwrap() {
        for k in ["read_stock", "wrote_stock", "read_ns", "wrote_ns"] {
            o.as_object_mut().unwrap().remove(k);
        }
    }
    let (_, sim) = judge(v);
    let oversold = sim
        .checks
        .iter()
        .find(|c| c.id == CheckId::Oversold)
        .unwrap();
    // events: created 1, 2, 3 (no reads or writes); order 3 confirmed last
    assert_eq!((oversold.status, oversold.value), (CheckStatus::Fail, 1.0));
    assert_eq!(oversold.witnesses, vec![vec![3]]);
    assert!(matches!(
        event(&sim, 3).kind,
        DomainEventKind::OrderCreated { order: 3 }
    ));
}

#[test]
fn rejects_bad_input() {
    let err = |edit: &dyn Fn(&mut serde_json::Value)| {
        let mut v = fixture();
        edit(&mut v);
        match serde_json::from_value::<RealRunInput>(v) {
            Ok(input) => real_summary(&input, "test").unwrap_err(),
            Err(e) => e.to_string(),
        }
    };
    assert!(err(&|v| v["request"]["sim"] = "toy.single-queue".into()).contains("sim"));
    assert!(err(&|v| v["db"]["orders"][0]["sku"] = "nope".into()).contains("nope"));
    assert!(err(&|v| v["db"]["orders"][0]["qty"] = 2.into()).contains("qty"));
    assert!(err(&|v| v["ledger"][1]["req"] = 1.into()).contains("req"));
    assert!(err(&|v| v["extra"] = json!(1)).contains("extra"));
    assert!(err(&|v| v["db"]["orders"][0]["id"] = 5_000_000_000u64.into()).contains("order id"));
}

#[test]
fn real_summary_fields() {
    let (a, _) = judge(fixture());
    let (b, _) = judge(fixture());
    assert_eq!(a.events_processed, 6);
    assert_eq!(a.end_time_ns, 10_000_000_000);
    assert!(!a.truncated);
    assert_eq!(
        (a.engine_version.as_str(), a.sim.as_str()),
        ("test", "flashsale")
    );
    for h in [&a.result_hash, &a.output_hash] {
        assert!(
            h.len() == 16
                && h.bytes()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        );
    }
    assert_eq!(
        (&a.result_hash, &a.output_hash),
        (&b.result_hash, &b.output_hash)
    );
    // the hashes see the ledger and the buckets
    let mut v = fixture();
    v["ledger"][3]["outcome"] = "error".into();
    assert_ne!(judge(v).0.result_hash, a.result_hash);
    let mut v = fixture();
    v["buckets"][0]["counters"] = json!({});
    assert_ne!(judge(v).0.output_hash, a.output_hash);
}

#[test]
fn output_hash_matches_engine() {
    let req = request(
        preset("04-conditional-update"),
        scenario_file("alibaba-2012-mini"),
        "000000000000002a",
        3_000,
    );
    let mut engine = try_build(&req).unwrap();
    let mut buckets = Vec::new();
    loop {
        let outcome = engine.step(100_000);
        buckets.extend(engine.take_buckets());
        if matches!(outcome, StepOutcome::Finished { .. }) {
            break;
        }
    }
    let summary = engine.summary();
    assert!(!buckets.is_empty());
    assert_eq!(output_hash(&buckets, &summary), summary.output_hash);
}

#[test]
fn real_summary_counts_only_captured_payments() {
    let mk = |order_status: &str, statuses: &[&str]| {
        let mut v = fixture();
        v["db"]["skus"] = json!([{"id": "sku-0", "stock_initial": 1, "stock": if order_status == "confirmed" { 0 } else { 1 }}]);
        v["db"]["orders"] = json!([{
            "id": 1, "req": 1, "attempt": 0, "buyer": 0, "sku": "sku-0", "qty": 1,
            "key": "b0-i0", "status": order_status, "created_ns": 900_000
        }]);
        v["payments"] = json!(
            statuses
                .iter()
                .enumerate()
                .map(|(i, s)| json!({
                    "id": format!("pay_{i}"),
                    "order": 1,
                    "buyer": 0,
                    "key": "b0-i0",
                    "status": s,
                    "created_ns": 1_000_000 + i as u64
                }))
                .collect::<Vec<_>>()
        );
        let (_, sim) = judge(v);
        sim.checks
            .into_iter()
            .find(|c| c.id == CheckId::PaymentOrderMatch)
            .unwrap()
    };
    let c = mk(
        "confirmed",
        &["refunded", "authorized", "pending", "voided"],
    );
    assert_eq!((c.status, c.value), (CheckStatus::Fail, 1.0));
    let c = mk(
        "cancelled",
        &["refunded", "authorized", "pending", "voided"],
    );
    assert_eq!((c.status, c.value), (CheckStatus::Pass, 0.0));
    let c = mk("confirmed", &["captured", "refunded"]);
    assert_eq!((c.status, c.value), (CheckStatus::Pass, 0.0));
}

#[test]
fn async_real_summary_reports_cache_and_worker_payments() {
    let mut v = fixture();
    v["request"]["params"]["design"] = preset("08-redis-queue");
    v["db"]["skus"][0]["cache"] = json!(7);
    let (_, sim) = judge(v);
    assert_eq!(sim.skus[0].cache_value, Some(7));
    assert_eq!(sim.skus[0].row_value, 0);
    let check = sim
        .checks
        .iter()
        .find(|c| c.id == CheckId::PaymentOrderMatch)
        .unwrap();
    assert_eq!((check.status, check.value), (CheckStatus::Fail, 1.0));
}

#[test]
fn stock_cache_is_optional_in_legacy_input() {
    let mut v = fixture();
    v["db"]["skus"][0].as_object_mut().unwrap().remove("cache");
    let (_, sim) = judge(v);
    assert_eq!(sim.skus[0].cache_value, None);
    assert_eq!(sim.skus[0].row_value, 0);
}

#[test]
fn pending_is_not_a_sold_out_rejection() {
    let mut v = fixture();
    v["request"]["params"]["scenario"]["buyers"]["count"] = json!(3);
    v["db"]["skus"] = json!([{"id": "sku-0", "stock_initial": 2, "stock": 2}]);
    v["db"]["orders"] = json!([]);
    v["payments"] = json!([]);
    v["ledger"] = json!(
        (0..3)
            .map(|b| json!({
                "req": b + 1, "buyer": b, "attempt": 0, "kind": "first",
                "key": format!("b{b}-i0"), "intended_ns": 1_000_000, "sent_ns": 1_000_000,
                "done_ns": 2_000_000, "outcome": "pending", "status": 202
            }))
            .collect::<Vec<_>>()
    );
    let (_, sim) = judge(v);
    let u = sim
        .checks
        .into_iter()
        .find(|c| c.id == CheckId::Undersold)
        .unwrap();
    assert_eq!(
        (u.status, u.value, u.estimate),
        (CheckStatus::Pass, 0.0, true)
    );
}
