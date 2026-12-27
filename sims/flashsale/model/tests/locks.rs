//! D12: lock strategies. A Redis `SET NX PX` lock is correct until a GC pause (D22) outlives
//! its TTL; fencing tokens then stop the oversell. Postgres advisory locks are correct directly,
//! but a session lock leaks behind a transaction-mode pooler.

mod common;

use common::*;
use failcraft_schema::CheckStatus;
use serde_json::{Value, json};

fn kv_box() -> Value {
    json!({"id":"kv","kind":"cache_kv","flavor":"valkey","cmd_time":{"kind":"constant","ns":20000},
    "script_time":{"kind":"constant","ns":50000},"strategy":{"kind":"lua_reservation"}})
}

fn locked(strategy: Value, pause: Option<Value>) -> Run {
    let mut co = checkout_box("checkout");
    co["retry"] =
        json!({"max_attempts":10,"backoff":{"kind":"full_jitter","base_ms":1,"cap_ms":20}});
    if let Some(p) = pause {
        co["gc_pause"] = p;
    }
    run(&request(
        design(
            vec![
                buyers(),
                co,
                pg_box("db", strategy, "read_committed"),
                kv_box(),
            ],
            &[
                ("buyers", "checkout", "http"),
                ("checkout", "db", "stock_store"),
                ("checkout", "kv", "lock_backend"),
            ],
        ),
        scenario(200, 50, 2000),
        "000000000000002a",
        60_000,
    ))
}

fn pause() -> Option<Value> {
    Some(json!({"kind":"pauses","prob":1.0,"duration":{"kind":"constant","ns":200_000_000}}))
}

#[test]
fn redis_lock_without_pauses_is_correct() {
    assert_eq!(
        summary(&locked(
            json!({"kind":"redis_lock","ttl_ms":1000,"fencing":false}),
            None
        ))
        .checks[0]
            .status,
        CheckStatus::Pass
    );
}

#[test]
fn gc_pause_past_ttl_oversells_without_fencing() {
    let s = summary(&locked(
        json!({"kind":"redis_lock","ttl_ms":50,"fencing":false}),
        pause(),
    ));
    assert_eq!(s.checks[0].status, CheckStatus::Fail);
    assert!(!s.checks[0].witnesses.is_empty());
}

#[test]
fn fencing_tokens_stop_the_oversell() {
    let r = locked(
        json!({"kind":"redis_lock","ttl_ms":50,"fencing":true}),
        pause(),
    );
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
    assert!(counter(&r, r#"errors_total{box="checkout",code="fencing"}"#) > 0);
}

#[test]
fn advisory_xact_lock_is_correct() {
    let r = store_run(
        pg_box(
            "db",
            json!({"kind":"advisory_lock","scope":"transaction"}),
            "read_committed",
        ),
        200,
        50,
        2000,
    );
    assert_eq!(summary(&r).checks[0].status, CheckStatus::Pass);
}

#[test]
fn session_advisory_lock_leaks_behind_a_transaction_pooler() {
    let adv = || {
        pg_box(
            "db",
            json!({"kind":"advisory_lock","scope":"session"}),
            "read_committed",
        )
    };
    let (b, l) = pooled("pgbouncer", "transaction", 4, 0.0, adv());
    // a 500 ms window (not 2000): the unlock only lands on another server connection when
    // the 4 are contended; uncontended, LIFO reuse hands it back the one it just released
    let leaky = run(&request(
        design(b, &l),
        scenario(200, 50, 500),
        "000000000000002a",
        60_000,
    ));
    assert!(counter(&leaky, r#"errors_total{box="checkout",code="timeout"}"#) > 0);
    assert!(leaky.engine.model().stock_view(0).confirmed < 50);
    let direct = store_run(adv(), 200, 50, 2000);
    assert_eq!(
        counter(&direct, r#"errors_total{box="checkout",code="timeout"}"#),
        0
    );
    assert_eq!(direct.engine.model().stock_view(0).confirmed, 50);
}

/// Locks expire while their holders pause: the run still resolves every attempt, and the
/// paused holders' compare-and-delete of a newer holder's lock changes nothing.
#[test]
fn expired_locks_still_resolve_every_attempt() {
    let r = locked(
        json!({"kind":"redis_lock","ttl_ms":50,"fencing":false}),
        pause(),
    );
    assert!(!r.summary.truncated);
    assert_eq!(r.engine.model().outcome_counts().unresolved_attempts, 0);
}
