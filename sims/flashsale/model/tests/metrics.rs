mod common;

use common::*;
use failcraft_sim_flashsale::OutcomeCounts;
use serde_json::json;

/// Every buyer, error and retry counter against its `OutcomeCounts` field, so a swapped
/// `outcome_ix` / `ERROR_CODES` index fails. Returns the counts.
fn assert_counters_mirror(r: &Run) -> OutcomeCounts {
    let o = r.engine.model().outcome_counts();
    let c = |id: &str| r.counters.get(id).copied().unwrap_or(0);
    for (id, want) in [
        (r#"requests_total{box="buyers",outcome="ok"}"#, o.ok),
        (
            r#"requests_total{box="buyers",outcome="sold_out"}"#,
            o.sold_out,
        ),
        (
            r#"requests_total{box="buyers",outcome="payment_failed"}"#,
            o.payment_failed,
        ),
        (
            r#"requests_total{box="buyers",outcome="limit_exceeded"}"#,
            o.limit_exceeded,
        ),
        (r#"requests_total{box="buyers",outcome="error"}"#, o.error),
        (
            r#"requests_total{box="buyers",outcome="timeout"}"#,
            o.client_timeout,
        ),
        (r#"retries_total{box="buyers"}"#, o.buyer_retries),
        (
            r#"errors_total{box="checkout",code="40001"}"#,
            o.serialization_failures,
        ),
        (
            r#"errors_total{box="checkout",code="timeout"}"#,
            o.db_timeouts,
        ),
        (
            r#"errors_total{box="checkout",code="too_many_clients"}"#,
            o.too_many_clients,
        ),
        (
            r#"errors_total{box="checkout",code="unique_violation"}"#,
            o.unique_violations,
        ),
        (r#"retries_total{box="checkout"}"#, o.checkout_retries),
        (r#"lock_waits_total{box="pg"}"#, o.lock_waits),
    ] {
        assert_eq!(c(id), want, "{id}");
    }
    o
}

/// One overloaded run that drives every outcome and error counter above zero.
#[test]
fn every_counter_mirrors_outcome_counts() {
    let mut d = with_pay(
        tiny(json!({"kind":"naive_rmw"}), "repeatable_read"),
        1_000_000,
        0.3,
        2000,
    );
    set(
        &mut d,
        "/boxes/1/per_user_limit_check",
        json!("unique_constraint"),
    );
    set(&mut d, "/boxes/1/retry/max_attempts", json!(3));
    set(&mut d, "/boxes/1/db_timeout_ms", json!(2));
    set(&mut d, "/boxes/2/max_connections", json!(2));
    set(&mut d, "/boxes/2/commit_time/ns", json!(3_000_000));
    let mut s = scenario(400, 20, 100);
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    set(&mut s, "/buyers/double_click_prob", json!(0.5));
    set(&mut s, "/buyers/timeout_ms", json!(300));
    set(
        &mut s,
        "/buyers/retry",
        json!({"max_attempts": 3, "backoff": {"kind": "fixed", "ms": 10}}),
    );
    let o = assert_counters_mirror(&run(&request(d, s, "000000000000002a", 60_000)));
    let outcomes = [
        o.ok,
        o.sold_out,
        o.payment_failed,
        o.limit_exceeded,
        o.error,
        o.client_timeout,
    ];
    let errors = [
        o.serialization_failures,
        o.db_timeouts,
        o.too_many_clients,
        o.unique_violations,
    ];
    // non-zero and pairwise distinct, so any misrouted index changes a compared counter
    for v in [&outcomes[..], &errors[..]] {
        let mut u = v.to_vec();
        u.sort_unstable();
        u.dedup();
        assert!(u.len() == v.len() && u[0] > 0, "{o:?}");
    }
}

#[test]
fn metric_ids_registered_and_emitted() {
    let d = with_pay(
        tiny(json!({"kind":"conditional_update"}), "read_committed"),
        1_000_000,
        0.5,
        2000,
    );
    let r = run(&request(
        d,
        scenario(200, 50, 200),
        "000000000000002a",
        60_000,
    ));
    assert_counters_mirror(&r);
    let s = r.engine.model().stock_view(0);
    let c = |id: &str| r.counters.get(id).copied().unwrap_or(0);
    assert_eq!(c(r#"orders_confirmed_total{sku="sku-0"}"#), s.confirmed);
    assert!(c(r#"requests_total{box="pay",outcome="failed"}"#) > 0);
    let last = r.buckets.last().unwrap();
    assert_eq!(
        last.gauges[r#"stock_remaining{sku="sku-0"}"#],
        s.row_value as f64
    );
    assert_eq!(
        last.gauges[r#"stock_true{sku="sku-0"}"#],
        s.true_remaining as f64
    );
    assert_eq!(last.gauges[r#"oversold_units{sku="sku-0"}"#], 0.0);
    assert!(
        r.buckets
            .iter()
            .any(|b| b.histograms.contains_key(r#"latency_ns{box="buyers"}"#))
    );
    assert!(r.buckets.iter().any(|b| {
        b.histograms
            .contains_key(r#"lock_wait_ns{box="pg",sku="sku-0"}"#)
    }));
    let peak = |id: &str| {
        r.buckets
            .iter()
            .filter_map(|b| b.gauges.get(id).copied())
            .fold(0.0, f64::max)
    };
    assert!(peak(r#"cpu_busy{box="pg"}"#) > 0.0);
}

#[test]
fn error_and_retry_counters_mirror_outcomes() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "repeatable_read");
    set(&mut d, "/boxes/1/retry/max_attempts", json!(3));
    let r = run(&request(
        d,
        scenario(100, 20, 50),
        "000000000000002a",
        60_000,
    ));
    assert!(assert_counters_mirror(&r).serialization_failures > 0);
}

#[test]
fn every_box_kind_emits_its_ids() {
    let mut sc = base_scenario();
    set(&mut sc, "/buyers/count", json!(300));
    let r = run(&request(base_design(), sc, "000000000000002a", 60_000));
    let (g, h) = (&r.buckets[0].gauges, |id: &str| {
        r.buckets.iter().any(|b| b.histograms.contains_key(id))
    });
    for id in [
        r#"queue_depth{box="checkout"}"#,
        r#"queue_depth{box="pg"}"#,
        r#"db_connections{box="pg"}"#,
    ] {
        assert!(g.contains_key(id), "{id}");
    }
    assert!(r.counters[r#"requests_total{box="lb",outcome="forwarded"}"#] >= 300);
    assert!(r.counters[r#"requests_total{box="pg",outcome="commit"}"#] > 0);
    assert!(h(r#"pool_wait_ns{box="checkout"}"#));
}

/// Gauges are sampled as their last value when a bucket closes. A burst of four buyers on
/// one slow core must show up in the first bucket (one running, three queued), before any statement completes.
#[test]
fn pg_run_queue_and_cpu_busy_sampled_during_a_burst() {
    let mut d = tiny(
        json!({"kind":"optimistic","max_retries":5}),
        "read_committed",
    );
    set(&mut d, "/boxes/2/cpu_cores", json!(1));
    set(&mut d, "/boxes/2/stmt_time/ns", json!(250_000_000));
    let r = run(&request(d, scenario(4, 50, 1), "000000000000002a", 60_000));
    let g = &r.buckets[0].gauges;
    assert_eq!(g[r#"queue_depth{box="pg"}"#], 3.0);
    assert_eq!(g[r#"cpu_busy{box="pg"}"#], 1.0);
}

/// Light load (one statement in flight at a time): every completion leaves the CPU idle, so
/// `cpu_busy` is only non-zero at a bucket close if it is refreshed when a core is granted.
#[test]
fn pg_cpu_busy_sampled_at_light_load() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/2/stmt_time/ns", json!(50_000_000));
    let r = run(&request(
        d,
        scenario(3, 50, 3000),
        "000000000000002a",
        60_000,
    ));
    assert!(
        r.buckets
            .iter()
            .any(|b| b.gauges[r#"cpu_busy{box="pg"}"#] > 0.0)
    );
}
