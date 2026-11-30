//! D10: a connection pooler — transaction mode multiplexes many client connections onto a
//! small server pool, session mode ties one server to each client, pinning loses the
//! multiplexing, and a pool larger than the store's `max_connections` surfaces
//! `too_many_clients` without stalling the run.

mod common;

use common::*;
use serde_json::{Value, json};

fn pg20() -> Value {
    let mut b = pg_box("db", json!({"kind":"conditional_update"}), "read_committed");
    b["max_connections"] = json!(20);
    b
}

fn go(boxes: Vec<Value>, links: &[(&str, &str, &str)]) -> Run {
    run(&request(
        design(boxes, links),
        scenario(2000, 500, 200),
        "000000000000002a",
        60_000,
    ))
}

#[test]
fn transaction_mode_multiplexes_connections() {
    let (b, l) = pooled("pgbouncer", "transaction", 10, 0.0, pg20());
    let r = go(b, &l);
    assert_eq!(
        counter(
            &r,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ),
        0
    );
    assert!(gauge_last(&r, r#"server_connections{box="bouncer"}"#).unwrap() <= 10.0);
    assert!(
        r.buckets
            .iter()
            .any(|x| x.histograms.contains_key(r#"pool_wait_ns{box="bouncer"}"#))
    );
    let direct = go(
        vec![buyers(), wide_checkout(), pg20()],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "db", "stock_store"),
        ],
    );
    assert!(
        counter(
            &direct,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
}

#[test]
fn session_mode_ties_a_server_to_each_client() {
    let (b, l) = pooled("pgbouncer", "session", 10, 0.0, pg20());
    assert!(counter(&go(b, &l), r#"errors_total{box="checkout",code="timeout"}"#) > 0);
}

#[test]
fn pinning_loses_multiplexing() {
    let waits = |pin: f64| {
        let (b, l) = pooled(
            "proxysql",
            "transaction",
            10,
            pin,
            my_box("db", json!({"kind":"conditional_update"}), "read_committed"),
        );
        counter(&go(b, &l), r#"errors_total{box="checkout",code="timeout"}"#)
    };
    assert!(waits(1.0) > waits(0.0));
}

#[test]
fn pooler_beyond_max_connections_surfaces_and_finishes() {
    let (b, l) = pooled("pgbouncer", "transaction", 50, 0.0, pg20());
    let r = go(b, &l);
    assert!(
        counter(
            &r,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
    assert!(!r.summary.truncated);
    assert_eq!(r.engine.model().outcome_counts().unresolved_attempts, 0);
}

#[test]
fn client_gate_refuses_beyond_max_client_conn() {
    let (mut b, l) = pooled("pgbouncer", "transaction", 10, 0.0, pg20());
    b[2]["max_client_conn"] = json!(8);
    assert!(
        counter(
            &go(b, &l),
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
}

/// The pooler's view after a run: the server pool stays within `pool_size`, the client gate
/// counts the checkout's 128 connections at most, and no transaction is left waiting.
#[test]
fn pooler_view_reports_the_pools() {
    let (b, l) = pooled("pgbouncer", "transaction", 10, 0.0, pg20());
    let r = go(b, &l);
    let v = r.engine.model().pooler_view(0);
    assert!(v.server_open >= 1 && v.server_open <= 10, "{v:?}");
    assert!(v.clients_open >= 1 && v.clients_open <= 128, "{v:?}");
    assert_eq!(v.waiting, 0, "{v:?}");
    assert_eq!(
        gauge_last(&r, r#"client_connections{box="bouncer"}"#),
        Some(f64::from(v.clients_open))
    );
}
