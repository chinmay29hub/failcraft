//! D5: row per unit with `SKIP LOCKED` — no hot lock, the `sold_out` tail undersell, the
//! `wait_locked` re-scan, and restores freeing their units.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

fn rpu(on_empty: &str) -> Value {
    pg_box(
        "db",
        json!({"kind":"row_per_unit","on_empty":on_empty}),
        "read_committed",
    )
}

#[test]
fn skip_locked_has_no_hot_lock() {
    let r = store_run(rpu("wait_locked"), 400, 100, 200);
    let sfu = store_run(
        pg_box("db", json!({"kind":"select_for_update"}), "read_committed"),
        400,
        100,
        200,
    );
    let s = summary(&r);
    assert!(
        s.checks[..2].iter().all(|c| c.status == CheckStatus::Pass),
        "{:?}",
        s.checks
    );
    let w = |r: &Run| counter(r, r#"lock_waits_total{box="db"}"#);
    assert!(w(&r) * 10 < w(&sfu), "{} vs {}", w(&r), w(&sfu));
}

#[test]
fn sold_out_on_empty_undersells_at_the_tail() {
    let s = summary(&store_run(rpu("sold_out"), 400, 20, 50));
    let c = &s.checks[1];
    assert!(c.value > 0.0);
    assert_eq!(
        c.witnesses[0]
            .iter()
            .map(|id| kind_name(&s.witness_events, *id))
            .collect::<Vec<_>>(),
        ["read", "rejected"]
    );
}

#[test]
fn wait_locked_never_undersells_from_locks() {
    assert_eq!(
        summary(&store_run(rpu("wait_locked"), 400, 20, 50)).checks[1].status,
        CheckStatus::Pass
    );
}

#[test]
fn failed_payments_free_their_units() {
    let r = run(&request(
        with_pay(
            design(
                vec![buyers(), checkout_box("checkout"), rpu("wait_locked")],
                &[
                    ("buyers", "checkout", "http"),
                    ("checkout", "db", "stock_store"),
                ],
            ),
            1_000_000,
            1.0,
            2000,
        ),
        scenario(50, 20, 100),
        "000000000000002a",
        60_000,
    ));
    let v = r.engine.model().stock_view(0);
    assert_eq!((v.row_value, v.true_remaining), (20, 20));
}

#[test]
fn row_per_unit_caps_total_units_across_skus() {
    let d = tiny(
        json!({"kind":"row_per_unit","on_empty":"wait_locked"}),
        "read_committed",
    );
    let mut s = scenario(10, 600_000, 100);
    s["skus"] = json!([
        {"id": "sku-0", "stock": 600_000, "per_user_limit": null},
        {"id": "sku-1", "stock": 400_000, "per_user_limit": null}
    ]);
    assert!(try_build(&request(d.clone(), s.clone(), "000000000000002a", 1000)).is_ok());
    s["skus"][1]["stock"] = json!(400_001);
    assert_eq!(
        try_build(&request(d, s, "000000000000002a", 1000))
            .err()
            .unwrap(),
        "scenario: total sku stock must be ≤ 1000000 for row_per_unit"
    );
}
