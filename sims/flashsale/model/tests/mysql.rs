//! D4: MySQL (InnoDB) semantics — RR current reads without 40001, SERIALIZABLE shared reads
//! and upgrade deadlocks, gap locks from `locking_read`, deadlock detection and its 200 rule,
//! and `lock_wait_timeout_ms`.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::json;

#[test]
fn naive_rmw_at_rr_silently_loses_updates() {
    let my = store_run(
        my_box("db", json!({"kind":"naive_rmw"}), "repeatable_read"),
        200,
        50,
        100,
    );
    let pg = store_run(
        pg_box("db", json!({"kind":"naive_rmw"}), "repeatable_read"),
        200,
        50,
        100,
    );
    assert_eq!(summary(&my).checks[0].status, CheckStatus::Fail); // oversold
    assert_eq!(
        counter(&my, r#"errors_total{box="checkout",code="40001"}"#),
        0
    );
    assert_eq!(summary(&pg).checks[0].status, CheckStatus::Pass);
    assert!(counter(&pg, r#"errors_total{box="checkout",code="40001"}"#) > 0);
}

#[test]
fn conditional_update_at_rr_is_correct() {
    let s = summary(&store_run(
        my_box(
            "db",
            json!({"kind":"conditional_update"}),
            "repeatable_read",
        ),
        200,
        50,
        100,
    ));
    assert!(
        s.checks[..2].iter().all(|c| c.status == CheckStatus::Pass),
        "{:?}",
        s.checks
    );
}

#[test]
fn serializable_naive_rmw_deadlocks_instead_of_overselling() {
    let r = store_run_with(
        my_box("db", json!({"kind":"naive_rmw"}), "serializable"),
        200,
        50,
        100,
        &[(
            "/boxes/1/retry",
            json!({"max_attempts":5,"backoff":{"kind":"full_jitter","base_ms":1,"cap_ms":20}}),
        )],
    );
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
    let deadlocks = counter(&r, r#"errors_total{box="checkout",code="deadlock"}"#);
    assert!(deadlocks > 0);
    assert_eq!(r.engine.model().outcome_counts().deadlocks, deadlocks);
}

#[test]
fn locking_read_double_click_deadlocks_on_rr_and_races_on_rc() {
    let rr = double_click_with(
        my_box(
            "db",
            json!({"kind":"conditional_update"}),
            "repeatable_read",
        ),
        "locking_read",
    );
    assert_eq!(
        counter(&rr, r#"errors_total{box="checkout",code="deadlock"}"#),
        1
    );
    assert_eq!(summary(&rr).checks[3].status, CheckStatus::Pass); // per_user_limit
    for store in [
        my_box("db", json!({"kind":"conditional_update"}), "read_committed"),
        pg_box("db", json!({"kind":"conditional_update"}), "read_committed"),
    ] {
        let rc = double_click_with(store, "locking_read");
        assert_eq!(summary(&rc).checks[3].value, 1.0); // two orders, one buyer
    }
}

#[test]
fn hot_row_waiters_beyond_200_are_deadlock_victims() {
    let wide = [
        ("/boxes/1/threads_per_replica", json!(400)),
        ("/boxes/1/pool_size", json!(400)),
        ("/boxes/2/max_connections", json!(1000)),
    ];
    let on = store_run_with(
        my_box("db", json!({"kind":"select_for_update"}), "repeatable_read"),
        2000,
        500,
        100,
        &wide,
    );
    assert!(counter(&on, r#"errors_total{box="checkout",code="deadlock"}"#) > 0);
    let mut off_box = my_box("db", json!({"kind":"select_for_update"}), "repeatable_read");
    off_box["deadlock_detect"] = json!(false);
    let off = store_run_with(off_box, 2000, 500, 100, &wide);
    assert_eq!(
        counter(&off, r#"errors_total{box="checkout",code="deadlock"}"#),
        0
    );
}

/// 64 threads, so ~60 txns wait on the hot row and their checks compete for the 4 cores with
/// the lock holder's statements. With `tiny()`'s 4 threads at most 3 wait, every check
/// (≤ 300 µs) overlaps a lock wait of ≥ 3.9 ms and both runs are identical.
#[test]
fn deadlock_check_costs_cpu() {
    let mut cheap = my_box("db", json!({"kind":"select_for_update"}), "repeatable_read");
    let mut dear = cheap.clone();
    cheap["deadlock_check_ns"] = json!(0);
    dear["deadlock_check_ns"] = json!(100_000);
    let wide = [
        ("/boxes/1/threads_per_replica", json!(64)),
        ("/boxes/1/pool_size", json!(64)),
    ];
    let p99 = |b| {
        summary(&store_run_with(b, 400, 100, 100, &wide))
            .latency
            .p99_ns
    };
    assert!(p99(dear) > p99(cheap));
}

#[test]
fn lock_wait_timeout_bounds_waits_when_detection_off() {
    let mut b = my_box("db", json!({"kind":"select_for_update"}), "repeatable_read");
    b["deadlock_detect"] = json!(false);
    b["lock_wait_timeout_ms"] = json!(10);
    assert!(
        counter(
            &store_run(b, 400, 100, 50),
            r#"errors_total{box="checkout",code="timeout"}"#
        ) > 0
    );
}
