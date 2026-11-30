//! D6: bucketed stock — the one-probe undersell, full probes selling out cleanly, fewer lock
//! waits than one hot row, and the start-bucket draw leaving buyer plans alone.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

fn bucketed(probes: u32) -> Value {
    pg_box(
        "db",
        json!({"kind":"bucketed","buckets":8,"probes":probes}),
        "read_committed",
    )
}

#[test]
fn one_probe_undersells_on_uneven_drain() {
    let s = summary(&store_run(bucketed(1), 400, 40, 200));
    assert_eq!(
        (s.checks[0].status, s.checks[1].status),
        (CheckStatus::Pass, CheckStatus::Fail)
    );
    let w = &s.checks[1].witnesses[0];
    assert_eq!(
        (
            kind_name(&s.witness_events, w[0]),
            kind_name(&s.witness_events, w[1])
        ),
        ("read", "rejected")
    );
}

#[test]
fn full_probes_never_undersell() {
    let r = store_run(bucketed(8), 400, 40, 200);
    assert_eq!(summary(&r).checks[1].status, CheckStatus::Pass);
    assert_eq!(r.engine.model().stock_view(0).confirmed, 40);
}

#[test]
fn buckets_cut_lock_waits() {
    let w = |b| {
        counter(
            &store_run(b, 400, 100, 100),
            r#"lock_waits_total{box="db"}"#,
        )
    };
    assert!(
        w(bucketed(8))
            < w(pg_box(
                "db",
                json!({"kind":"conditional_update"}),
                "read_committed"
            ))
    );
}

#[test]
fn bucket_draws_leave_buyer_plans_alone() {
    let a = store_run(bucketed(1), 100, 40, 100);
    let b = store_run(
        pg_box("db", json!({"kind":"conditional_update"}), "read_committed"),
        100,
        40,
        100,
    );
    assert_eq!(
        a.engine.model().buyer_plans(),
        b.engine.model().buyer_plans()
    );
}
