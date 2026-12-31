mod common;

use common::{counter, edge_design, go, preset, push_box, push_link, scenario_file, summary};
use failcraft_schema::{CheckId, CheckStatus, RunRequest};
use serde_json::{Value, json};

fn fault_scenario(faults: Vec<Value>) -> Value {
    let mut s = scenario_file("alibaba-2012-mini");
    s["faults"] = json!(faults);
    s
}

fn check(r: &common::Run, id: CheckId) -> CheckStatus {
    summary(r)
        .checks
        .into_iter()
        .find(|c| c.id == id)
        .unwrap()
        .status
}

fn sum_bucket_counter(r: &common::Run, key: &str, start_min_ms: u64, start_max_ms: u64) -> u64 {
    let min_ns = start_min_ms * 1_000_000;
    let max_ns = start_max_ms * 1_000_000;
    r.buckets
        .iter()
        .filter(|b| b.start_ns >= min_ns && b.start_ns <= max_ns)
        .map(|b| b.counters.get(key).copied().unwrap_or(0))
        .sum()
}

#[test]
fn store_pause_stalls_then_recovers() {
    let d = preset("04-conditional-update");
    let s = fault_scenario(vec![json!({
        "at_ms": 1000,
        "target": "stock_store",
        "kind": {"kind": "pause", "duration_ms": 6000}
    })]);
    let r = go(d, s, 60_000);
    assert_eq!(
        sum_bucket_counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#, 1100, 6900),
        0
    );
    assert!(counter(&r, r#"errors_total{box="checkout",code="timeout"}"#) > 0);
    assert!(sum_bucket_counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#, 7000, 60_000) > 0);
    assert_eq!(check(&r, CheckId::Oversold), CheckStatus::Pass);
}

#[test]
fn flow_store_pause_holds_service_and_ages_waiters() {
    let mut d = common::tiny(json!({"kind":"conditional_update"}), "read_committed");
    d["boxes"][1]["db_timeout_ms"] = json!(100);
    d["boxes"][2]["cpu_cores"] = json!(1);
    let mut s = common::scenario(20, 100, 2);
    s["faults"] = json!([{
        "at_ms": 0, "target": "stock_store",
        "kind": {"kind": "pause", "duration_ms": 300}
    }]);
    let mut req = common::request(d, s, "000000000000002a", 3000);
    let exact = common::run(&req);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    let confirms = r#"orders_confirmed_total{sku="sku-0"}"#;
    let timeouts = r#"errors_total{box="checkout",code="timeout"}"#;
    assert_eq!(sum_bucket_counter(&exact, confirms, 0, 200), 0);
    assert!(exact.counters[timeouts] > 0);
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.end_ns <= 300_000_000)
            .all(|b| !b.counters.contains_key(confirms))
    );
    assert!(flow.counters.get(timeouts).copied().unwrap_or(0) > 0);
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.start_ns >= 300_000_000)
            .any(|b| b.counters.contains_key(confirms))
    );
}

#[test]
fn kill_releases_locks_and_store_recovers() {
    let mut d = preset("02-select-for-update");
    d["boxes"][3]["stmt_time"] = json!({"kind": "constant", "ns": 10_000_000});
    let s = fault_scenario(vec![json!({
        "at_ms": 500,
        "target": "stock_store",
        "kind": {"kind": "kill", "duration_ms": 500}
    })]);
    let r = go(d, s, 60_000);
    let o = r.engine.model().outcome_counts();
    assert!(o.connection_lost > 0);
    assert!(o.unavailable > 0);
    assert!(sum_bucket_counter(&r, r#"orders_confirmed_total{sku="sku-0"}"#, 1100, 60_000) > 0);
    assert_eq!(r.engine.model().db_locks_held(), 0);
    assert!(!r.summary.truncated);
    assert_eq!(check(&r, CheckId::Oversold), CheckStatus::Pass);
}

#[test]
fn restart_aborts_in_flight_only() {
    let mut d = preset("02-select-for-update");
    d["boxes"][3]["stmt_time"] = json!({"kind": "constant", "ns": 10_000_000});
    let s = fault_scenario(vec![json!({
        "at_ms": 500,
        "target": "stock_store",
        "kind": {"kind": "restart"}
    })]);
    let r = go(d, s, 60_000);
    let o = r.engine.model().outcome_counts();
    assert!(o.connection_lost > 0);
    assert_eq!(o.unavailable, 0);
}

#[test]
fn flow_store_outage_rejects_new_connections_and_recovers() {
    let design = common::tiny(json!({"kind":"conditional_update"}), "read_committed");
    let mut s = common::scenario(12, 100, 1);
    s["buyers"]["arrival"] = json!({"kind": "waves", "count": 3, "window_ms": 1, "gap_ms": 499});
    s["faults"] = json!([{
        "at_ms": 200,
        "target": "stock_store",
        "kind": {"kind": "kill", "duration_ms": 600}
    }]);
    let mut req = common::request(design, s, "000000000000002a", 3000);
    let exact = common::run(&req);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    let unavailable = r#"errors_total{box="checkout",code="unavailable"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    assert_eq!(exact.counters[unavailable], 4);
    assert_eq!(exact.counters[confirmed], 8);
    assert!(flow.counters[unavailable].abs_diff(4) <= 1);
    assert!(flow.counters[confirmed].abs_diff(8) <= 1);
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.start_ns >= 200_000_000 && b.end_ns <= 800_000_000)
            .all(|b| !b.counters.contains_key(confirmed))
    );
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.start_ns >= 800_000_000)
            .any(|b| b.counters.contains_key(confirmed))
    );
}

#[test]
fn flow_pooler_faults_keep_connection_refusal_separate_from_statement_pause() {
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let unavailable = r#"errors_total{box="checkout",code="unavailable"}"#;
    for mode in ["transaction", "session"] {
        let (boxes, links) = common::pooled(
            "pgbouncer",
            mode,
            32,
            0.0,
            common::pg_box("db", json!({"kind":"conditional_update"}), "read_committed"),
        );
        let design = common::design(boxes, &links);
        for kind in ["pause", "latency", "down", "kill", "restart"] {
            let mut s = common::scenario(12, 100, 1);
            s["skus"][0]["per_user_limit"] = json!(1);
            s["buyers"]["arrival"] = json!({"kind":"waves","count":3,"window_ms":1,"gap_ms":499});
            let fault = if kind == "latency" {
                json!({"kind":"latency","duration_ms":600,"latency_ms":350})
            } else {
                json!({"kind":kind,"duration_ms":600})
            };
            s["faults"] = json!([{"at_ms":200,"target":"stock_store","kind":fault}]);
            let mut req = common::request(design.clone(), s, "000000000000002a", 3000);
            req.options.bucket_ms = 10;
            let exact = common::run(&req);
            req.engine = failcraft_schema::EngineKind::Flow;
            let flow = common::run_flow(&req);
            let down = matches!(kind, "down" | "kill" | "restart");
            let refused = if down { 4 } else { 0 };
            assert_eq!(counter(&exact, unavailable), refused, "Exact {mode} {kind}");
            assert_eq!(
                counter(&exact, confirmed),
                12 - refused,
                "Exact {mode} {kind}"
            );
            assert_eq!(
                flow.counters.get(unavailable).copied().unwrap_or(0),
                refused,
                "Flow {mode} {kind}"
            );
            let confirmed_mass = flow.engine.model().facts().confirmed;
            assert!(
                (confirmed_mass - (12 - refused) as f64).abs() < 0.001,
                "Flow {mode} {kind}: confirmed {confirmed_mass}"
            );
            for buckets in [&exact.buckets, &flow.buckets] {
                let during = buckets.iter().any(|b| {
                    b.start_ns >= 200_000_000
                        && b.end_ns <= 800_000_000
                        && b.counters.contains_key(confirmed)
                });
                assert_eq!(during, !down, "{mode} {kind}");
                assert!(
                    buckets
                        .iter()
                        .any(|b| b.start_ns >= 800_000_000 && b.counters.contains_key(confirmed)),
                    "{mode} {kind}"
                );
            }
        }
    }
}

#[test]
fn flow_pooler_restart_aborts_live_sql_without_a_connection_outage() {
    let mut pg = common::pg_box("db", json!({"kind":"conditional_update"}), "read_committed");
    pg["stmt_time"] = json!({"kind":"constant","ns":100_000_000});
    for (mode, retry) in [
        ("transaction", false),
        ("session", false),
        ("transaction", true),
        ("session", true),
    ] {
        let (mut boxes, links) = common::pooled("pgbouncer", mode, 32, 0.0, pg.clone());
        if retry {
            boxes[1]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":20}});
        }
        let mut s = common::scenario(8, 100, 1);
        s["skus"][0]["per_user_limit"] = json!(1);
        s["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":499});
        s["faults"] = json!([{"at_ms":50,"target":"stock_store","kind":{"kind":"restart"}}]);
        let mut req = common::request(common::design(boxes, &links), s, "000000000000002a", 3000);
        req.options.bucket_ms = 10;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
        let unavailable = r#"errors_total{box="checkout",code="unavailable"}"#;
        assert_eq!(
            exact.engine.model().outcome_counts().connection_lost,
            4,
            "Exact {mode}"
        );
        assert_eq!(
            exact.engine.model().outcome_counts().unavailable,
            0,
            "Exact {mode}"
        );
        let orders = if retry { 8 } else { 4 };
        assert_eq!(
            counter(&exact, confirmed),
            orders,
            "Exact {mode} retry {retry}"
        );
        assert!(
            flow.counters
                .get(unavailable)
                .copied()
                .unwrap_or(0)
                .abs_diff(4)
                <= 1,
            "Flow {mode} retry {retry}"
        );
        let first_confirmation_ms = if retry { 70 } else { 500 };
        assert!(
            (flow.engine.model().facts().confirmed - orders as f64).abs() < 0.001,
            "Flow {mode} retry {retry}: confirmed {}",
            flow.engine.model().facts().confirmed
        );
        assert!(
            flow.buckets
                .iter()
                .filter(|b| b.start_ns < first_confirmation_ms * 1_000_000)
                .all(|b| !b.counters.contains_key(confirmed)),
            "Flow {mode}"
        );
    }
}

fn split_order_store_design() -> Value {
    let mut pg = common::pg_box(
        "order-db",
        json!({"kind":"conditional_update"}),
        "read_committed",
    );
    pg["stmt_time"] = json!({"kind":"constant","ns":5_000_000});
    pg["commit_time"] = json!({"kind":"constant","ns":50_000_000});
    let kv = json!({
        "id":"kv","kind":"cache_kv","flavor":"valkey",
        "cmd_time":{"kind":"constant","ns":5_000_000},
        "script_time":{"kind":"constant","ns":5_000_000},
        "strategy":{"kind":"lua_reservation"}
    });
    common::design(
        vec![common::buyers(), common::checkout_box("checkout"), kv, pg],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "kv", "stock_store"),
            ("checkout", "order-db", "order_store"),
        ],
    )
}

#[test]
fn flow_order_store_faults_preserve_separate_valkey_stock() {
    let design = split_order_store_design();
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let unavailable = r#"errors_total{box="checkout",code="unavailable"}"#;
    let buyer_error = r#"requests_total{box="buyers",outcome="error"}"#;
    let reserved = r#"requests_total{box="kv",outcome="reserved"}"#;
    for (kind, at_ms, middle_confirmation) in [
        (json!({"kind":"down","duration_ms":450}), 350, None),
        (json!({"kind":"kill","duration_ms":450}), 350, None),
        (json!({"kind":"restart"}), 530, None),
        (
            json!({"kind":"pause","duration_ms":450}),
            350,
            Some((855, 0)),
        ),
        (
            json!({"kind":"latency","latency_ms":200,"duration_ms":450}),
            350,
            Some((960, 120)),
        ),
    ] {
        let mut scenario = common::scenario(12, 100, 1);
        scenario["buyers"]["arrival"] =
            json!({"kind":"waves","count":3,"window_ms":1,"gap_ms":499});
        scenario["faults"] = json!([{"at_ms":at_ms,"target":"order_store","kind":kind}]);
        let mut req = common::request(design.clone(), scenario, "000000000000002a", 2200);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let facts = flow.engine.model().facts();
        let expected_confirmed = if middle_confirmation.is_some() { 12 } else { 8 };
        assert_eq!(
            counter(&exact, confirmed),
            expected_confirmed,
            "Exact {kind}"
        );
        assert!(
            (facts.confirmed - expected_confirmed as f64).abs() < 0.001,
            "Flow {kind}"
        );
        let exact_stock = exact.engine.model().stock_view(0).true_remaining as f64;
        for stock in [facts.truth, facts.cache_value.unwrap()] {
            assert!(
                (stock - exact_stock).abs() < 0.001,
                "Flow {kind} stock {stock}"
            );
        }
        assert_eq!(counter(&exact, reserved), 12, "Exact {kind}");
        assert!(flow.counters[reserved].abs_diff(12) <= 1, "Flow {kind}");

        let expected_errors = 12 - expected_confirmed;
        for error in [unavailable, buyer_error] {
            assert_eq!(
                counter(&exact, error),
                expected_errors,
                "Exact {kind} {error}"
            );
            assert!(
                flow.counters
                    .get(error)
                    .copied()
                    .unwrap_or(0)
                    .abs_diff(expected_errors)
                    <= u64::from(expected_errors > 0),
                "Flow {kind} {error}"
            );
        }
        for buckets in [&exact.buckets, &flow.buckets] {
            let confirmation_in = |range: std::ops::Range<u64>| {
                buckets.iter().find_map(|b| {
                    let ms = b.start_ns / 1_000_000;
                    (range.contains(&ms) && b.counters.contains_key(confirmed)).then_some(ms)
                })
            };
            assert!(confirmation_in(55..150).is_some(), "first wave {kind}");
            assert!(confirmation_in(1050..1150).is_some(), "recovery {kind}");
            if let Some((expected_ms, tolerance)) = middle_confirmation {
                let ms = confirmation_in(350..1050).expect("middle wave confirmation");
                assert!(ms.abs_diff(expected_ms) <= tolerance, "{kind} at {ms} ms");
            } else {
                assert_eq!(confirmation_in(350..1050), None, "failed wave {kind}");
            }
            if kind["kind"] == "restart" {
                let stock_at = |ms: u64| {
                    buckets
                        .iter()
                        .find(|b| b.end_ns == ms * 1_000_000)
                        .unwrap()
                        .gauges[r#"stock_true{sku="sku-0"}"#]
                };
                assert!(stock_at(530) < 96.0, "claims held before restart");
                assert!(
                    (stock_at(800) - 96.0).abs() < 0.001,
                    "claims returned after restart"
                );
            }
        }
    }
}

#[test]
fn flow_order_store_retry_retains_the_valkey_claim_until_terminal_result() {
    let restart = |at_ms| json!({"at_ms":at_ms,"target":"order_store","kind":{"kind":"restart"}});
    let down = |duration_ms| json!({"at_ms":350,"target":"order_store","kind":{"kind":"down","duration_ms":duration_ms}});
    let terminal_restart =
        json!({"at_ms":575,"target":"order_store","kind":{"kind":"restart","duration_ms":250}});
    for (faults, backoff_ms, expected_confirmed, expected_failed_tries) in [
        (vec![restart(530)], 20, 12, 4),
        (vec![restart(530), terminal_restart], 20, 8, 8),
        (vec![down(450)], 20, 8, 8),
        (vec![down(250)], 120, 12, 4),
    ] {
        let mut design = split_order_store_design();
        design["boxes"][1]["retry"] =
            json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":backoff_ms}});
        let mut scenario = common::scenario(12, 100, 1);
        scenario["buyers"]["arrival"] =
            json!({"kind":"waves","count":3,"window_ms":1,"gap_ms":499});
        scenario["faults"] = json!(faults);
        let mut req = common::request(design, scenario, "000000000000002a", 2200);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);

        assert_eq!(
            counter(&exact, r#"orders_confirmed_total{sku="sku-0"}"#),
            expected_confirmed
        );
        let facts = flow.engine.model().facts();
        assert!(
            (facts.confirmed - expected_confirmed as f64).abs() < 0.001,
            "{faults:?} confirmed {}",
            facts.confirmed
        );
        let expected_stock = exact.engine.model().stock_view(0).true_remaining as f64;
        for stock in [facts.truth, facts.cache_value.unwrap()] {
            assert!(
                (stock - expected_stock).abs() < 0.001,
                "{faults:?} stock {stock}"
            );
        }
        // Aggregate admission can leave some of the initial wave outside a short fault window.
        let sql_tolerance = if expected_confirmed == 12 { 2 } else { 1 };
        for (counter_name, expected, tolerance) in [
            (r#"requests_total{box="kv",outcome="reserved"}"#, 12, 1),
            (r#"retries_total{box="checkout"}"#, 4, sql_tolerance),
            (
                r#"errors_total{box="checkout",code="unavailable"}"#,
                expected_failed_tries,
                sql_tolerance,
            ),
            (
                r#"requests_total{box="buyers",outcome="error"}"#,
                12 - expected_confirmed,
                0,
            ),
        ] {
            assert_eq!(
                counter(&exact, counter_name),
                expected,
                "{faults:?} {counter_name}"
            );
            let modeled = flow.counters.get(counter_name).copied().unwrap_or(0);
            assert!(
                modeled.abs_diff(expected) <= tolerance,
                "{faults:?} {counter_name} {modeled}"
            );
        }
        let backoff_interval = if faults[0]["kind"]["kind"] == "restart" {
            Some((530, 545))
        } else if expected_confirmed == 12 {
            Some((590, 610))
        } else {
            None
        };
        if let Some((held, retrying)) = backoff_interval {
            for buckets in [&exact.buckets, &flow.buckets] {
                let stock_at = |ms: u64| {
                    buckets
                        .iter()
                        .find(|b| b.end_ns == ms * 1_000_000)
                        .unwrap()
                        .gauges[r#"stock_true{sku="sku-0"}"#]
                };
                assert!(stock_at(held) < 96.0, "claim held for SQL attempt");
                assert!(
                    stock_at(retrying) <= stock_at(held) + 0.001,
                    "retained through backoff"
                );
                assert!(
                    (stock_at(850) - (expected_stock + 4.0)).abs() < 0.001,
                    "after retry settles"
                );
            }
        }
    }
}

#[test]
fn flow_paid_checkout_settles_separate_sql_writes_across_restart() {
    const CAPTURED: &str = r#"requests_total{box="pay",outcome="captured"}"#;
    const DECLINED: &str = r#"requests_total{box="pay",outcome="failed"}"#;
    const SQL_COMMIT: &str = r#"requests_total{box="order-db",outcome="commit"}"#;
    const SQL_RETRY: &str = r#"retries_total{box="checkout"}"#;
    for (at_ms, duration_ms, backoff_ms, settle_start_ms, declined, buyer_timeout, outcome) in [
        (30, 0, 0, 0, false, 500, "error"),
        (185, 0, 0, 185, false, 500, "ok"),
        (185, 0, 0, 185, true, 500, "payment_failed"),
        (185, 100, 0, 285, true, 250, "timeout"),
        (185, 0, 80, 265, false, 500, "ok"),
        (185, 100, 80, 345, true, 375, "timeout"),
    ] {
        let mut design = common::with_pay(
            split_order_store_design(),
            100_000_000,
            if declined { 1.0 } else { 0.0 },
            2000,
        );
        design["boxes"][1]["threads_per_replica"] = json!(32);
        design["boxes"][1]["pool_size"] = json!(32);
        if backoff_ms > 0 {
            design["boxes"][1]["retry"]["backoff"] = json!({"kind":"fixed","ms":backoff_ms});
        }
        let mut scenario = common::scenario(4, 100, 1);
        scenario["buyers"]["timeout_ms"] = json!(buyer_timeout);
        scenario["faults"] = json!([{
            "at_ms":at_ms,"target":"order_store","kind":{"kind":"restart","duration_ms":duration_ms}
        }]);
        let mut req = common::request(design, scenario, "000000000000002a", 1000);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let stock = exact.engine.model().stock_view(0);
        let modeled = flow.engine.model().facts();
        let payment_started = at_ms > 30;
        let expected_confirmed = if payment_started && !declined { 4 } else { 0 };
        assert_eq!(stock.confirmed, expected_confirmed, "{outcome}");
        assert!(
            (modeled.confirmed - stock.confirmed as f64).abs() < 0.001,
            "{outcome}"
        );
        assert_eq!(
            stock.true_remaining,
            100 - expected_confirmed as i64,
            "{outcome}"
        );
        for model_stock in [modeled.truth, modeled.cache_value.unwrap()] {
            assert!(
                (model_stock - stock.true_remaining as f64).abs() < 0.001,
                "{outcome} stock {model_stock}"
            );
        }

        let buyer_reply = format!(r#"requests_total{{box="buyers",outcome="{outcome}"}}"#);
        for (key, expected) in [
            (CAPTURED, if payment_started && !declined { 4 } else { 0 }),
            (DECLINED, if payment_started && declined { 4 } else { 0 }),
            (SQL_COMMIT, if payment_started { 8 } else { 0 }),
            (buyer_reply.as_str(), 4),
        ] {
            assert_eq!(counter(&exact, key), expected, "{outcome} {key}");
            let actual = flow.counters.get(key).copied().unwrap_or(0);
            assert!(
                actual.abs_diff(expected) <= u64::from(expected > 0),
                "{outcome} {key} {actual}"
            );
        }
        let exact_retries = counter(&exact, SQL_RETRY);
        let flow_retries = flow.counters.get(SQL_RETRY).copied().unwrap_or(0);
        if payment_started {
            assert!(
                exact_retries >= 4 && flow_retries >= 3,
                "{outcome} SQL retries"
            );
            for buckets in [&exact.buckets, &flow.buckets] {
                let recovery_ns: u64 = settle_start_ms * 1_000_000;
                let stock_before_commit = buckets
                    .iter()
                    .find(|b| b.end_ns == recovery_ns + 30_000_000)
                    .unwrap();
                assert!(
                    (stock_before_commit.gauges[r#"stock_true{sku="sku-0"}"#] - 96.0).abs() < 0.001,
                    "{outcome} claim while settlement retries"
                );
                assert!(
                    buckets.iter().any(|b| {
                        b.start_ns >= recovery_ns + 50_000_000
                            && b.start_ns < recovery_ns + 65_000_000
                            && b.counters.contains_key(SQL_COMMIT)
                    }),
                    "{outcome} settlement commit timing"
                );
            }
            if backoff_ms > 0 {
                let expected_retries = if duration_ms == 0 { 4 } else { 8 };
                assert_eq!(
                    exact_retries, expected_retries,
                    "{outcome} fixed SQL retries"
                );
                assert!(
                    flow_retries.abs_diff(expected_retries) <= 1,
                    "{outcome} fixed SQL retries {flow_retries}"
                );
                let mut expected_retry_buckets = vec![at_ms as u64];
                if duration_ms > 0 {
                    expected_retry_buckets.push((at_ms + backoff_ms) as u64);
                }
                for buckets in [&exact.buckets, &flow.buckets] {
                    let retry_buckets: Vec<_> = buckets
                        .iter()
                        .filter(|b| b.counters.contains_key(SQL_RETRY))
                        .map(|b| b.start_ns / 1_000_000)
                        .collect();
                    assert_eq!(
                        retry_buckets, expected_retry_buckets,
                        "{outcome} SQL retry cadence"
                    );
                }
            }
        } else {
            assert_eq!((exact_retries, flow_retries), (0, 0));
        }
    }
}

#[test]
fn flow_paid_checkout_preserves_exponential_settlement_cadence() {
    const CAPTURED: &str = r#"requests_total{box="pay",outcome="captured"}"#;
    const DECLINED: &str = r#"requests_total{box="pay",outcome="failed"}"#;
    const SQL_RETRY: &str = r#"retries_total{box="checkout"}"#;
    const SQL_COMMIT: &str = r#"requests_total{box="order-db",outcome="commit"}"#;
    const STOCK: &str = r#"stock_true{sku="sku-0"}"#;
    let restart = |at_ms, duration_ms| json!({"at_ms":at_ms,"target":"order_store","kind":{"kind":"restart","duration_ms":duration_ms}});
    for (name, declined, buyer_timeout, faults, retry_ms, commit_ms) in [
        (
            "capture",
            false,
            500,
            vec![restart(185, 0)],
            &[185][..],
            320,
        ),
        (
            "decline-cap",
            true,
            375,
            vec![restart(185, 480)],
            &[185, 265, 425, 585][..],
            800,
        ),
        (
            "capture-interrupted-retry",
            false,
            700,
            vec![restart(185, 0), restart(280, 0)],
            &[185, 280][..],
            495,
        ),
        (
            "decline-paused-retry",
            true,
            375,
            vec![
                restart(185, 0),
                json!({"at_ms":275,"target":"order_store","kind":{"kind":"pause","duration_ms":120}}),
            ],
            &[185][..],
            440,
        ),
    ] {
        let mut design = common::with_pay(
            split_order_store_design(),
            100_000_000,
            if declined { 1.0 } else { 0.0 },
            2000,
        );
        design["boxes"][1]["threads_per_replica"] = json!(32);
        design["boxes"][1]["pool_size"] = json!(32);
        design["boxes"][1]["retry"]["backoff"] =
            json!({"kind":"exponential","base_ms":80,"cap_ms":160});
        let mut scenario = common::scenario(4, 100, 1);
        scenario["buyers"]["timeout_ms"] = json!(buyer_timeout);
        scenario["faults"] = json!(faults);
        let mut req = common::request(design, scenario, "000000000000002a", 1100);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let stock = exact.engine.model().stock_view(0);
        let facts = flow.engine.model().facts();
        let confirmed = if declined { 0 } else { 4 };
        assert_eq!(stock.confirmed, confirmed, "{name}");
        assert!((facts.confirmed - confirmed as f64).abs() < 0.001, "{name}");
        assert_eq!(stock.true_remaining, 100 - confirmed as i64, "{name}");
        for remaining in [facts.truth, facts.cache_value.unwrap()] {
            assert!(
                (remaining - stock.true_remaining as f64).abs() < 0.001,
                "{name}"
            );
        }

        let reply = if declined { "timeout" } else { "ok" };
        let reply = format!(r#"requests_total{{box="buyers",outcome="{reply}"}}"#);
        for (key, expected) in [
            (CAPTURED, confirmed),
            (DECLINED, 4 - confirmed),
            (SQL_COMMIT, 8),
            (SQL_RETRY, retry_ms.len() as u64 * 4),
            (reply.as_str(), 4),
        ] {
            assert_eq!(counter(&exact, key), expected, "{name} {key}");
            let modeled = flow.counters.get(key).copied().unwrap_or(0);
            assert!(
                modeled.abs_diff(expected) <= u64::from(expected > 0),
                "{name} {key} {modeled}"
            );
        }
        for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
            let retried: Vec<_> = buckets
                .iter()
                .filter(|bucket| bucket.counters.contains_key(SQL_RETRY))
                .map(|bucket| bucket.start_ns / 1_000_000)
                .collect();
            assert_eq!(retried, retry_ms, "{name} retry buckets");
            let before = buckets
                .iter()
                .find(|bucket| bucket.end_ns / 1_000_000 == commit_ms - 10)
                .unwrap();
            assert_eq!(
                before.gauges[STOCK].round(),
                96.0,
                "{name} {engine} held stock, got {}",
                before.gauges[STOCK]
            );
            let committed = buckets
                .iter()
                .find(|bucket| bucket.start_ns / 1_000_000 == commit_ms)
                .unwrap();
            assert_eq!(
                committed.counters.get(SQL_COMMIT),
                Some(&4),
                "{name} settlement commit"
            );
        }
    }
}

#[test]
fn flow_paid_checkout_keeps_settlement_retries_across_local_pool_waits() {
    const SQL_RETRY: &str = r#"retries_total{box="checkout"}"#;
    const SQL_COMMIT: &str = r#"requests_total{box="order-db",outcome="commit"}"#;
    const DECLINED: &str = r#"requests_total{box="pay",outcome="failed"}"#;
    const STOCK: &str = r#"stock_true{sku="sku-0"}"#;
    let mut design = common::with_pay(split_order_store_design(), 100_000_000, 1.0, 2000);
    design["boxes"][1]["threads_per_replica"] = json!(32);
    design["boxes"][1]["pool_size"] = json!(2);
    design["boxes"][1]["retry"]["backoff"] =
        json!({"kind":"exponential","base_ms":80,"cap_ms":160});
    let mut scenario = common::scenario(4, 100, 1);
    scenario["buyers"]["timeout_ms"] = json!(1000);
    scenario["faults"] = json!([{
        "at_ms":225,"target":"order_store","kind":{"kind":"restart","duration_ms":300}
    }]);
    let mut req = common::request(design, scenario, "000000000000002a", 1500);
    req.options.bucket_ms = 5;
    let exact = common::run(&req);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    assert_eq!(exact.engine.model().stock_view(0).true_remaining, 100);
    let facts = flow.engine.model().facts();
    assert!((facts.truth - 100.0).abs() < 0.001);
    assert!((facts.cache_value.unwrap() - 100.0).abs() < 0.001);
    assert_eq!(counter(&exact, SQL_COMMIT), 8);
    assert_eq!(flow.counters.get(SQL_COMMIT), Some(&8));
    assert_eq!(counter(&exact, DECLINED), 4);
    let modeled_declines = flow.counters.get(DECLINED).copied().unwrap_or(0);
    assert!(modeled_declines.abs_diff(4) <= 1);
    for buckets in [&exact.buckets, &flow.buckets] {
        for at_ms in [225, 305, 465] {
            assert!(buckets.iter().any(|bucket| {
                bucket.start_ns / 1_000_000 == at_ms && bucket.counters.contains_key(SQL_RETRY)
            }));
        }
        let before_recovery = buckets
            .iter()
            .find(|bucket| bucket.end_ns / 1_000_000 == 525)
            .unwrap();
        assert!(before_recovery.gauges[STOCK].round() <= 98.0);
    }
    for kind in ["full_jitter", "decorrelated_jitter"] {
        req.params["design"]["boxes"][1]["retry"]["backoff"] =
            json!({"kind":kind,"base_ms":80,"cap_ms":160});
        let error = common::try_build_flow(&req).err().expect("jitter guard");
        assert!(
            error.contains("no, fixed, or exponential SQL backoff"),
            "{error}"
        );
    }
}

#[test]
fn flow_store_restart_releases_the_lock_backlog() {
    let mut d = preset("02-select-for-update");
    d["boxes"][3]["stmt_time"] = json!({"kind": "constant", "ns": 100_000_000});
    let mut s = common::scenario(50, 100, 1);
    s["skus"][0]["per_user_limit"] = json!(1);
    s["buyers"]["arrival"] = json!({"kind": "waves", "count": 2, "window_ms": 1, "gap_ms": 999});
    // after the ~101 ms idempotency claim, while the first purchase statements run
    s["faults"] = json!([{
        "at_ms": 150,
        "target": "stock_store",
        "kind": {"kind": "restart"}
    }]);
    let mut req = common::request(d, s, "000000000000002a", 10_000);
    let exact = common::run(&req);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    let unavailable = r#"errors_total{box="checkout",code="unavailable"}"#;
    assert_eq!(exact.engine.model().outcome_counts().unavailable, 0);
    assert!(exact.engine.model().outcome_counts().connection_lost > 0);
    assert!(flow.counters.get(unavailable).copied().unwrap_or(0) > 0);
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.start_ns >= 1_000_000_000)
            .any(|b| b
                .counters
                .contains_key(r#"orders_confirmed_total{sku="sku-0"}"#))
    );
}

#[test]
fn flow_worker_sql_faults_preserve_processing_and_retry_live_writes() {
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let unavailable = r#"errors_total{box="worker",code="unavailable"}"#;
    for (kind, at_ms) in [("pause", 50), ("down", 50), ("kill", 150), ("restart", 150)] {
        let mut design = common::async_design(
            json!({"kind":"rabbitmq","prefetch":4,"delivery_limit":20,"dead_letter":true,"memory_alarm_msgs":1000}),
        );
        common::worker_patch(&mut design, 0.0, 1000, 0.0, true, 100_000_000);
        common::set_box(
            &mut design,
            "worker",
            "/retry",
            json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":50}}),
        );
        if at_ms == 150 {
            common::set_box(
                &mut design,
                "db",
                "/stmt_time",
                json!({"kind":"constant","ns":20_000_000}),
            );
        }
        let mut traffic = common::scenario(8, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":499});
        traffic["faults"] =
            json!([{"at_ms":at_ms,"target":"order_store","kind":{"kind":kind,"duration_ms":300}}]);
        let mut req = common::request(design, traffic, "000000000000002a", 2000);
        req.options.bucket_ms = 10;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        assert_eq!(counter(&exact, confirmed), 8, "Exact {kind}");
        assert!(
            (flow.engine.model().facts().confirmed - 8.0).abs() < 0.001,
            "Flow {kind}: {}",
            flow.engine.model().facts().confirmed
        );
        let exact_errors = counter(&exact, unavailable);
        let flow_errors = flow.counters.get(unavailable).copied().unwrap_or(0);
        if at_ms == 150 {
            assert_eq!(exact_errors, 1, "Exact {kind}");
            assert!(
                flow_errors.abs_diff(exact_errors) <= 1,
                "Flow {kind}: {flow_errors}"
            );
            for buckets in [&exact.buckets, &flow.buckets] {
                assert!(
                    buckets
                        .iter()
                        .any(|b| (200_000_000..500_000_000).contains(&b.start_ns)
                            && b.counters.contains_key(confirmed)),
                    "{kind}"
                );
            }
            assert!(
                flow.buckets
                    .iter()
                    .filter(|b| b.start_ns < 150_000_000)
                    .all(|b| !b.counters.contains_key(unavailable)),
                "Flow {kind}"
            );
        } else {
            assert_eq!([exact_errors, flow_errors], [0, 0], "{kind}");
        }
        if kind == "pause" {
            for buckets in [&exact.buckets, &flow.buckets] {
                assert!(
                    buckets
                        .iter()
                        .filter(|b| b.end_ns <= 350_000_000)
                        .all(|b| !b.counters.contains_key(confirmed))
                );
            }
        }
    }
}

#[test]
fn flow_outbox_polling_cdc_and_worker_settlement_follow_sql_faults() {
    const PUBLISHED: &str = r#"published_total{box="relay"}"#;
    const CONFIRMED: &str = r#"orders_confirmed_total{sku="sku-0"}"#;
    for (polling, kind, at_ms, first_publish, first_confirm) in [
        (true, "pause", 50, 350, 450),
        (false, "pause", 50, 100, 350),
        (true, "kill", 50, 100, 200),
        (false, "kill", 50, 100, 210),
        (true, "restart", 101, 200, 310),
    ] {
        let mode = if polling {
            json!({"kind":"polling","interval_ms":100,"batch":100})
        } else {
            json!({"kind":"cdc","lag":{"kind":"constant","ns":100_000_000}})
        };
        let mut design = common::outbox_design(mode, 0.0);
        common::set_box(&mut design, "pay", "/fail_prob", json!(0.0));
        let mut traffic = common::scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        let fault = if kind == "restart" {
            json!({"kind":kind})
        } else {
            json!({"kind":kind,"duration_ms":300})
        };
        traffic["faults"] = json!([{"at_ms":at_ms,"target":"stock_store","kind":fault}]);
        let mut req = common::request(design, traffic, "000000000000002a", 1500);
        req.options.bucket_ms = 10;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let case = format!("polling {polling}, {kind} at {at_ms} ms");
        assert_eq!(counter(&exact, PUBLISHED), 4, "Exact {case}");
        assert_eq!(counter(&exact, CONFIRMED), 4, "Exact {case}");
        assert!(
            (flow.engine.model().facts().confirmed - 4.0).abs() < 0.001,
            "Flow {case}"
        );
        for (metric, expected_ms) in [(PUBLISHED, first_publish), (CONFIRMED, first_confirm)] {
            let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .find(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
                    .unwrap_or(u64::MAX)
            };
            assert_eq!(first(&exact.buckets), expected_ms, "Exact {case} {metric}");
            let measured = first(&flow.buckets);
            assert!(
                measured >= expected_ms.saturating_sub(10) && measured <= expected_ms + 40,
                "Flow {case} {metric}: expected {expected_ms}, got {measured}"
            );
        }
    }
}

#[test]
fn flow_worker_payment_declines_restore_stock_after_sql_resumes() {
    let stock = r#"stock_true{sku="sku-0"}"#;
    for relay in [false, true] {
        let mode = json!({"kind":"cdc","lag":{"kind":"constant","ns":100_000_000}});
        let mut design = if relay {
            common::outbox_design(mode, 0.0)
        } else {
            let mut d = common::async_design(common::rabbit(10, 20, true, 100_000));
            push_box(
                &mut d,
                json!({"id":"pay","kind":"payment","latency":{"kind":"constant","ns":100_000_000},"fail_prob":1.0,"timeout_ms":2000}),
            );
            push_link(&mut d, "worker", "pay", "payment_provider");
            push_link(&mut d, "worker", "db", "stock_store");
            d
        };
        common::set_box(&mut design, "pay", "/fail_prob", json!(1.0));
        let mut traffic = common::scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["faults"] =
            json!([{"at_ms":50,"target":"stock_store","kind":{"kind":"pause","duration_ms":300}}]);
        let mut req = common::request(design, traffic, "000000000000002a", 1500);
        req.options.bucket_ms = 10;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for buckets in [&exact.buckets, &flow.buckets] {
            let before_resume = buckets.iter().find(|b| b.end_ns == 350_000_000).unwrap();
            assert!(
                (before_resume.gauges[stock] - 96.0).abs() < 0.001,
                "relay {relay}"
            );
            assert!(
                (buckets.last().unwrap().gauges[stock] - 100.0).abs() < 0.001,
                "relay {relay}"
            );
        }
        assert!(
            (flow.engine.model().facts().restored - 4.0).abs() < 0.001,
            "relay {relay}"
        );
    }
}

#[test]
fn flow_worker_retries_interrupted_settlement_without_replaying_payment() {
    let mut d = common::outbox_design(
        json!({"kind":"cdc","lag":{"kind":"constant","ns":100_000_000}}),
        0.0,
    );
    common::set_box(
        &mut d,
        "db",
        "/commit_time",
        json!({"kind":"constant","ns":20_000_000}),
    );
    common::set_box(&mut d, "pay", "/fail_prob", json!(0.0));
    common::set_box(
        &mut d,
        "worker",
        "/retry",
        json!({"max_attempts":1,"backoff":{"kind":"fixed","ms":20}}),
    );
    let mut traffic = common::scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["faults"] = json!([{"at_ms":235,"target":"stock_store","kind":{"kind":"restart"}}]);
    let mut req = common::request(d, traffic, "000000000000002a", 1500);
    req.options.bucket_ms = 5;
    let exact = common::run(&req);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    let unavailable = r#"errors_total{box="worker",code="unavailable"}"#;
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    assert_eq!(counter(&exact, captured), 4);
    assert_eq!(counter(&exact, confirmed), 4);
    assert!(counter(&exact, unavailable) > 0);
    assert!(
        flow.counters
            .get(captured)
            .copied()
            .unwrap_or(0)
            .abs_diff(4)
            <= 1
    );
    assert!((flow.engine.model().facts().confirmed - 4.0).abs() < 0.001);
    assert!(
        exact
            .buckets
            .iter()
            .any(|b| { b.start_ns == 235_000_000 && b.counters.contains_key(unavailable) })
    );
    req.params["scenario"]["faults"][0]["at_ms"] = json!(1400);
    let baseline = common::run_flow(&req);
    let first_confirmation = |run: &common::FlowRun| {
        run.buckets
            .iter()
            .find(|b| b.counters.contains_key(confirmed))
            .unwrap()
            .start_ns
    };
    assert!(first_confirmation(&flow) >= first_confirmation(&baseline) + 20_000_000);
}

fn paid_restart_design(direct: bool, reconcile: bool) -> Value {
    let mut design = if direct {
        let mut d = common::async_design(common::rabbit(10, 20, true, 100_000));
        push_box(
            &mut d,
            json!({"id":"pay","kind":"payment","latency":{"kind":"constant","ns":100_000_000},"fail_prob":0.0,"timeout_ms":2000}),
        );
        push_link(&mut d, "worker", "pay", "payment_provider");
        push_link(&mut d, "worker", "db", "stock_store");
        d
    } else {
        common::outbox_design(
            json!({"kind":"cdc","lag":{"kind":"constant","ns":100_000_000}}),
            0.0,
        )
    };
    common::set_box(
        &mut design,
        "db",
        "/stmt_time",
        json!({"kind":"constant","ns":5_000_000}),
    );
    common::set_box(
        &mut design,
        "db",
        "/commit_time",
        json!({"kind":"constant","ns":20_000_000}),
    );
    common::set_box(&mut design, "pay", "/fail_prob", json!(0.0));
    common::set_box(&mut design, "worker", "/restart_ms", json!(200));
    if reconcile {
        push_box(
            &mut design,
            json!({"id":"recon","kind":"reconciler","interval_ms":300,"repair_stock":false,"repair_payments":true,"settle_after_ms":100}),
        );
        push_link(&mut design, "recon", "db", "order_store");
        push_link(&mut design, "recon", "pay", "payment_provider");
    }
    design
}

#[test]
fn flow_paid_worker_restart_preserves_charge_and_interrupts_settlement() {
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let failed = r#"requests_total{box="pay",outcome="failed"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    for (direct, at_ms, reconcile, declines, first_confirmation, stock) in [
        (false, 60, false, false, Some(390), 99.0),
        (false, 145, false, false, Some(520), 99.0),
        (false, 180, false, false, None, 99.0),
        (false, 245, false, false, None, 99.0),
        (false, 285, false, false, Some(265), 99.0),
        (false, 180, true, false, Some(350), 99.0),
        (false, 245, true, false, None, 99.0),
        (false, 180, true, true, None, 100.0),
        (true, 75, false, false, None, 99.0),
        (true, 100, true, false, Some(350), 99.0),
    ] {
        let mut design = paid_restart_design(direct, reconcile);
        if declines {
            common::set_box(&mut design, "pay", "/fail_prob", json!(1.0));
        }
        if at_ms == 145 {
            common::set_box(
                &mut design,
                "worker",
                "/process_time",
                json!({"kind":"constant","ns":50_000_000}),
            );
        }
        let mut traffic = common::scenario(1, 100, 1);
        traffic["faults"] =
            json!([{"at_ms":at_ms,"target":"queue_consumer","kind":{"kind":"restart"}}]);
        if at_ms == 245 {
            // Hold the confirmation open across the restart despite Flow's spread in order starts.
            traffic["faults"].as_array_mut().unwrap().push(json!({
                "at_ms":200,"target":"stock_store","kind":{"kind":"latency","duration_ms":200,"latency_ms":30}
            }));
        }
        let mut req = common::request(design, traffic, "000000000000002a", 1250);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        let first = |buckets: &[failcraft_schema::BucketSnapshot], key| {
            buckets
                .iter()
                .find(|b| b.counters.contains_key(key))
                .map(|b| b.start_ns / 1_000_000)
        };
        assert_eq!(counter(&exact, captured), u64::from(!declines));
        assert_eq!(counter(&exact, failed), u64::from(declines));
        assert_eq!(first(&exact.buckets, confirmed), first_confirmation);
        assert_eq!(
            exact.engine.model().stock_view(0).true_remaining as f64,
            stock
        );
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let facts = flow.engine.model().facts();
        let label =
            format!("direct {direct}, restart {at_ms}, reconcile {reconcile}, declines {declines}");
        assert!(
            (facts.confirmed - f64::from(first_confirmation.is_some())).abs() < 0.001,
            "{label}: confirmed {}",
            facts.confirmed
        );
        if let Some(ms) = first_confirmation {
            assert!(
                first(&flow.buckets, confirmed).is_some_and(|time| time.abs_diff(ms) <= 15),
                "{label}: first confirmation {:?}",
                first(&flow.buckets, confirmed)
            );
        }
        assert!(
            (flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#] - stock).abs()
                < 0.001,
            "{label}: stock"
        );
        let provider = if declines { failed } else { captured };
        let displayed = flow.counters.get(provider).copied().unwrap_or_default();
        if direct {
            // The purchase-to-payment path splits one delivery across Fluid cohorts.
            assert!(displayed <= 1, "{label}: repeated payment");
        } else {
            assert_eq!(displayed, 1, "{label}");
            assert!(
                first(&flow.buckets, provider)
                    .unwrap()
                    .abs_diff(first(&exact.buckets, provider).unwrap())
                    <= 15,
                "{label}: provider at {:?}",
                first(&flow.buckets, provider)
            );
        }
        let unresolved = f64::from(!declines && first_confirmation.is_none());
        assert!(
            (facts.late_captures - unresolved).abs() < 0.001,
            "{label}: unresolved capture mass {}",
            facts.late_captures
        );
        if direct || at_ms == 180 || at_ms == 245 {
            assert_eq!(
                flow.counters
                    .get(r#"requests_total{box="worker",outcome="duplicate"}"#)
                    .copied()
                    .unwrap_or_default(),
                1,
                "{label}: duplicate acknowledgement"
            );
        }
    }
}

#[test]
fn flow_paid_worker_restart_shares_reservations_with_expiry() {
    let expired = r#"expired_total{box="expiry"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    for (direct, at_ms, reconcile, provider_ms, expect_confirm, expire_ms, refund_ms) in [
        (false, 60, false, 100, None, Some(430), None),
        (false, 60, true, 100, None, None, None),
        (false, 180, false, 100, None, Some(430), Some(430)),
        (false, 245, false, 100, None, None, None),
        (false, 180, true, 100, Some(350), None, None),
        (false, 180, false, 600, None, Some(430), Some(740)),
        (true, 75, false, 100, None, Some(430), Some(430)),
    ] {
        let mut design = paid_restart_design(direct, reconcile);
        common::set_box(
            &mut design,
            "pay",
            "/latency",
            json!({"kind":"constant","ns":provider_ms * 1_000_000}),
        );
        common::set_box(
            &mut design,
            "worker",
            "/restart_ms",
            json!(if at_ms == 60 { 500 } else { 200 }),
        );
        push_box(
            &mut design,
            json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
        );
        push_link(&mut design, "expiry", "db", "order_store");
        push_link(&mut design, "expiry", "db", "stock_store");
        let mut traffic = common::scenario(1, 100, 1);
        traffic["payment_window_ms"] = json!(300);
        traffic["faults"] =
            json!([{"at_ms":at_ms,"target":"queue_consumer","kind":{"kind":"restart"}}]);
        if at_ms == 245 {
            traffic["faults"].as_array_mut().unwrap().push(json!({
                "at_ms":200,"target":"stock_store","kind":{"kind":"latency","duration_ms":200,"latency_ms":30}
            }));
        }
        let mut req = common::request(design, traffic, "000000000000002a", 1250);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let first = |buckets: &[failcraft_schema::BucketSnapshot], key| {
            buckets
                .iter()
                .find(|b| b.counters.contains_key(key))
                .map(|b| b.start_ns / 1_000_000)
        };
        let label = format!(
            "direct {direct}, restart {at_ms}, reconcile {reconcile}, provider {provider_ms}"
        );
        for (key, expected) in [
            (expired, expire_ms),
            (refunded, refund_ms),
            (confirmed, expect_confirm),
            (
                r#"reconciled_total{box="recon",kind="cancel"}"#,
                (at_ms == 60 && reconcile).then_some(355),
            ),
        ] {
            assert_eq!(first(&exact.buckets, key), expected);
            let estimated = first(&flow.buckets, key);
            match (estimated, expected) {
                (Some(got), Some(want)) => {
                    assert!(got.abs_diff(want) <= 10, "{label}: {key} at {got} ms")
                }
                (None, None) => {}
                _ => panic!("{label}: {key} expected {expected:?}, got {estimated:?}"),
            }
            assert_eq!(
                flow.counters.get(key).copied().unwrap_or_default(),
                u64::from(expected.is_some()),
                "{label}: {key}"
            );
        }
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (stock - exact.engine.model().stock_view(0).true_remaining as f64).abs() < 0.001,
            "{label}: stock {stock}"
        );
        let captured = r#"requests_total{box="pay",outcome="captured"}"#;
        assert_eq!(counter(&exact, captured), u64::from(at_ms != 60), "{label}");
        let displayed = flow.counters.get(captured).copied().unwrap_or_default();
        if direct {
            assert!(displayed <= 1, "{label}: repeated payment");
        } else {
            assert_eq!(displayed, u64::from(at_ms != 60), "{label}");
        }
    }
}

#[test]
fn flow_paid_worker_restart_preserves_a_capture_with_a_lost_reply() {
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    for (direct, at_ms, expiry, reconcile, cutoff) in [
        (false, 180, false, true, false),
        (false, 280, false, true, false),
        (false, 280, false, false, false),
        (false, 180, true, false, false),
        (false, 280, true, false, false),
        (false, 280, true, true, false),
        (false, 500, false, true, false),
        (false, 450, false, true, true),
        (true, 195, false, true, false),
    ] {
        let mut design = paid_restart_design(direct, reconcile);
        common::set_box(&mut design, "pay", "/unknown_outcome_prob", json!(1.0));
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
        }
        if cutoff {
            common::set_box(&mut design, "recon", "/interval_ms", json!(500));
        }
        let mut traffic = common::scenario(1, 100, 1);
        traffic["payment_window_ms"] = json!(300);
        traffic["faults"] =
            json!([{"at_ms":at_ms,"target":"queue_consumer","kind":{"kind":"restart"}}]);
        if cutoff {
            traffic["faults"].as_array_mut().unwrap().push(json!({
                "at_ms":400,"target":"stock_store","kind":{"kind":"latency","duration_ms":100,"latency_ms":30}
            }));
        }
        let mut req = common::request(design, traffic, "000000000000002a", 1250);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label =
            format!("direct {direct}, restart {at_ms}, expiry {expiry}, reconcile {reconcile}");
        for (key, expected, at) in [
            (captured, true, 240),
            (confirmed, reconcile && !cutoff, 350),
            (expired, expiry && !reconcile, 430),
            (refunded, expiry && !reconcile, 430),
        ] {
            assert_eq!(
                counter(&exact, key),
                u64::from(expected),
                "Exact {label}: {key}"
            );
            if direct && key == captured {
                assert!(
                    flow.counters.get(key).copied().unwrap_or_default() <= 1,
                    "{label}: repeated payment"
                );
                continue;
            }
            assert_eq!(
                flow.counters.get(key).copied().unwrap_or_default(),
                u64::from(expected),
                "Flow {label}: {key}"
            );
            if expected {
                assert!(
                    flow.buckets.iter().any(|b| b.counters.contains_key(key)
                        && (b.start_ns / 1_000_000).abs_diff(at) <= 10),
                    "Flow {label}: {key} near {at} ms"
                );
            }
        }
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (stock - exact.engine.model().stock_view(0).true_remaining as f64).abs() < 0.001,
            "{label}: stock {stock}"
        );
        assert!(
            (flow.engine.model().facts().late_captures
                - f64::from((!reconcile && !expiry) || cutoff))
            .abs()
                < 0.001,
            "{label}: unresolved capture"
        );
    }
}

#[test]
fn flow_paid_worker_replays_payment_across_restart() {
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let error = r#"requests_total{box="pay",outcome="error"}"#;
    let replay = r#"requests_total{box="pay",outcome="replay"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let restored = r#"reconciled_total{box="recon",kind="cancel"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    for (at_ms, reconcile, stored_failure, expiry, confirmation, stock) in [
        (900, false, false, false, Some(395), 99.0),
        (900, true, false, false, Some(350), 99.0),
        (180, false, false, false, None, 99.0),
        (280, false, false, false, None, 99.0),
        (280, true, false, false, Some(350), 99.0),
        (280, false, true, false, None, 99.0),
        (280, true, true, false, None, 100.0),
        (280, false, false, true, None, 100.0),
        (280, true, false, true, Some(350), 99.0),
    ] {
        let mut design = paid_restart_design(false, reconcile);
        common::set_box(&mut design, "pay", "/unknown_outcome_prob", json!(1.0));
        common::set_box(
            &mut design,
            "pay",
            "/error_prob",
            json!(if stored_failure { 1.0 } else { 0.0 }),
        );
        common::set_box(&mut design, "pay", "/timeout_ms", json!(150));
        common::set_box(
            &mut design,
            "worker",
            "/payment_retry",
            json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":80}}),
        );
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
        }
        let mut traffic = common::scenario(1, 100, 1);
        if expiry {
            traffic["payment_window_ms"] = json!(300);
        }
        traffic["faults"] =
            json!([{"at_ms":at_ms,"target":"queue_consumer","kind":{"kind":"restart"}}]);
        let mut req = common::request(design, traffic, "000000000000002a", 1250);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label = format!(
            "restart {at_ms}, reconcile {reconcile}, stored failure {stored_failure}, expiry {expiry}"
        );
        for (key, expected) in [
            (captured, (!stored_failure).then_some(240)),
            (error, stored_failure.then_some(240)),
            (replay, Some(if stored_failure { 320 } else { 370 })),
            (confirmed, confirmation),
            (restored, (stored_failure && reconcile).then_some(355)),
            (expired, (expiry && !reconcile).then_some(430)),
            (refunded, (expiry && !reconcile).then_some(430)),
        ] {
            let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .find(|b| b.counters.contains_key(key))
                    .map(|b| b.start_ns / 1_000_000)
            };
            assert_eq!(first(&exact.buckets), expected, "Exact {label}: {key}");
            assert_eq!(
                flow.counters.get(key).copied().unwrap_or_default(),
                u64::from(expected.is_some()),
                "Flow {label}: {key}"
            );
            if let Some(at) = expected {
                let seen = first(&flow.buckets);
                assert!(
                    seen.is_some_and(|seen| seen.abs_diff(at) <= 15),
                    "Flow {label}: {key} at {seen:?} ms"
                );
            }
        }
        let actual_stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (actual_stock - stock).abs() < 0.001,
            "{label}: stock {actual_stock}"
        );
        let facts = flow.engine.model().facts();
        let expected_unresolved = f64::from(confirmation.is_none() && !expiry && !stored_failure);
        assert!(
            (facts.late_captures - expected_unresolved).abs() < 0.001,
            "{label}: unresolved capture {}",
            facts.late_captures
        );
    }
}

#[test]
fn flow_rate_limited_payment_retry_keeps_original_worker_delivery() {
    let limited = r#"requests_total{box="pay",outcome="rate_limited"}"#;
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    for (restart_ms, backoff_ms, limited_at, captured_at, confirmed_at, stock) in [
        (2000, 80, &[175, 255][..], &[240][..], &[265][..], 99.0),
        (180, 80, &[175, 255], &[240], &[], 98.0),
        (270, 110, &[175, 285], &[240], &[265], 98.0),
        (2000, 1100, &[175], &[240, 1375], &[265, 1400], 98.0),
        (280, 1100, &[175], &[240, 1375], &[265], 98.0),
    ] {
        let mut design = paid_restart_design(false, false);
        common::set_box(&mut design, "pay", "/rate_limit_per_s", json!(1));
        common::set_box(
            &mut design,
            "worker",
            "/payment_retry",
            json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":backoff_ms}}),
        );
        let mut traffic = common::scenario(2, 100, 1);
        traffic["faults"] = json!([
            {"at_ms":restart_ms,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2400);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label = format!("restart {restart_ms}, backoff {backoff_ms}");
        for (key, expected) in [
            (limited, limited_at),
            (captured, captured_at),
            (confirmed, confirmed_at),
        ] {
            let times = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .filter(|b| b.counters.contains_key(key))
                    .map(|b| b.start_ns / 1_000_000)
                    .collect::<Vec<_>>()
            };
            assert_eq!(times(&exact.buckets), expected, "Exact {label}: {key}");
            assert_eq!(
                flow.counters.get(key).copied().unwrap_or_default(),
                expected.len() as u64,
                "Flow {label}: {key}"
            );
            let seen = times(&flow.buckets);
            assert!(
                seen.len() == expected.len()
                    && seen
                        .iter()
                        .zip(expected)
                        .all(|(seen, at)| seen.abs_diff(*at) <= 15),
                "Flow {label}: {key} at {seen:?} ms"
            );
        }
        let actual_stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (actual_stock - stock).abs() < 0.001,
            "{label}: stock {actual_stock}"
        );
        let late = flow.engine.model().facts().late_captures;
        let unresolved = (captured_at.len() - confirmed_at.len()) as f64;
        assert!(
            (late - unresolved).abs() < 0.001,
            "{label}: unresolved capture {late}"
        );
    }
}

#[test]
fn flow_rate_limited_payment_retry_respects_expiry_and_reconciliation() {
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let restored = r#"reconciled_total{box="recon",kind="cancel"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let reconciled_refund = r#"reconciled_total{box="recon",kind="refund"}"#;
    for (restart_ms, expiry, rec, refund_ms) in [
        (2000, true, false, 1375),
        (280, true, false, 1375),
        (280, false, true, 1525),
        (2000, false, true, 1525),
        (280, true, true, 1375),
    ] {
        let mut design = paid_restart_design(false, rec);
        common::set_box(&mut design, "pay", "/rate_limit_per_s", json!(1));
        common::set_box(
            &mut design,
            "worker",
            "/payment_retry",
            json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":1100}}),
        );
        let mut traffic = common::scenario(2, 100, 1);
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
            traffic["payment_window_ms"] = json!(300);
        }
        traffic["faults"] = json!([
            {"at_ms":restart_ms,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2400);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label = format!("restart {restart_ms}, expiry {expiry}, reconciliation {rec}");
        for (key, count, last) in [
            (captured, 2, Some(1375)),
            (confirmed, 1, Some(265)),
            (restored, u64::from(rec), rec.then_some(355)),
            (
                expired,
                u64::from(expiry && !rec),
                (expiry && !rec).then_some(430),
            ),
            (refunded, 1, Some(refund_ms)),
            (
                reconciled_refund,
                u64::from(rec && !expiry),
                (rec && !expiry).then_some(refund_ms),
            ),
        ] {
            let latest = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .rev()
                    .find(|b| b.counters.contains_key(key))
                    .map(|b| b.start_ns / 1_000_000)
            };
            assert_eq!(latest(&exact.buckets), last, "Exact {label}: {key}");
            assert_eq!(
                flow.counters.get(key).copied().unwrap_or_default(),
                count,
                "Flow {label}: {key}"
            );
            if let Some(at) = last {
                let seen = latest(&flow.buckets);
                assert!(
                    seen.is_some_and(|seen| seen.abs_diff(at) <= 15),
                    "Flow {label}: {key} at {seen:?} ms"
                );
            }
        }
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!((stock - 99.0).abs() < 0.001, "{label}: stock {stock}");
        let late = flow.engine.model().facts().late_captures;
        assert!(late.abs() < 0.001, "{label}: unresolved capture {late}");
    }
}

#[test]
fn flow_pending_worker_payments_settle_through_available_system_jobs() {
    let pending = r#"requests_total{box="pay",outcome="pending"}"#;
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let webhooks = r#"webhooks_total{box="pay"}"#;
    for (webhook, restart_ms, confirmation) in [
        (false, 1900, Some(565)),
        (false, 180, Some(565)),
        (false, 430, None),
        (false, 545, None),
        (true, 1900, Some(615)),
        (true, 180, Some(615)),
        (true, 550, None),
        (true, 595, None),
    ] {
        let mut design = paid_restart_design(false, false);
        common::set_box(
            &mut design,
            "pay",
            "/pending",
            json!({
                "kind":"on","prob":1.0,"settle":{"kind":"constant","ns":250_000_000},
                "settle_fail_prob":0.0,"status_check":{"first_after_ms":200,"interval_ms":100,
                    "max_checks":if webhook { 0 } else { 4 }}
            }),
        );
        if webhook {
            common::set_box(
                &mut design,
                "pay",
                "/webhooks",
                json!({
                    "kind":"on","delay":{"kind":"constant","ns":100_000_000},
                    "duplicate_prob":0.0,"late_auth_prob":0.0,"late_auth_delay":{"kind":"constant","ns":0}
                }),
            );
        }
        let mut traffic = common::scenario(1, 100, 1);
        traffic["faults"] = json!([
            {"at_ms":restart_ms,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2200);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label = format!("restart {restart_ms}, webhook {webhook}");
        let redeliveries = r#"redeliveries_total{box="q"}"#;
        assert_eq!(
            exact.counters.contains_key(redeliveries),
            flow.counters.contains_key(redeliveries),
            "{label}: only interrupted deliveries are redelivered"
        );
        for (metric, expected) in [
            (pending, Some(240)),
            (captured, Some(490)),
            (confirmed, confirmation),
            (webhooks, webhook.then_some(590)),
        ] {
            let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .find(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
            };
            assert_eq!(first(&exact.buckets), expected, "Exact {label}: {metric}");
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                u64::from(expected.is_some()),
                "Flow {label}: {metric}"
            );
            if let Some(at) = expected {
                let seen = first(&flow.buckets);
                assert!(
                    seen.is_some_and(|seen| seen.abs_diff(at) <= 15),
                    "Flow {label}: {metric} at {seen:?} ms"
                );
            }
        }
        let late = flow.engine.model().facts().late_captures;
        let unresolved = f64::from(confirmation.is_none());
        if matches!(restart_ms, 545 | 595) {
            // Flow can commit part of a cohort before the restart interrupts the remaining SQL.
            assert!(
                (0.25..=1.001).contains(&late),
                "{label}: unresolved capture {late}"
            );
        } else {
            assert!(
                (late - unresolved).abs() < 0.001,
                "{label}: unresolved capture {late}"
            );
        }
    }
}

#[test]
fn flow_pending_worker_outcomes_survive_replay_expiry_and_reconciliation() {
    let pay_failed = r#"requests_total{box="pay",outcome="failed"}"#;
    let replay = r#"requests_total{box="pay",outcome="replay"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let webhooks = r#"webhooks_total{box="pay"}"#;
    for (restart_ms, expiry, rec, failed, backoff, confirmation, stock) in [
        (180, true, false, false, None, None, 100.0),
        (180, true, true, false, None, None, 100.0),
        (550, false, true, false, None, Some(650), 99.0),
        (180, false, false, true, None, None, 100.0),
        (550, false, false, true, None, None, 99.0),
        (180, false, false, false, Some(100), Some(525), 99.0),
        (180, false, false, false, Some(450), Some(875), 99.0),
    ] {
        let mut design = paid_restart_design(false, rec);
        common::set_box(
            &mut design,
            "pay",
            "/pending",
            json!({
                "kind":"on","prob":1.0,"settle":{"kind":"constant","ns":250_000_000},
                "settle_fail_prob":f64::from(failed),"status_check":{"first_after_ms":200,"interval_ms":100,
                    "max_checks":if backoff.is_none() { 0 } else { 4 }}
            }),
        );
        if let Some(ms) = backoff {
            common::set_box(&mut design, "pay", "/timeout_ms", json!(60));
            common::set_box(
                &mut design,
                "worker",
                "/payment_retry",
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":ms}}),
            );
        } else {
            common::set_box(
                &mut design,
                "pay",
                "/webhooks",
                json!({
                    "kind":"on","delay":{"kind":"constant","ns":100_000_000},
                    "duplicate_prob":0.0,"late_auth_prob":0.0,"late_auth_delay":{"kind":"constant","ns":0}
                }),
            );
        }
        let mut traffic = common::scenario(1, 100, 1);
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
            traffic["payment_window_ms"] = json!(300);
        }
        traffic["faults"] = json!([
            {"at_ms":restart_ms,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2200);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label = format!(
            "restart {restart_ms}, expiry {expiry}, reconciliation {rec}, failed {failed}, backoff {backoff:?}"
        );
        for (metric, count, first_at) in [
            (pay_failed, u64::from(failed), failed.then_some(490)),
            (confirmed, u64::from(confirmation.is_some()), confirmation),
            (expired, u64::from(expiry), expiry.then_some(430)),
            (refunded, u64::from(expiry), expiry.then_some(490)),
            (
                replay,
                u64::from(backoff.is_some()),
                backoff.map(|ms| 200 + ms),
            ),
            (
                webhooks,
                if backoff.is_some() {
                    0
                } else {
                    1 + u64::from(expiry)
                },
                backoff.is_none().then_some(590),
            ),
        ] {
            let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                let mut observed = buckets
                    .iter()
                    .filter(|bucket| bucket.counters.contains_key(metric));
                let bucket = if metric == webhooks && expiry {
                    observed.next_back()
                } else {
                    observed.next()
                };
                bucket.map(|bucket| bucket.start_ns / 1_000_000)
            };
            assert_eq!(first(&exact.buckets), first_at, "Exact {label}: {metric}");
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                count,
                "Flow {label}: {metric}"
            );
            if let Some(at) = first_at {
                let seen = first(&flow.buckets);
                assert!(
                    seen.is_some_and(|seen| seen.abs_diff(at) <= 15),
                    "Flow {label}: {metric} at {seen:?} ms"
                );
            }
        }
        let actual = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!((actual - stock).abs() < 0.001, "{label}: stock {actual}");
        assert!(
            flow.engine.model().facts().late_captures.abs() < 0.001,
            "{label}: unresolved capture"
        );
    }
}

#[test]
fn flow_pending_worker_timeout_refunds_when_webhook_reaches_worker() {
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let webhooks = r#"webhooks_total{box="pay"}"#;
    for (restart_ms, refund, confirmation, stock) in [
        (1900, true, false, 100.0),
        (550, false, false, 100.0),
        (155, false, true, 99.0),
    ] {
        let mut design = paid_restart_design(false, false);
        common::set_box(&mut design, "pay", "/timeout_ms", json!(60));
        common::set_box(
            &mut design,
            "pay",
            "/pending",
            json!({
                "kind":"on","prob":1.0,"settle":{"kind":"constant","ns":250_000_000},
                "settle_fail_prob":0.0,"status_check":{"first_after_ms":200,"interval_ms":100,"max_checks":0}
            }),
        );
        common::set_box(
            &mut design,
            "pay",
            "/webhooks",
            json!({
                "kind":"on","delay":{"kind":"constant","ns":100_000_000},
                "duplicate_prob":0.0,"late_auth_prob":0.0,"late_auth_delay":{"kind":"constant","ns":0}
            }),
        );
        let mut traffic = common::scenario(1, 100, 1);
        traffic["faults"] = json!([
            {"at_ms":restart_ms,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2200);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for (metric, count) in [
            (refunded, u64::from(refund)),
            (confirmed, u64::from(confirmation)),
            (webhooks, 1 + u64::from(refund)),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or_default(),
                count,
                "Exact restart {restart_ms}: {metric}"
            );
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                count,
                "Flow restart {restart_ms}: {metric}"
            );
        }
        let actual = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (actual - stock).abs() < 0.001,
            "restart {restart_ms}: stock {actual}"
        );
        let late = f64::from(!refund && !confirmation);
        assert!(
            (flow.engine.model().facts().late_captures - late).abs() < 0.001,
            "restart {restart_ms}: unresolved capture"
        );
    }
}

#[test]
fn flow_delayed_worker_capture_preserves_authorization_across_restart() {
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let replay = r#"requests_total{box="pay",outcome="replay"}"#;
    for (restart, delay, void_ms, expiry, capture_at, confirm_at, expired_at, mismatch) in [
        (1900, 200, 1000, false, Some(440), Some(265), None, 0.0),
        (180, 200, 1000, false, Some(440), None, None, 1.0),
        (250, 200, 1000, false, Some(440), None, None, 1.0),
        (248, 5, 1000, false, Some(245), None, None, 1.0),
        (280, 200, 1000, false, Some(570), None, None, 1.0),
        (1900, 200, 140, false, None, Some(265), None, 1.0),
        (180, 200, 140, false, None, None, None, 0.0),
        (180, 200, 1000, true, Some(440), None, Some(430), 0.0),
        (250, 200, 1000, true, Some(440), None, None, 1.0),
        (1900, 200, 1000, true, Some(440), Some(265), None, 0.0),
    ] {
        let mut design = paid_restart_design(false, false);
        common::set_box(
            &mut design,
            "pay",
            "/capture",
            json!({
                "kind":"delayed","after_ms":delay,"auto_void_ms":void_ms
            }),
        );
        if restart == 280 {
            common::set_box(&mut design, "pay", "/unknown_outcome_prob", json!(1.0));
            common::set_box(&mut design, "pay", "/timeout_ms", json!(150));
            common::set_box(
                &mut design,
                "worker",
                "/payment_retry",
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":80}}),
            );
        }
        let mut traffic = common::scenario(1, 100, 1);
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
            traffic["payment_window_ms"] = json!(300);
        }
        traffic["faults"] = json!([
            {"at_ms":restart,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2200);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label = format!("restart {restart}, delay {delay}, void {void_ms}, expiry {expiry}");
        for (metric, expected) in [
            (captured, capture_at),
            (confirmed, confirm_at),
            (expired, expired_at),
            (refunded, expired_at.and(capture_at)),
            (replay, (restart == 280).then_some(370)),
        ] {
            let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .find(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
            };
            assert_eq!(first(&exact.buckets), expected, "Exact {label}: {metric}");
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                u64::from(expected.is_some()),
                "Flow {label}: {metric}"
            );
            if let Some(at) = expected {
                let seen = first(&flow.buckets);
                assert!(
                    seen.is_some_and(|seen| seen.abs_diff(at) <= 15),
                    "Flow {label}: {metric} at {seen:?} ms"
                );
            }
        }
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (stock - if expired_at.is_some() { 100.0 } else { 99.0 }).abs() < 0.001,
            "{label}: stock {stock}"
        );
        let observed = flow.engine.model().facts().late_captures;
        if matches!(restart, 248 | 250) {
            // The worker fault can split a Flow cohort across committed and interrupted SQL.
            assert!(
                (0.25..=1.001).contains(&observed),
                "{label}: mismatch {observed}"
            );
        } else {
            assert!(
                (observed - mismatch).abs() < 0.001,
                "{label}: mismatch {observed}"
            );
        }
    }
}

#[test]
fn flow_reconciler_claims_a_delayed_worker_authorization_before_capture() {
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let reconciled = r#"reconciled_total{box="recon",kind="confirm"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let replay = r#"requests_total{box="pay",outcome="replay"}"#;
    for (restart, expiry, unknown, confirmation, rec_confirmation) in [
        (180, false, false, Some(350), Some(350)),
        (250, false, false, None, None),
        (180, true, false, Some(350), Some(350)),
        (1900, true, false, Some(265), None),
        (180, false, true, Some(350), Some(350)),
        (280, false, true, Some(350), Some(350)),
    ] {
        let mut design = paid_restart_design(false, true);
        common::set_box(
            &mut design,
            "pay",
            "/capture",
            json!({
                "kind":"delayed","after_ms":if unknown && restart != 280 {700} else {200},"auto_void_ms":1000
            }),
        );
        if unknown {
            common::set_box(&mut design, "pay", "/unknown_outcome_prob", json!(1.0));
            if restart == 280 {
                common::set_box(&mut design, "pay", "/timeout_ms", json!(150));
                common::set_box(
                    &mut design,
                    "worker",
                    "/payment_retry",
                    json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":80}}),
                );
            }
        }
        let mut traffic = common::scenario(1, 100, 1);
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
            traffic["payment_window_ms"] = json!(300);
        }
        traffic["faults"] = json!([
            {"at_ms":restart,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2400);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label = format!("restart {restart}, expiry {expiry}, lost reply {unknown}");
        for (metric, expected) in [
            (
                captured,
                if restart == 280 {
                    Some(570)
                } else {
                    (!unknown).then_some(440)
                },
            ),
            (confirmed, confirmation),
            (reconciled, rec_confirmation),
            (replay, (restart == 280).then_some(370)),
            (expired, None),
            (refunded, None),
        ] {
            let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .find(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
            };
            assert_eq!(first(&exact.buckets), expected, "Exact {label}: {metric}");
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                u64::from(expected.is_some()),
                "Flow {label}: {metric}"
            );
            if let Some(at) = expected {
                let seen = first(&flow.buckets);
                assert!(
                    seen.is_some_and(|seen| seen.abs_diff(at) <= 15),
                    "Flow {label}: {metric} at {seen:?} ms"
                );
            }
        }
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!((stock - 99.0).abs() < 0.001, "{label}: stock {stock}");
        let observed = flow.engine.model().facts().late_captures;
        if restart == 250 {
            assert!(
                (0.25..=1.001).contains(&observed),
                "{label}: mismatch {observed}"
            );
        } else {
            assert!(
                (observed - f64::from(unknown && restart != 280)).abs() < 0.001,
                "{label}: mismatch {observed}"
            );
        }
    }
}

#[test]
fn flow_worker_late_authorization_webhooks_respect_order_state() {
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    let recon_refund = r#"reconciled_total{box="recon",kind="refund"}"#;
    let webhooks = r#"webhooks_total{box="pay"}"#;
    for (restart, expiry, rec, pending, confirm_at, refund_at, hooks, stock) in [
        (2000, false, false, false, None, Some(540), 3, 100.0),
        (180, false, false, false, Some(565), None, 2, 99.0),
        (250, false, false, false, None, Some(540), 3, 99.0),
        (480, false, false, false, None, None, 2, 100.0),
        (180, true, false, false, None, Some(440), 3, 100.0),
        (480, true, false, false, None, Some(440), 3, 100.0),
        (180, false, true, false, None, Some(540), 3, 100.0),
        (480, false, true, false, None, Some(625), 3, 100.0),
        (180, false, false, true, None, Some(790), 3, 100.0),
        (540, false, false, true, Some(815), None, 2, 99.0),
    ] {
        let mut design = paid_restart_design(false, rec);
        common::set_box(&mut design, "pay", "/fail_prob", json!(f64::from(!pending)));
        common::set_box(
            &mut design,
            "pay",
            "/webhooks",
            json!({
                "kind":"on","delay":{"kind":"constant","ns":100_000_000},"duplicate_prob":0.0,
                "late_auth_prob":1.0,"late_auth_delay":{"kind":"constant","ns":200_000_000}
            }),
        );
        if pending {
            common::set_box(
                &mut design,
                "pay",
                "/pending",
                json!({
                    "kind":"on","prob":1.0,"settle":{"kind":"constant","ns":250_000_000},
                    "settle_fail_prob":1.0,"status_check":{"first_after_ms":200,"interval_ms":100,"max_checks":0}
                }),
            );
        }
        let mut traffic = common::scenario(1, 100, 1);
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
            traffic["payment_window_ms"] = json!(300);
        }
        traffic["faults"] = json!([
            {"at_ms":restart,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2400);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let label =
            format!("restart {restart}, expiry {expiry}, reconciliation {rec}, pending {pending}");
        for (metric, expected) in [
            (captured, Some(if pending { 690 } else { 440 })),
            (confirmed, confirm_at),
            (refunded, refund_at),
            (expired, (expiry && restart == 180).then_some(430)),
            (recon_refund, (rec && restart == 480).then_some(625)),
        ] {
            let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                buckets
                    .iter()
                    .find(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
            };
            assert_eq!(first(&exact.buckets), expected, "Exact {label}: {metric}");
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                u64::from(expected.is_some()),
                "Flow {label}: {metric}"
            );
            if let Some(at) = expected {
                let seen = first(&flow.buckets);
                assert!(
                    seen.is_some_and(|seen| seen.abs_diff(at) <= 15),
                    "Flow {label}: {metric} at {seen:?} ms"
                );
            }
        }
        assert_eq!(
            flow.counters.get(webhooks),
            Some(&hooks),
            "Flow {label}: webhooks"
        );
        let actual_stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        if restart == 250 {
            // The restart can fall between fractional restore commits in Flow.
            assert!(
                (99.0 - 1e-9..100.0).contains(&actual_stock),
                "{label}: stock {actual_stock}"
            );
        } else {
            assert!(
                (actual_stock - stock).abs() < 0.001,
                "{label}: stock {actual_stock}"
            );
        }
        let unresolved = f64::from(refund_at.is_none() && confirm_at.is_none());
        let late = flow.engine.model().facts().late_captures;
        assert!(
            (late - unresolved).abs() < 0.001,
            "{label}: unresolved capture {late}"
        );
    }
}

#[test]
fn flow_declined_webhook_can_start_restore_after_the_late_capture() {
    let confirmed = r#"orders_confirmed_total{sku="sku-0"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    let webhooks = r#"webhooks_total{box="pay"}"#;
    for (late_ms, expiry) in [(0, false), (20, false), (20, true)] {
        let mut design = paid_restart_design(false, false);
        common::set_box(&mut design, "pay", "/fail_prob", json!(1.0));
        common::set_box(&mut design, "worker", "/restart_ms", json!(50));
        common::set_box(
            &mut design,
            "pay",
            "/webhooks",
            json!({
                "kind":"on","delay":{"kind":"constant","ns":100_000_000},"duplicate_prob":0.0,
                "late_auth_prob":1.0,"late_auth_delay":{"kind":"constant","ns":late_ms * 1_000_000}
            }),
        );
        let mut traffic = common::scenario(1, 100, 1);
        if expiry {
            push_box(
                &mut design,
                json!({"id":"expiry","kind":"reservation_expiry","interval_ms":100,"batch":100}),
            );
            push_link(&mut design, "expiry", "db", "order_store");
            push_link(&mut design, "expiry", "db", "stock_store");
            traffic["payment_window_ms"] = json!(300);
        }
        traffic["faults"] = json!([
            {"at_ms":180,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        let mut req = common::request(design, traffic, "000000000000002a", 2400);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for (metric, expected) in [(confirmed, 0), (refunded, 1), (webhooks, 3)] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or_default(),
                expected
            );
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                expected,
                "late {late_ms}, expiry {expiry}: {metric}"
            );
        }
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!((stock - 100.0).abs() < 0.001);
        assert!(flow.engine.model().facts().late_captures.abs() < 0.001);
    }
}

#[test]
fn flow_reconciler_refunds_late_capture_only_after_restore_commits() {
    let refund = r#"requests_total{box="pay",outcome="refunded"}"#;
    let reconciled = r#"reconciled_total{box="recon",kind="refund"}"#;
    for (restart, downtime, sql_restart, refund_count, rec_count, stock) in [
        (350, 400, None, 0, 0, 99.0),
        (470, 400, None, 1, 1, 100.0),
        (350, 100, None, 1, 0, 99.0),
        (180, 500, None, 1, 1, 100.0),
        (180, 500, Some(340), 0, 0, 99.0),
    ] {
        let mut design = paid_restart_design(false, true);
        common::set_box(
            &mut design,
            "db",
            "/commit_time",
            json!({"kind":"constant","ns":if restart == 180 {20_000_000} else {100_000_000}}),
        );
        common::set_box(&mut design, "pay", "/fail_prob", json!(1.0));
        common::set_box(&mut design, "worker", "/restart_ms", json!(downtime));
        common::set_box(
            &mut design,
            "pay",
            "/webhooks",
            json!({
                "kind":"on","delay":{"kind":"constant","ns":100_000_000},"duplicate_prob":0.0,
                "late_auth_prob":1.0,"late_auth_delay":{"kind":"constant","ns":200_000_000}
            }),
        );
        let mut traffic = common::scenario(1, 100, 1);
        traffic["faults"] = json!([
            {"at_ms":restart,"target":"queue_consumer","kind":{"kind":"restart"}}
        ]);
        if let Some(at_ms) = sql_restart {
            traffic["faults"].as_array_mut().unwrap().push(json!({
                "at_ms":at_ms,"target":"order_store","kind":{"kind":"restart"}
            }));
        }
        let mut req = common::request(design, traffic, "000000000000002a", 2400);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for (metric, expected) in [(refund, refund_count), (reconciled, rec_count)] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or_default(),
                expected,
                "Exact restart {restart}, downtime {downtime}: {metric}"
            );
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                expected,
                "Flow restart {restart}, downtime {downtime}: {metric}"
            );
        }
        let actual = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert_eq!(
            exact.engine.model().stock_view(0).true_remaining,
            stock as i64
        );
        let late = flow.engine.model().facts().late_captures;
        if stock == 99.0 {
            // A restart can split the Flow cohorts. Only the restored share can be reconciled.
            assert!(
                (99.0 - 1e-9..100.0).contains(&actual),
                "restart {restart}, downtime {downtime}: stock {actual}"
            );
            let unresolved = if refund_count == 0 {
                100.0 - actual
            } else {
                0.0
            };
            assert!(
                (late - unresolved).abs() < 0.001,
                "restart {restart}, downtime {downtime}: unresolved {late}"
            );
        } else {
            assert!((actual - 100.0).abs() < 0.001 && late.abs() < 0.001);
        }
    }
}

#[test]
fn flow_queue_consumer_restart_redelivers_unfinished_work() {
    let d = common::design(
        vec![
            common::buyers(),
            common::checkout_box("checkout"),
            common::pg_box("db", json!({"kind":"conditional_update"}), "read_committed"),
            json!({"id":"relay", "kind":"outbox_relay", "mode":{"kind":"polling", "interval_ms":10, "batch":100},
                "crash_prob":0.0, "restart_ms":100}),
            json!({"id":"q", "kind":"queue_stream",
                "broker":{"kind":"rabbitmq", "prefetch":4, "delivery_limit":20, "dead_letter":true, "memory_alarm_msgs":1000},
                "publish_time":{"kind":"constant", "ns":1_000_000}, "deliver_time":{"kind":"constant", "ns":1_000_000}}),
            json!({"id":"worker", "kind":"worker", "replicas":1, "concurrency":4, "pool_size":4,
                "process_time":{"kind":"constant", "ns":400_000_000}, "db_timeout_ms":5000,
                "retry":{"max_attempts":1, "backoff":{"kind":"none"}}, "idempotent":true, "crash_prob":0.0,
                "restart_ms":1000, "poison_prob":0.0}),
        ],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "db", "stock_store"),
            ("relay", "db", "outbox_source"),
            ("relay", "q", "queue_producer"),
            ("worker", "q", "queue_consumer"),
            ("worker", "db", "order_store"),
        ],
    );
    let mut s = common::scenario(30, 100, 100);
    s["faults"] = json!([{"at_ms": 200, "target": "queue_consumer", "kind": {"kind": "restart"}}]);
    let crashes = r#"crashes_total{box="worker"}"#;
    let redeliveries = r#"redeliveries_total{box="q"}"#;
    let rebalances = r#"rebalances_total{box="q"}"#;
    let processed = r#"requests_total{box="worker",outcome="ok"}"#;
    for (broker, no_redelivery_before_ms, should_redeliver, expected_rebalances) in [
        (d["boxes"][4]["broker"].clone(), 0, true, 0),
        (common::nats(2_000, 20, 4), 2_000, true, 0),
        (common::sqs(2_000, 20, true), 2_000, true, 0),
        (common::streams(2_000, 100), 2_000, true, 0),
        (
            common::kafka(4, "order", "consumer", "after_process", "group"),
            1_500,
            true,
            2,
        ),
        (
            common::kafka(4, "order", "consumer", "before_process", "group"),
            1_500,
            false,
            2,
        ),
        (
            common::kafka(4, "order", "consumer", "after_process", "share"),
            30_000,
            true,
            0,
        ),
    ] {
        let mut design = d.clone();
        design["boxes"][4]["broker"] = broker.clone();
        let duration_ms = (no_redelivery_before_ms + 4_000).max(10_000);
        let mut req = common::request(design, s.clone(), "000000000000002a", duration_ms);
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for counters in [&exact.counters, &flow.counters] {
            assert_eq!(counters[crashes], 1, "{broker}");
            assert_eq!(
                counters.get(rebalances).copied().unwrap_or(0),
                expected_rebalances,
                "{broker}"
            );
            assert_eq!(
                counters.get(redeliveries).copied().unwrap_or(0) > 0,
                should_redeliver,
                "{broker}"
            );
        }
        for buckets in [&exact.buckets, &flow.buckets] {
            assert!(
                buckets
                    .iter()
                    .filter(|b| b.end_ns <= no_redelivery_before_ms * 1_000_000)
                    .all(|b| !b.counters.contains_key(redeliveries)),
                "{broker} redelivered before its lease or rebalance allowed it"
            );
            assert!(
                buckets
                    .iter()
                    .filter(|b| b.start_ns >= 200_000_000 && b.end_ns <= 1_200_000_000)
                    .all(|b| !b.counters.contains_key(processed)),
                "{broker} processed while its worker was down"
            );
            assert!(
                buckets
                    .iter()
                    .filter(|b| b.start_ns >= 1_200_000_000)
                    .any(|b| b.counters.contains_key(processed)),
                "{broker} did not resume processing"
            );
        }
    }
}

#[test]
fn payment_down_restores_stock() {
    let d = preset("04-conditional-update");
    let r_no = go(d.clone(), scenario_file("alibaba-2012-mini"), 60_000);
    let s = fault_scenario(vec![json!({
        "at_ms": 500,
        "target": "payment_provider",
        "kind": {"kind": "down", "duration_ms": 1000}
    })]);
    let r = go(d, s, 60_000);
    assert!(
        counter(&r, r#"requests_total{box="pay",outcome="failed"}"#)
            > counter(&r_no, r#"requests_total{box="pay",outcome="failed"}"#)
    );
    assert_eq!(check(&r, CheckId::Oversold), CheckStatus::Pass);
    assert_eq!(check(&r, CheckId::Undersold), CheckStatus::Pass);
    assert_eq!(check(&r, CheckId::PaymentOrderMatch), CheckStatus::Pass);
}

#[test]
fn payment_kill_loses_in_flight_replies() {
    let d = preset("04-conditional-update");
    let s = fault_scenario(vec![json!({
        "at_ms": 1000,
        "target": "payment_provider",
        "kind": {"kind": "kill", "duration_ms": 1000}
    })]);
    let r = go(d, s, 60_000);
    assert!(counter(&r, r#"requests_total{box="pay",outcome="timeout"}"#) > 0);
}

#[test]
fn flow_payment_outages_distinguish_lost_replies_from_rejected_calls() {
    let mut design = preset("04-conditional-update");
    let provider = design["boxes"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|b| b["id"] == "pay")
        .unwrap();
    provider["latency"] = json!({"kind": "constant", "ns": 350_000_000});
    provider["fail_prob"] = json!(0.0);
    for (kind, duration, expected_fail, expected_cap) in [
        ("down", Some(600), 4, 4),
        ("kill", Some(600), 4, 4),
        ("restart", Some(600), 4, 4),
        ("restart", None, 0, 8),
    ] {
        let mut s = common::scenario(12, 100, 1);
        s["skus"][0]["per_user_limit"] = json!(1);
        s["buyers"]["arrival"] =
            json!({"kind": "waves", "count": 3, "window_ms": 1, "gap_ms": 499});
        let mut spec = json!({"kind": kind});
        if let Some(ms) = duration {
            spec["duration_ms"] = json!(ms);
        }
        s["faults"] = json!([{"at_ms": 200, "target": "payment_provider", "kind": spec}]);
        let mut req = common::request(design.clone(), s, "000000000000002a", 4000);
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for (outcome, expected) in [
            ("timeout", 4),
            ("failed", expected_fail),
            ("captured", expected_cap),
        ] {
            let key = format!(r#"requests_total{{box="pay",outcome="{outcome}"}}"#);
            assert_eq!(
                exact.counters.get(&key).copied().unwrap_or(0),
                expected,
                "{kind} {outcome}"
            );
            let estimated = flow.counters.get(&key).copied().unwrap_or(0);
            assert!(
                estimated.abs_diff(expected) <= 1,
                "{kind} {outcome}: {estimated} vs {expected}"
            );
        }
    }
}

#[test]
fn flow_status_aware_payment_outages_follow_provider_and_retry_state() {
    let mut design = common::with_pay(
        common::tiny(json!({"kind":"conditional_update"}), "read_committed"),
        150_000_000,
        0.0,
        400,
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(
        &mut design,
        "pay",
        "/capture",
        json!({
            "kind":"delayed", "after_ms":20, "auto_void_ms":2000
        }),
    );
    let mut traffic = common::scenario(12, 100, 1);
    traffic["buyers"]["arrival"] = json!({"kind":"waves", "count":3, "window_ms":1, "gap_ms":149});
    traffic["faults"] = json!([{
        "at_ms":50, "target":"payment_provider", "kind":{"kind":"kill", "duration_ms":200}
    }]);
    for (attempts, timeouts) in [(1, 4), (2, 8)] {
        common::set_box(
            &mut design,
            "checkout",
            "/payment_retry",
            json!({
                "max_attempts":attempts, "backoff": if attempts == 1 { json!({"kind":"none"}) }
                    else { json!({"kind":"fixed", "ms":50}) }
            }),
        );
        let mut req = common::request(design.clone(), traffic.clone(), "000000000000002a", 2_000);
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for (outcome, expected) in [("captured", 4), ("failed", 4), ("timeout", timeouts)] {
            let key = format!(r#"requests_total{{box="pay",outcome="{outcome}"}}"#);
            assert_eq!(exact.counters[&key], expected, "{attempts} {outcome}");
            assert!(
                flow.counters[&key].abs_diff(expected) <= 1,
                "{attempts} {outcome}: {}",
                flow.counters[&key]
            );
        }
    }
}

#[test]
fn payment_retry_does_not_hide_an_interruption_of_a_late_provider_call() {
    let mut design = common::with_pay(
        common::tiny(json!({"kind":"conditional_update"}), "read_committed"),
        700_000_000,
        0.0,
        400,
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(
        &mut design,
        "checkout",
        "/payment_retry",
        json!({
            "max_attempts":2, "backoff":{"kind":"fixed", "ms":50}
        }),
    );
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    let timed_out = r#"requests_total{box="pay",outcome="timeout"}"#;
    for interrupted in [false, true] {
        let mut traffic = common::scenario(4, 100, 1);
        if interrupted {
            traffic["faults"] = json!([{
                "at_ms":200, "target":"payment_provider", "kind":{"kind":"restart"}
            }]);
        }
        let mut req = common::request(design.clone(), traffic, "000000000000002a", 2_000);
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let expected = if interrupted { 0 } else { 4 };
        assert_eq!(exact.counters.get(captured).copied().unwrap_or(0), expected);
        let estimated = flow.counters.get(captured).copied().unwrap_or(0);
        if interrupted {
            assert_eq!(estimated, 0);
        } else {
            assert!(estimated.abs_diff(expected) <= 1);
        }
        assert_eq!(exact.counters[timed_out], 4);
        assert!(flow.counters[timed_out].abs_diff(4) <= 1);
    }
}

#[test]
fn flow_status_aware_payment_outage_releases_pending_stock_through_expiry() {
    let mut design = common::ttl_design(true);
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(&mut design, "expiry", "/interval_ms", json!(20));
    common::set_box(
        &mut design,
        "pay",
        "/latency",
        json!({"kind":"constant", "ns":150_000_000}),
    );
    common::set_box(
        &mut design,
        "checkout",
        "/payment_retry",
        json!({
            "max_attempts":2, "backoff":{"kind":"fixed", "ms":50}
        }),
    );
    let mut traffic = common::scenario(4, 100, 1);
    traffic["payment_window_ms"] = json!(300);
    traffic["faults"] = json!([{
        "at_ms":50, "target":"payment_provider", "kind":{"kind":"restart"}
    }]);
    let mut req = common::request(design, traffic, "000000000000002a", 2_000);
    req.options.bucket_ms = 10;
    let exact = common::run(&req);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    for label in [
        r#"requests_total{box="pay",outcome="timeout"}"#,
        r#"requests_total{box="buyers",outcome="pending"}"#,
        r#"expired_total{box="expiry"}"#,
    ] {
        assert_eq!(exact.counters[label], 4, "Exact {label}");
        assert!(flow.counters[label].abs_diff(4) <= 1, "Flow {label}");
    }
    let captured = r#"requests_total{box="pay",outcome="captured"}"#;
    assert_eq!(exact.counters.get(captured).copied().unwrap_or(0), 0);
    assert_eq!(flow.counters.get(captured).copied().unwrap_or(0), 0);
    for buckets in [&flow.buckets, &exact.buckets] {
        let expiry_before_retry = buckets
            .iter()
            .filter(|b| b.end_ns <= 340_000_000)
            .map(|b| {
                b.counters
                    .get(r#"expired_total{box="expiry"}"#)
                    .copied()
                    .unwrap_or(0)
            })
            .sum::<u64>();
        assert!(expiry_before_retry >= 3);
    }
}

#[test]
fn flow_expiry_commits_only_completed_sql_sweeps() {
    let expired = r#"expired_total{box="expiry"}"#;
    let stock = r#"stock_true{sku="sku-0"}"#;
    for (commit_ms, fault, exact_first_ms) in [
        (
            4,
            json!({"at_ms":250,"target":"stock_store","kind":{"kind":"pause","duration_ms":120}}),
            410,
        ),
        (
            20,
            json!({"at_ms":380,"target":"stock_store","kind":{"kind":"restart"}}),
            430,
        ),
    ] {
        let mut design = common::ttl_design(true);
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        common::set_box(&mut design, "expiry", "/interval_ms", json!(40));
        common::set_box(
            &mut design,
            "pg",
            "/stmt_time",
            json!({"kind":"constant","ns":5_000_000}),
        );
        common::set_box(
            &mut design,
            "pg",
            "/commit_time",
            json!({"kind":"constant","ns":commit_ms * 1_000_000}),
        );
        let mut traffic = common::scenario(4, 100, 1);
        traffic["payment_window_ms"] = json!(300);
        traffic["faults"] = json!([fault]);
        let mut req = common::request(design, traffic, "000000000000002a", 750);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        assert_eq!(counter(&exact, expired), 4);
        assert_eq!(
            exact
                .buckets
                .iter()
                .find(|b| b.counters.contains_key(expired))
                .unwrap()
                .start_ns,
            exact_first_ms * 1_000_000
        );
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let first_ms = flow
            .buckets
            .iter()
            .find(|b| b.counters.contains_key(expired))
            .unwrap()
            .start_ns
            / 1_000_000;
        assert!(
            first_ms.abs_diff(exact_first_ms) <= 10,
            "{fault}: Flow first expiry at {first_ms} ms"
        );
        assert!((flow.buckets.last().unwrap().gauges[stock] - 100.0).abs() < 0.001);
    }
}

#[test]
fn flow_reconciler_commits_only_completed_sql_scans_and_restores() {
    let cases = [
        (false, 190, true, 335, 1),
        (false, 210, false, 425, 1),
        (true, 190, true, 365, 4),
        (true, 210, false, 455, 4),
        (true, 240, false, 270, 3),
    ];
    for (outbox, at_ms, pause, first_ms, repaired) in cases {
        let (mut design, store, buyers, metric) = if outbox {
            (
                common::outbox_design(
                    json!({"kind":"cdc","lag":{"kind":"constant","ns":650_000_000}}),
                    0.0,
                ),
                "db",
                4,
                r#"reconciled_total{box="recon",kind="cancel"}"#,
            )
        } else {
            (
                common::with_pay(
                    common::tiny(json!({"kind":"conditional_update"}), "read_committed"),
                    100_000_000,
                    0.0,
                    50,
                ),
                "pg",
                1,
                r#"reconciled_total{box="recon",kind="refund"}"#,
            )
        };
        common::set_box(
            &mut design,
            store,
            "/stmt_time",
            json!({"kind":"constant","ns":5_000_000}),
        );
        common::set_box(
            &mut design,
            store,
            "/commit_time",
            json!({"kind":"constant","ns":20_000_000}),
        );
        push_box(
            &mut design,
            json!({"id":"recon","kind":"reconciler","interval_ms":200,"repair_stock":false,"repair_payments":true,"settle_after_ms":100}),
        );
        push_link(&mut design, "recon", store, "order_store");
        push_link(&mut design, "recon", "pay", "payment_provider");
        let mut traffic = common::scenario(buyers, 100, 1);
        let kind = if pause {
            json!({"kind":"pause","duration_ms":120})
        } else {
            json!({"kind":"restart"})
        };
        traffic["faults"] = json!([{"at_ms":at_ms,"target":"stock_store","kind":kind}]);
        let mut req = common::request(design, traffic, "000000000000002a", 750);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        assert_eq!(counter(&exact, metric), repaired);
        assert_eq!(
            exact
                .buckets
                .iter()
                .find(|b| b.counters.contains_key(metric))
                .unwrap()
                .start_ns,
            first_ms * 1_000_000
        );
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let repair_buckets: Vec<_> = flow
            .buckets
            .iter()
            .filter_map(|b| {
                b.counters
                    .get(metric)
                    .map(|count| (b.start_ns / 1_000_000, *count))
            })
            .collect();
        assert_eq!(
            repair_buckets.iter().map(|&(_, count)| count).sum::<u64>(),
            repaired,
            "outbox {outbox}, fault at {at_ms}: {repair_buckets:?}"
        );
        assert!(
            repair_buckets[0].0.abs_diff(first_ms) <= 10,
            "outbox {outbox}, fault at {at_ms}: {repair_buckets:?}"
        );
        assert!(
            repair_buckets
                .windows(2)
                .all(|pair| (pair[1].0 - pair[0].0).abs_diff(30) <= 5),
            "outbox {outbox}, fault at {at_ms}: {repair_buckets:?}"
        );
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        let expected = exact.engine.model().stock_view(0).true_remaining as f64;
        assert!(
            (stock - expected).abs() < 0.001,
            "outbox {outbox}, fault at {at_ms}: stock {stock}"
        );
        if outbox {
            assert!(
                !flow
                    .counters
                    .contains_key(r#"requests_total{box="pay",outcome="captured"}"#)
            );
        } else {
            assert_eq!(
                flow.counters[r#"requests_total{box="pay",outcome="refunded"}"#],
                1
            );
        }
    }
}

fn reconciliation_expiry_design(latency_ms: u64, worker: bool) -> Value {
    let (mut design, store) = if worker {
        let mut design = common::outbox_design(
            json!({"kind":"cdc","lag":{"kind":"constant","ns":1_000_000}}),
            0.0,
        );
        common::set_box(&mut design, "pay", "/fail_prob", json!(0.0));
        push_box(
            &mut design,
            json!({"id":"expiry","kind":"reservation_expiry","interval_ms":1000,"batch":100}),
        );
        push_link(&mut design, "expiry", "db", "order_store");
        push_link(&mut design, "expiry", "db", "stock_store");
        (design, "db")
    } else {
        (common::ttl_design(true), "pg")
    };
    common::set_box(
        &mut design,
        "pay",
        "/latency",
        json!({"kind":"constant","ns":latency_ms * 1_000_000}),
    );
    common::set_box(&mut design, "pay", "/timeout_ms", json!(50));
    common::set_box(
        &mut design,
        store,
        "/stmt_time",
        json!({"kind":"constant","ns":5_000_000}),
    );
    common::set_box(
        &mut design,
        store,
        "/commit_time",
        json!({"kind":"constant","ns":20_000_000}),
    );
    push_box(
        &mut design,
        json!({"id":"recon","kind":"reconciler","interval_ms":200,"repair_stock":false,"repair_payments":true,"settle_after_ms":100}),
    );
    push_link(&mut design, "recon", store, "order_store");
    push_link(&mut design, "recon", "pay", "payment_provider");
    design
}

#[test]
fn flow_reconciliation_claims_captured_orders_before_expiry() {
    let metric = r#"reconciled_total{box="recon",kind="confirm"}"#;
    let cases = [
        (false, 1, 190, true, 360, 1),
        (false, 1, 210, false, 450, 1),
        (false, 1, 240, false, 0, 0),
        (false, 4, 240, false, 265, 3),
        (true, 1, 210, false, 450, 1),
    ];
    for (worker, buyers, at_ms, pause, first_ms, confirms) in cases {
        let mut traffic = common::scenario(buyers, 100, 1);
        traffic["payment_window_ms"] = json!(300);
        let kind = if pause {
            json!({"kind":"pause","duration_ms":120})
        } else {
            json!({"kind":"restart"})
        };
        traffic["faults"] = json!([{"at_ms":at_ms,"target":"stock_store","kind":kind}]);
        let mut req = common::request(
            reconciliation_expiry_design(100, worker),
            traffic,
            "000000000000002a",
            1250,
        );
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        assert_eq!(counter(&exact, metric), confirms);
        let exact_first = exact
            .buckets
            .iter()
            .find(|b| b.counters.contains_key(metric))
            .map_or(0, |b| b.start_ns / 1_000_000);
        assert_eq!(exact_first, first_ms);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        let displayed = flow.counters.get(metric).copied().unwrap_or_default();
        assert!(
            displayed <= confirms && displayed.abs_diff(confirms) <= u64::from(buyers > 1),
            "buyers {buyers}, fault at {at_ms}: {displayed} displayed confirmations"
        );
        let flow_first = flow
            .buckets
            .iter()
            .find(|b| b.counters.contains_key(metric))
            .map_or(0, |b| b.start_ns / 1_000_000);
        assert!(
            flow_first.abs_diff(first_ms) <= 10,
            "buyers {buyers}, fault at {at_ms}: first at {flow_first} ms"
        );
        for excluded in [
            r#"reconciled_total{box="recon",kind="refund"}"#,
            r#"requests_total{box="pay",outcome="refunded"}"#,
            r#"expired_total{box="expiry"}"#,
        ] {
            assert_eq!(counter(&exact, excluded), 0, "{excluded}");
            assert_eq!(
                flow.counters.get(excluded).copied().unwrap_or_default(),
                0,
                "buyers {buyers}, fault at {at_ms}: {excluded}"
            );
        }
        let facts = flow.engine.model().facts();
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (stock - f64::from(100 - buyers)).abs() < 0.001,
            "buyers {buyers}, fault at {at_ms}: stock {stock}"
        );
        assert!((facts.confirmed - confirms as f64).abs() < 0.001);
    }
}

#[test]
fn flow_reconciliation_and_expiry_release_stock_once() {
    let expired = r#"expired_total{box="expiry"}"#;
    let cancelled = r#"reconciled_total{box="recon",kind="cancel"}"#;
    let refunded = r#"requests_total{box="pay",outcome="refunded"}"#;
    for failed in [false, true] {
        let mut design = reconciliation_expiry_design(if failed { 100 } else { 600 }, false);
        if failed {
            common::set_box(&mut design, "pay", "/error_prob", json!(1.0));
        } else {
            common::set_box(&mut design, "expiry", "/interval_ms", json!(100));
        }
        let mut traffic = common::scenario(1, 100, 1);
        traffic["payment_window_ms"] = json!(300);
        traffic["faults"] = json!([{"at_ms":210,"target":"stock_store","kind":{"kind":"restart"}}]);
        let mut req = common::request(design, traffic, "000000000000002a", 1250);
        req.options.bucket_ms = 5;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for (metric, expected) in [(expired, !failed), (cancelled, failed), (refunded, !failed)] {
            assert_eq!(counter(&exact, metric), u64::from(expected));
            assert_eq!(
                flow.counters.get(metric).copied().unwrap_or_default(),
                u64::from(expected),
                "failed {failed}: {metric}"
            );
            if expected {
                let first = |buckets: &[failcraft_schema::BucketSnapshot]| {
                    buckets
                        .iter()
                        .find(|b| b.counters.contains_key(metric))
                        .unwrap()
                        .start_ns
                };
                assert!(
                    first(&flow.buckets).abs_diff(first(&exact.buckets)) <= 15_000_000,
                    "failed {failed}: {metric}, Flow {} vs Exact {}",
                    first(&flow.buckets),
                    first(&exact.buckets)
                );
            }
        }
        let facts = flow.engine.model().facts();
        let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
        assert!(
            (stock - 100.0).abs() < 0.001,
            "failed {failed}: stock {stock}"
        );
        assert!(facts.late_captures.abs() < 0.001);
    }
}

#[test]
fn flow_expiry_keeps_its_selection_when_reconciliation_claims_an_order() {
    let mut design = reconciliation_expiry_design(325, false);
    common::set_box(&mut design, "expiry", "/interval_ms", json!(400));
    common::set_box(&mut design, "recon", "/interval_ms", json!(400));
    let mut traffic = common::scenario(2, 100, 1);
    traffic["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":110});
    traffic["payment_window_ms"] = json!(300);
    traffic["faults"] = json!([{"at_ms":210,"target":"stock_store","kind":{"kind":"restart"}}]);
    let mut req = common::request(design, traffic, "000000000000002a", 1250);
    req.options.bucket_ms = 5;
    let exact = common::run(&req);
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    let confirmed = r#"reconciled_total{box="recon",kind="confirm"}"#;
    for (start, end) in [(440, 460), (840, 860)] {
        assert_eq!(sum_bucket_counter(&exact, confirmed, start, end), 1);
    }
    // A one-order cohort can fall below the displayed counter threshold by floating-point noise.
    req.duration_ms = 700;
    let midway = common::run_flow(&req);
    assert!(
        (midway.engine.model().facts().confirmed - 1.0).abs() < 0.001,
        "confirmed midway {}, final {}, reconciliation buckets {:?}",
        midway.engine.model().facts().confirmed,
        flow.engine.model().facts().confirmed,
        flow.buckets
            .iter()
            .filter_map(|b| b
                .counters
                .get(confirmed)
                .map(|count| (b.start_ns / 1_000_000, count)))
            .collect::<Vec<_>>()
    );
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.counters.contains_key(confirmed))
            .all(|b| {
                let ms = b.start_ns / 1_000_000;
                (440..=460).contains(&ms) || (840..=860).contains(&ms)
            })
    );
    for metric in [
        r#"expired_total{box="expiry"}"#,
        r#"requests_total{box="pay",outcome="refunded"}"#,
    ] {
        assert_eq!(counter(&exact, metric), 0);
        assert_eq!(flow.counters.get(metric).copied().unwrap_or_default(), 0);
    }
    let facts = flow.engine.model().facts();
    assert!((facts.confirmed - 2.0).abs() < 0.001);
    assert!(
        (flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#] - 98.0).abs() < 0.001
    );
}

#[test]
fn flow_reconciliation_keeps_mixed_writes_in_order() {
    let confirmed = r#"reconciled_total{box="recon",kind="confirm"}"#;
    let cancelled = r#"reconciled_total{box="recon",kind="cancel"}"#;
    let mut design = reconciliation_expiry_design(100, false);
    common::set_box(&mut design, "pay", "/unknown_outcome_prob", json!(0.000001));
    common::set_box(&mut design, "pay", "/fail_prob", json!(0.5));
    let mut traffic = common::scenario(2, 100, 1);
    traffic["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":70});
    traffic["payment_window_ms"] = json!(300);
    traffic["faults"] = json!([{"at_ms":240,"target":"stock_store","kind":{"kind":"restart"}}]);
    let make_request = |seed| common::request(design.clone(), traffic.clone(), seed, 1250);
    for (seed, survived, aborted) in [
        ("0000000000000001", confirmed, cancelled),
        ("0000000000000002", cancelled, confirmed),
    ] {
        let exact = common::run(&make_request(seed));
        assert_eq!(counter(&exact, survived), 1);
        assert_eq!(counter(&exact, aborted), 0);
    }
    let mut req = make_request("000000000000002a");
    req.engine = failcraft_schema::EngineKind::Flow;
    let flow = common::run_flow(&req);
    let facts = flow.engine.model().facts();
    // The surviving wave carries equal capture and decline shares.
    assert!(
        (facts.confirmed - 0.5).abs() < 0.01,
        "confirmed {}",
        facts.confirmed
    );
    assert!(
        (facts.restored - 0.5).abs() < 0.01,
        "restored {}",
        facts.restored
    );
    assert!(
        (facts.late_captures - 0.5).abs() < 0.01,
        "unresolved captures {}",
        facts.late_captures
    );
}

#[test]
fn flow_reconciliation_observes_payment_fault_outcomes() {
    let confirmed = r#"reconciled_total{box="recon",kind="confirm"}"#;
    let refunded = r#"reconciled_total{box="recon",kind="refund"}"#;
    let expired = r#"expired_total{box="expiry"}"#;
    for expiry in [false, true] {
        for fault in ["latency", "pause", "restart", "kill", "down"] {
            let delays_reply = matches!(fault, "latency" | "pause");
            let loses_reply = matches!(fault, "restart" | "kill");
            let mut design =
                reconciliation_expiry_design(if delays_reply { 30 } else { 100 }, false);
            common::set_box(&mut design, "pay", "/unknown_outcome_prob", json!(0.000001));
            if expiry {
                common::set_box(&mut design, "expiry", "/interval_ms", json!(100));
            } else {
                common::drop_box(&mut design, "expiry");
            }
            let mut traffic = common::scenario(1, 100, 1);
            traffic["payment_window_ms"] = json!(300);
            let (at_ms, kind) = match fault {
                "latency" => (
                    0,
                    json!({"kind":"latency","duration_ms":150,"latency_ms":70}),
                ),
                "pause" => (0, json!({"kind":"pause","duration_ms":100})),
                "restart" => (70, json!({"kind":"restart"})),
                "kill" => (70, json!({"kind":"kill"})),
                _ => (0, json!({"kind":"down","duration_ms":150})),
            };
            traffic["faults"] = json!([{"at_ms":at_ms,"target":"payment_provider","kind":kind}]);
            let mut req = common::request(design, traffic, "000000000000002a", 1250);
            req.options.bucket_ms = 5;
            let exact = common::run(&req);
            req.engine = failcraft_schema::EngineKind::Flow;
            let flow = common::run_flow(&req);
            for (metric, when) in [
                (confirmed, (expiry && delays_reply).then_some(250)),
                (refunded, (!expiry && delays_reply).then_some(225)),
                (expired, (expiry && loses_reply).then_some(430)),
            ] {
                let expected = u64::from(when.is_some());
                assert_eq!(counter(&exact, metric), expected);
                assert_eq!(
                    flow.counters.get(metric).copied().unwrap_or_default(),
                    expected,
                    "expiry {expiry}, fault {fault}: {metric}"
                );
                if let Some(ms) = when {
                    assert!(
                        flow.buckets.iter().any(|b| b.counters.contains_key(metric)
                            && (b.start_ns / 1_000_000).abs_diff(ms) <= 15),
                        "expiry {expiry}, fault {fault}: {metric} at {ms} ms"
                    );
                }
            }
            let stock = flow.buckets.last().unwrap().gauges[r#"stock_true{sku="sku-0"}"#];
            assert!(
                (stock - exact.engine.model().stock_view(0).true_remaining as f64).abs() < 0.001,
                "expiry {expiry}, fault {fault}: stock {stock}"
            );
        }
    }
}

#[test]
fn flow_queue_worker_payment_outages_reject_new_calls_and_lose_old_replies() {
    let mut design = common::outbox_design(
        json!({"kind":"polling", "interval_ms":10, "batch":100}),
        0.0,
    );
    common::set_box(&mut design, "worker", "/replicas", json!(16));
    common::set_box(&mut design, "worker", "/concurrency", json!(4));
    common::set_box(&mut design, "worker", "/pool_size", json!(4));
    common::set_box(&mut design, "pay", "/fail_prob", json!(0.0));
    common::set_box(
        &mut design,
        "pay",
        "/latency",
        json!({"kind":"constant", "ns":150_000_000}),
    );
    common::set_box(&mut design, "pay", "/timeout_ms", json!(400));
    let mut traffic = common::scenario(12, 100, 1);
    traffic["buyers"]["arrival"] = json!({"kind":"waves", "count":3, "window_ms":1, "gap_ms":149});
    let mut outcomes = Vec::new();
    for (fault, expected) in [
        (json!({"kind":"kill", "duration_ms":200}), [4, 4, 4]),
        (json!({"kind":"pause", "duration_ms":200}), [12, 0, 0]),
    ] {
        traffic["faults"] = json!([{"at_ms":50, "target":"payment_provider", "kind":fault}]);
        let mut req = common::request(design.clone(), traffic.clone(), "000000000000002a", 2_000);
        req.options.bucket_ms = 10;
        let exact = common::run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req);
        for (outcome, count) in ["captured", "failed", "timeout"].into_iter().zip(expected) {
            let key = format!(r#"requests_total{{box="pay",outcome="{outcome}"}}"#);
            assert_eq!(
                exact.counters.get(&key).copied().unwrap_or(0),
                count,
                "Exact {fault} {outcome}"
            );
            let actual = flow.counters.get(&key).copied().unwrap_or(0);
            assert!(
                actual.abs_diff(count) <= 1,
                "Flow {fault} {outcome}: {actual}"
            );
        }
        if fault["kind"] == "pause" {
            for buckets in [&flow.buckets, &exact.buckets] {
                let captured = r#"requests_total{box="pay",outcome="captured"}"#;
                assert!(
                    buckets
                        .iter()
                        .filter(|b| b.start_ns >= 240_000_000 && b.end_ns <= 400_000_000)
                        .all(|b| !b.counters.contains_key(captured))
                );
            }
        }
        outcomes.push(flow.counters[r#"orders_confirmed_total{sku="sku-0"}"#]);
    }
    assert!(outcomes[1] > outcomes[0]);
}

#[test]
fn latency_fault_slows_statements() {
    let d = preset("04-conditional-update");
    let r_no = go(d.clone(), scenario_file("alibaba-2012-mini"), 60_000);
    let s = fault_scenario(vec![json!({
        "at_ms": 0,
        "target": "stock_store",
        "kind": {"kind": "latency", "duration_ms": 60_000, "latency_ms": 20, "jitter_ms": 5}
    })]);
    let r = go(d, s, 60_000);
    assert!(summary(&r).latency.p99_ns > summary(&r_no).latency.p99_ns + 20_000_000);
}

#[test]
fn fault_boundaries_are_clean() {
    let d = preset("04-conditional-update");
    let s = fault_scenario(vec![
        json!({"at_ms": 0, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 500}}),
        json!({"at_ms": 500, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 500}}),
        json!({"at_ms": 59_000, "target": "stock_store", "kind": {"kind": "kill"}}),
    ]);
    let r = go(d, s, 60_000);
    assert!(!r.summary.truncated);
    assert!(!summary(&r).checks.is_empty());
    assert_eq!(r.engine.model().db_locks_held(), 0);
}

#[test]
fn faults_never_shift_buyer_or_payment_draws() {
    let d = preset("04-conditional-update");
    let r_no = go(d.clone(), scenario_file("alibaba-2012-mini"), 60_000);
    let s = fault_scenario(vec![
        json!({"at_ms": 500, "target": "stock_store", "kind": {"kind": "pause", "duration_ms": 1000}}),
        json!({"at_ms": 700, "target": "payment_provider", "kind": {"kind": "down", "duration_ms": 1000}}),
    ]);
    let r = go(d, s, 60_000);
    assert_eq!(
        r_no.engine.model().buyer_plans(),
        r.engine.model().buyer_plans()
    );
}

fn backend_down_request(policy: &str) -> RunRequest {
    let mut d = edge_design(&[json!({
        "id": "limiter",
        "kind": "rate_limiter",
        "algorithm": "token_bucket",
        "rate_per_s": 100,
        "burst": 100,
        "window_ms": 1000,
        "scope": {"kind": "global"},
        "on_backend_down": policy,
        "backend_rtt": {"kind": "constant", "ns": 1_000_000}
    })]);
    push_box(
        &mut d,
        json!({
            "id": "kv",
            "kind": "cache_kv",
            "flavor": "valkey",
            "cmd_time": {"kind": "constant", "ns": 20_000},
            "script_time": {"kind": "constant", "ns": 50_000},
            "strategy": {"kind": "lua_reservation"}
        }),
    );
    push_link(&mut d, "limiter", "kv", "ratelimit_backend");
    let s = fault_scenario(vec![json!({
        "at_ms": 500,
        "target": "ratelimit_backend",
        "kind": {"kind": "down", "duration_ms": 1000}
    })]);
    common::request(d, s, "000000000000002a", 30_000)
}

#[test]
fn backend_down_fail_open_vs_closed() {
    let r_open = common::run(&backend_down_request("fail_open"));
    let r_closed = common::run(&backend_down_request("fail_closed"));
    assert_eq!(
        sum_bucket_counter(
            &r_open,
            r#"requests_total{box="limiter",outcome="throttled"}"#,
            600,
            1400
        ),
        0
    );
    assert!(counter(&r_open, r#"backend_errors_total{box="limiter"}"#) > 0);
    assert_eq!(
        sum_bucket_counter(
            &r_closed,
            r#"requests_total{box="limiter",outcome="allowed"}"#,
            600,
            1400
        ),
        0
    );
}

#[test]
fn flow_backend_down_obeys_limiter_policy_and_recovers() {
    let gauge = r#"fault_active{kind="down",role="ratelimit_backend"}"#;
    let accepted = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let rejected = r#"requests_total{box="limiter",outcome="throttled"}"#;
    for policy in ["fail_open", "fail_closed"] {
        let mut req = backend_down_request(policy);
        req.engine = failcraft_schema::EngineKind::Flow;
        let run = common::run_flow(&req);
        let during = run
            .buckets
            .iter()
            .filter(|b| b.start_ns >= 600_000_000 && b.end_ns <= 1_500_000_000);
        let opposite = if policy == "fail_open" {
            rejected
        } else {
            accepted
        };
        assert!(during.clone().all(|b| !b.counters.contains_key(opposite)));
        assert!(during.clone().all(|b| b.gauges[gauge] == 1.0));
        assert!(during.clone().any(|b| {
            b.counters
                .get(r#"backend_errors_total{box="limiter"}"#)
                .is_some_and(|&v| v > 0)
        }));
        assert!(run.buckets.iter().filter(|b| b.start_ns >= 1_600_000_000)
            .any(|b| b.gauges[gauge] == 0.0 && b.counters.get(accepted).is_some_and(|&v| v > 0)));
    }
}

#[test]
fn flow_latency_faults_delay_checkout_confirmations() {
    let design = preset("04-conditional-update");
    let mut scenario = common::scenario(40, 100, 10_000);
    scenario["skus"][0]["per_user_limit"] = json!(1);
    let compute = |scenario| {
        let mut req = common::request(design.clone(), scenario, "000000000000002a", 20_000);
        let exact = common::summary(&common::run(&req)).latency.p50_ns;
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = common::run_flow(&req).summary.sim_summary["latency"]["p50_ns"]
            .as_u64()
            .unwrap();
        [exact, flow]
    };
    let normal = compute(scenario.clone());
    let mut store_fault = scenario.clone();
    store_fault["faults"] = json!([{
        "at_ms": 0,
        "target": "stock_store",
        "kind": {"kind": "latency", "duration_ms": 20_000, "latency_ms": 20}
    }]);
    for (base, fault) in normal.into_iter().zip(compute(store_fault)) {
        assert!(
            fault > base + 40_000_000,
            "stock delay shifted p50 from {base} to {fault}"
        );
    }
    scenario["faults"] = json!([{
        "at_ms": 0,
        "target": "payment_provider",
        "kind": {"kind": "latency", "duration_ms": 20_000, "latency_ms": 200}
    }]);
    let delayed = compute(scenario);
    for (base, fault) in normal.into_iter().zip(delayed) {
        assert!(
            fault.saturating_sub(base).abs_diff(200_000_000) < 20_000_000,
            "p50 shifted from {base} to {fault}"
        );
    }
}
