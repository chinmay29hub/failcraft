//! P9 load-balancer algorithms: EWMA and peak-EWMA steer away from the slow backend, ring_hash
//! spreads buyers, `max_conn_per_backend` queues at the LB instead of at the checkout.

mod common;

use common::*;
use serde_json::{Value, json};

/// `[buyers, lb, checkout-a (2 ms), checkout-b (`slow_ms`), pg]`; one thread each so a slow
/// backend queues.
fn lb_design(lb: Value, slow_ms: u64) -> Value {
    let mut a = checkout_box("checkout-a");
    let mut b = checkout_box("checkout-b");
    b["app_time"] = json!({"kind": "constant", "ns": slow_ms * 1_000_000});
    for c in [&mut a, &mut b] {
        c["threads_per_replica"] = json!(4);
        c["pool_size"] = json!(8);
    }
    design(
        vec![
            buyers(),
            lb,
            a,
            b,
            pg_box("pg", json!({"kind":"conditional_update"}), "read_committed"),
        ],
        &[
            ("buyers", "lb", "http"),
            ("lb", "checkout-a", "http"),
            ("lb", "checkout-b", "http"),
            ("checkout-a", "pg", "stock_store"),
            ("checkout-b", "pg", "stock_store"),
        ],
    )
}

fn lb_box(algorithm: &str, max_conn: Option<u32>) -> Value {
    // apisix offers ewma, haproxy offers max_conn (D2 capability matrix)
    let tech = match (algorithm, max_conn) {
        ("ewma", _) => "apisix",
        (_, Some(_)) => "haproxy",
        _ => "nginx",
    };
    let mut lb = json!({"id": "lb", "kind": "load_balancer", "algorithm": algorithm, "tech": tech});
    if let Some(m) = max_conn {
        lb["max_conn_per_backend"] = json!(m);
    }
    lb
}

/// Requests each checkout served, summed over outcomes.
fn served(r: &Run, id: &str) -> u64 {
    let prefix = format!(r#"requests_total{{box="{id}","#);
    r.counters
        .iter()
        .filter(|(k, _)| k.starts_with(&prefix))
        .map(|(_, v)| v)
        .sum()
}

fn run_lb(lb: Value, slow_ms: u64, count: u32) -> Run {
    go(
        lb_design(lb, slow_ms),
        scenario(count, 100_000, 3000),
        20_000,
    )
}

#[test]
fn round_robin_splits_evenly() {
    let r = run_lb(lb_box("round_robin", None), 30, 600);
    let (a, b) = (served(&r, "checkout-a"), served(&r, "checkout-b"));
    assert!(a.abs_diff(b) <= 2, "{a} {b}");
}

#[test]
fn ewma_steers_away_from_slow_backend() {
    let r = run_lb(lb_box("ewma", None), 30, 600);
    let (a, b) = (served(&r, "checkout-a"), served(&r, "checkout-b"));
    assert!(a > b * 3 / 2, "fast {a} slow {b}");
}

#[test]
fn peak_ewma_steers_away_from_slow_backend() {
    let r = run_lb(lb_box("peak_ewma", None), 30, 600);
    let (a, b) = (served(&r, "checkout-a"), served(&r, "checkout-b"));
    assert!(a > b * 3 / 2, "fast {a} slow {b}");
}

#[test]
fn ring_hash_spreads_buyers() {
    let r = run_lb(lb_box("ring_hash", None), 2, 600);
    let (a, b) = (served(&r, "checkout-a"), served(&r, "checkout-b"));
    assert!(a > 150 && b > 150, "{a} {b}");
}

#[test]
fn max_conn_queues_at_the_lb_and_loses_nobody() {
    let r = run_lb(lb_box("round_robin", Some(2)), 30, 600);
    assert!(max_gauge(&r, r#"queue_depth{box="lb"}"#) > 0.0);
    let total = served(&r, "checkout-a") + served(&r, "checkout-b");
    assert_eq!(total, 600, "every parked request is eventually served");
    // without the cap the LB has no queue series at all
    let r = run_lb(lb_box("round_robin", None), 30, 600);
    assert!(!r.counters.is_empty());
    assert_eq!(max_gauge(&r, r#"queue_depth{box="lb"}"#), 0.0);
}

#[test]
fn tech_capabilities_reject_unsupported_combinations() {
    let err = |lb: Value| {
        let req = request(
            lb_design(lb, 2),
            scenario(10, 10, 100),
            "000000000000002a",
            1000,
        );
        try_build(&req).err().expect("rejected")
    };
    assert_eq!(
        err(json!({"id":"lb","kind":"load_balancer","algorithm":"ewma","tech":"traefik"})),
        "lb: algorithm ewma not supported by load_balancer tech traefik"
    );
    assert_eq!(
        err(
            json!({"id":"lb","kind":"load_balancer","algorithm":"p2c","tech":"nginx","max_conn_per_backend":4})
        ),
        "lb: max_conn_per_backend not supported by load_balancer tech nginx"
    );
    assert_eq!(
        err(
            json!({"id":"lb","kind":"load_balancer","algorithm":"p2c","tech":"haproxy","max_conn_per_backend":0})
        ),
        "lb: max_conn_per_backend must be > 0"
    );
}

/// The flow parks the requests a `max_conn_per_backend` cap holds back at the LB (its
/// `queue_depth`) like the exact engine, for identical backends.
#[test]
fn flow_max_conn_queues_at_the_lb_like_exact() {
    let (d, s) = (
        lb_design(lb_box("round_robin", Some(2)), 2),
        scenario(4000, 100_000, 3000),
    );
    let exact = go(d.clone(), s.clone(), 20_000);
    let flow = run_flow(&flow_request(d, s, 20_000));
    let peak = |buckets: &[failcraft_schema::BucketSnapshot]| {
        buckets
            .iter()
            .filter_map(|b| b.gauges.get(r#"queue_depth{box="lb"}"#))
            .fold(0.0_f64, |a, &g| a.max(g))
    };
    let (e, f) = (peak(&exact.buckets), peak(&flow.buckets));
    assert!(e > 0.0 && f > e * 0.5 && f < e * 2.0, "exact {e} flow {f}");
}

/// Non-identical backends: the exact LB sends a request to a backend below its cap, so the slow
/// backend serves little and the fast one takes the rest; the flow steers its shares the same way.
#[test]
fn flow_max_conn_steers_away_from_the_slow_backend_like_exact() {
    let (d, s) = (
        lb_design(lb_box("round_robin", Some(2)), 30),
        scenario(4000, 100_000, 3000),
    );
    let exact = go(d.clone(), s.clone(), 20_000);
    let flow = run_flow(&flow_request(d, s, 20_000));
    let slow_share = |c: &std::collections::BTreeMap<String, u64>| {
        let n = |id: &str| {
            let p = format!(r#"requests_total{{box="{id}","#);
            c.iter()
                .filter(|(k, _)| k.starts_with(&p))
                .map(|(_, v)| *v)
                .sum::<u64>() as f64
        };
        n("checkout-b") / (n("checkout-a") + n("checkout-b"))
    };
    let (e, f) = (slow_share(&exact.counters), slow_share(&flow.counters));
    assert!(e < 0.25, "exact steers away: {e}");
    assert!((f - e).abs() < 0.1, "exact {e} flow {f}");
}
