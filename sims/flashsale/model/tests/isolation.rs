//! REPEATABLE READ / SERIALIZABLE (40001), checkout retries, DB timeouts and the connection gate.
//! Constant service times make every outcome seed-independent.

mod common;

use common::{request, run, scenario, set, tiny};
use failcraft_sim_flashsale::OutcomeCounts;
use serde_json::{Value, json};

fn rr(strategy: Value, stock: u64, attempts: u32) -> OutcomeCounts {
    let mut d = tiny(strategy, "repeatable_read");
    set(&mut d, "/boxes/1/retry/max_attempts", json!(attempts));
    run(&request(
        d,
        scenario(2, stock, 1),
        "000000000000002a",
        60_000,
    ))
    .engine
    .model()
    .outcome_counts()
}

#[test]
fn naive_rr_raises_40001_and_never_oversells() {
    let mut d = tiny(json!({"kind":"naive_rmw"}), "repeatable_read");
    set(&mut d, "/boxes/1/retry/max_attempts", json!(2));
    let r = run(&request(d, scenario(2, 1, 1), "000000000000002a", 60_000));
    let (s, o) = (
        r.engine.model().stock_view(0),
        r.engine.model().outcome_counts(),
    );
    assert_eq!(
        (
            o.serialization_failures,
            o.ok,
            o.sold_out,
            s.confirmed,
            s.lost_updates
        ),
        (1, 1, 1, 1, 0)
    );
}

#[test]
fn select_for_update_rr_waiter_gets_40001() {
    let o = rr(json!({"kind":"select_for_update"}), 1, 2);
    assert_eq!((o.serialization_failures, o.ok, o.sold_out), (1, 1, 1));
}

#[test]
fn conditional_rr_40001_then_sold_out() {
    let o = rr(json!({"kind":"conditional_update"}), 1, 2);
    assert_eq!((o.serialization_failures, o.ok, o.sold_out), (1, 1, 1));
}

#[test]
fn optimistic_rr_raises_40001_not_zero_rows() {
    let o = rr(json!({"kind":"optimistic","max_retries":3}), 2, 2);
    assert_eq!(
        (o.serialization_failures, o.optimistic_conflicts, o.ok),
        (1, 0, 2)
    );
}

#[test]
fn serializable_behaves_like_repeatable_read() {
    for st in [
        json!({"kind":"naive_rmw"}),
        json!({"kind":"conditional_update"}),
    ] {
        let mut a = tiny(st.clone(), "repeatable_read");
        let mut b = tiny(st, "serializable");
        set(&mut a, "/boxes/1/retry/max_attempts", json!(2));
        set(&mut b, "/boxes/1/retry/max_attempts", json!(2));
        let ra = run(&request(
            a,
            scenario(50, 10, 20),
            "000000000000002a",
            60_000,
        ));
        let rb = run(&request(
            b,
            scenario(50, 10, 20),
            "000000000000002a",
            60_000,
        ));
        assert_eq!(ra.summary.result_hash, rb.summary.result_hash);
    }
}

#[test]
fn checkout_retry_exhaustion_returns_error() {
    let o = rr(json!({"kind":"conditional_update"}), 1, 1);
    assert_eq!((o.serialization_failures, o.error, o.ok), (1, 1, 1));
}

#[test]
fn db_timeout_aborts_lock_waiters() {
    let mut d = tiny(json!({"kind":"select_for_update"}), "read_committed");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":50_000_000}),
    );
    set(&mut d, "/boxes/1/db_timeout_ms", json!(10));
    let o = run(&request(d, scenario(2, 5, 1), "000000000000002a", 60_000))
        .engine
        .model()
        .outcome_counts();
    assert_eq!((o.db_timeouts, o.error, o.ok), (1, 1, 1));
}

#[test]
fn too_many_clients_surfaces_and_run_finishes() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(2));
    set(&mut d, "/boxes/1/threads_per_replica", json!(8));
    set(&mut d, "/boxes/1/pool_size", json!(10));
    set(&mut d, "/boxes/2/max_connections", json!(5));
    set(
        &mut d,
        "/boxes/1/retry",
        json!({"max_attempts":5,"backoff":{"kind":"fixed","ms":10}}),
    );
    let r = run(&request(
        d,
        scenario(50, 1000, 10),
        "000000000000002a",
        60_000,
    ));
    let o = r.engine.model().outcome_counts();
    assert!(o.too_many_clients > 0 && o.checkout_retries > 0, "{o:?}");
    assert!(!r.summary.truncated);
    assert_eq!(o.unresolved_attempts, 0);
}

#[test]
fn rr_hot_row_no_backoff_terminates() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "repeatable_read");
    set(&mut d, "/boxes/1/retry/max_attempts", json!(50));
    let r = run(&request(
        d,
        scenario(200, 100, 100),
        "000000000000002a",
        600_000,
    ));
    let o = r.engine.model().outcome_counts();
    assert!(!r.summary.truncated);
    assert_eq!(o.unresolved_attempts, 0);
    assert!(o.serialization_failures > 0);
    assert_eq!(r.engine.model().stock_view(0).lost_updates, 0);
}

// Paths the plan's tests leave open: the CPU-queue timeout, a timer outliving its statement,
// and the pool-wait timeout with a checkout retry.
#[test]
fn db_timeout_aborts_cpu_waiters() {
    let mut d = tiny(json!({"kind":"naive_rmw"}), "read_committed");
    set(&mut d, "/boxes/2/cpu_cores", json!(1));
    set(
        &mut d,
        "/boxes/2/stmt_time",
        json!({"kind":"constant","ns":50_000_000}),
    );
    set(&mut d, "/boxes/1/db_timeout_ms", json!(10));
    let o = run(&request(d, scenario(2, 5, 1), "000000000000002a", 60_000))
        .engine
        .model()
        .outcome_counts();
    assert_eq!((o.db_timeouts, o.error, o.ok), (1, 1, 1));
}

#[test]
fn wait_timeout_spares_a_statement_that_already_ran() {
    // B waits ~7.9 ms for A's FOR UPDATE lock, so its 6 ms App spans B's 10 ms deadline
    let mut d = tiny(json!({"kind":"select_for_update"}), "read_committed");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":6_000_000}),
    );
    set(&mut d, "/boxes/1/db_timeout_ms", json!(10));
    let o = run(&request(d, scenario(2, 5, 1), "000000000000002a", 60_000))
        .engine
        .model()
        .outcome_counts();
    assert_eq!((o.db_timeouts, o.error, o.ok), (0, 0, 2));
}

#[test]
fn pool_wait_times_out_then_retries() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/pool_size", json!(1));
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant","ns":50_000_000}),
    );
    set(&mut d, "/boxes/1/db_timeout_ms", json!(10));
    set(
        &mut d,
        "/boxes/1/retry",
        json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":100}}),
    );
    let o = run(&request(d, scenario(2, 5, 1), "000000000000002a", 60_000))
        .engine
        .model()
        .outcome_counts();
    assert_eq!((o.db_timeouts, o.checkout_retries, o.ok), (1, 1, 2));
}

// Long queues must be drained by loops: recursive handovers overflow the stack here.
#[test]
fn rr_lock_queue_of_thousands_aborts_iteratively() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "repeatable_read");
    set(&mut d, "/boxes/1/threads_per_replica", json!(5000));
    set(&mut d, "/boxes/1/pool_size", json!(5000));
    set(&mut d, "/boxes/2/max_connections", json!(5000));
    set(&mut d, "/boxes/1/retry/max_attempts", json!(2));
    let r = run(&request(
        d,
        scenario(5000, 10, 1),
        "000000000000002a",
        60_000,
    ));
    let o = r.engine.model().outcome_counts();
    assert!(!r.summary.truncated);
    assert_eq!(o.unresolved_attempts, 0);
    assert!(o.serialization_failures > 4000, "{o:?}");
}

#[test]
fn gate_refusals_drain_a_long_thread_queue_iteratively() {
    // threads parked in optimistic backoff build a thread queue; each waiter then meets a full gate
    let mut d = tiny(
        json!({"kind":"optimistic","max_retries":100}),
        "read_committed",
    );
    set(&mut d, "/boxes/1/threads_per_replica", json!(50));
    set(&mut d, "/boxes/1/pool_size", json!(10));
    set(&mut d, "/boxes/2/max_connections", json!(2));
    set(
        &mut d,
        "/boxes/1/retry",
        json!({"max_attempts":1,"backoff":{"kind":"fixed","ms":2000}}),
    );
    let r = run(&request(
        d,
        scenario(20_000, 20_000, 2000),
        "000000000000002a",
        60_000,
    ));
    let o = r.engine.model().outcome_counts();
    assert!(!r.summary.truncated);
    assert_eq!(o.unresolved_attempts, 0);
    assert!(o.too_many_clients > 10_000, "{o:?}");
}
