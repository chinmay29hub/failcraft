mod common;

use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

use common::{drop_box, go, preset, request, scenario_file, set, summary, try_build};

fn p08(patches: &[(&str, Value)]) -> Value {
    let mut d = preset("08-redis-queue");
    for (p, v) in patches {
        set(&mut d, p, v.clone());
    }
    d
}

fn lag100() -> (&'static str, Value) {
    (
        "/boxes/3/replication/lag",
        json!({"kind": "exponential", "mean_ns": 100_000_000}),
    )
}

#[test]
fn every_p2b_preset_builds() {
    for p in [
        "05-group-commit",
        "06-row-per-unit",
        "07-bucketed",
        "08-redis-queue",
    ] {
        try_build(&request(
            preset(p),
            scenario_file("alibaba-2012-mini"),
            "000000000000002a",
            1000,
        ))
        .unwrap_or_else(|e| panic!("{p}: {e}"));
    }
}

#[test]
fn reconciling_often_shrinks_failover_oversell() {
    let over = |patches: &[(&str, Value)]| {
        summary(&go(p08(patches), scenario_file("redis-failover"), 60_000)).checks[0].value
    };
    let none = over(&[lag100(), ("/boxes/9/repair_stock", json!(false))]);
    let often = over(&[lag100(), ("/boxes/9/interval_ms", json!(200))]);
    assert!(often < none, "{often} vs {none}");
}

#[test]
fn reconciling_faster_than_the_drift_window_oversells_without_faults() {
    let s = summary(&go(
        p08(&[
            ("/boxes/8/fail_prob", json!(0.0)),
            ("/boxes/9/interval_ms", json!(10)),
        ]),
        scenario_file("alibaba-2012-mini"),
        60_000,
    ));
    assert_eq!(s.checks[0].status, CheckStatus::Fail);
    let off = summary(&go(
        p08(&[
            ("/boxes/8/fail_prob", json!(0.0)),
            ("/boxes/9/repair_stock", json!(false)),
        ]),
        scenario_file("alibaba-2012-mini"),
        60_000,
    ));
    assert_eq!(off.checks[0].status, CheckStatus::Pass);
}

#[test]
fn payment_repair_refunds_captures_on_cancelled_orders() {
    let go_p08 = |repair: bool| {
        let mut d = p08(&[
            ("/boxes/8/unknown_outcome_prob", json!(1.0)),
            ("/boxes/9/repair_payments", json!(repair)),
        ]);
        drop_box(&mut d, "expiry");
        summary(&go(d, scenario_file("alibaba-2012-mini"), 60_000)).checks[4].status
    };
    assert_eq!(
        (go_p08(true), go_p08(false)),
        (CheckStatus::Pass, CheckStatus::Fail)
    );
}

#[test]
fn periodic_jobs_stop_at_duration() {
    let r = go(
        preset("08-redis-queue"),
        scenario_file("alibaba-2012-mini"),
        5_000,
    );
    assert!(!r.summary.truncated && r.summary.end_time_ns <= 5_000_000_000);
}
