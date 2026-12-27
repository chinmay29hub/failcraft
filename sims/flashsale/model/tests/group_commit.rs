//! D7: group commit — batches coalesce the decrements, beat one hot row lock, grant exactly the
//! stock, and a queued member's db timeout ends it without stalling the run.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

fn gc() -> Value {
    pg_box(
        "db",
        json!({"kind":"group_commit","max_batch":32,"max_wait_us":500}),
        "read_committed",
    )
}
#[test]
fn batches_coalesce_decrements() {
    let r = store_run_with(gc(), 2000, 500, 200, &wide());
    let max_batch = r
        .buckets
        .iter()
        .filter_map(|b| b.histograms.get(r#"batch_size{box="db"}"#))
        .map(|h| h.max_ns)
        .max()
        .unwrap();
    assert!(max_batch > 1);
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
    assert_eq!(r.engine.model().stock_view(0).confirmed, 500);
}

#[test]
fn group_commit_beats_select_for_update() {
    let p99 = |b| {
        summary(&store_run_with(b, 2000, 500, 200, &wide()))
            .latency
            .p99_ns
    };
    assert!(
        p99(gc())
            < p99(pg_box(
                "db",
                json!({"kind":"select_for_update"}),
                "read_committed"
            ))
    );
}

#[test]
fn batch_grants_exactly_the_stock() {
    let r = store_run_with(gc(), 64, 10, 1, &wide());
    let s = summary(&r);
    assert_eq!(
        (r.engine.model().stock_view(0).confirmed, s.checks[1].status),
        (10, CheckStatus::Pass)
    );
}

#[test]
fn queued_member_times_out_and_run_finishes() {
    let mut p = wide();
    p.push(("/boxes/1/db_timeout_ms", json!(1)));
    let mut b = gc();
    b["strategy"]["max_wait_us"] = json!(5000);
    let r = store_run_with(b, 200, 50, 10, &p);
    assert!(
        counter(&r, r#"errors_total{box="checkout",code="timeout"}"#) > 0 && !r.summary.truncated
    );
}

#[test]
fn unique_check_sees_a_sibling_in_the_same_batch() {
    let mut sc = scenario(1, 10, 1);
    set(&mut sc, "/skus/0/per_user_limit", json!(1));
    set(&mut sc, "/buyers/double_click_prob", json!(1.0));
    set(
        &mut sc,
        "/buyers/double_click_delay",
        json!({"kind":"constant","ns":100_000}),
    );
    let mut d = tiny(
        json!({"kind":"group_commit","max_batch":32,"max_wait_us":500}),
        "read_committed",
    );
    set(
        &mut d,
        "/boxes/1/per_user_limit_check",
        json!("unique_constraint"),
    );
    let r = run(&request(d, sc, "000000000000002a", 60_000));
    let max_batch = r
        .buckets
        .iter()
        .filter_map(|b| b.histograms.get(r#"batch_size{box="pg"}"#))
        .map(|h| h.max_ns)
        .max();
    assert_eq!(max_batch, Some(2)); // both clicks share one batch
    assert_eq!(
        (
            r.engine.model().confirmed_orders_of(0),
            counter(
                &r,
                r#"errors_total{box="checkout",code="unique_violation"}"#
            )
        ),
        (1, 1)
    );
}
