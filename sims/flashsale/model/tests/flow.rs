//! The flow engine's skeleton: the dt ladder, one event per tick, determinism, the seed
//! independence of buckets and the per-kind model check.

mod common;

use common::{
    FlowRun, buyers, checkout_box, design, flow_request, my_box, pg_box, pooled, preset, run,
    run_flow, scenario, scenario_file, set, testdata, tiny, try_build_flow,
};
use failcraft_sim_flashsale::flow::dt_ms;
use serde_json::json;

fn p04_run(ms: u64) -> common::FlowRun {
    run_flow(&flow_request(
        preset("04-conditional-update"),
        scenario_file("alibaba-2012-mini"),
        ms,
    ))
}

#[test]
fn dt_ladder() {
    for (ms, dt) in [
        (60_000, 1),
        (200_000, 1),
        (200_001, 2),
        (900_000, 5),
        (20_000_000, 100),
    ] {
        assert_eq!(dt_ms(ms), dt, "{ms}");
    }
}

#[test]
fn flow_ticks_are_events() {
    let r = p04_run(60_000);
    assert_eq!(r.summary.events_processed, 60_000);
    assert!(!r.summary.truncated);
    assert_eq!(r.summary.end_time_ns, 60_000_000_000);
}

#[test]
fn flow_ticks_follow_the_ladder_step() {
    // 250 s needs 2 ms steps; 125,000 ticks
    assert_eq!(p04_run(250_000).summary.events_processed, 125_000);
}

#[test]
fn flow_same_request_same_hashes() {
    let (a, b) = (p04_run(10_000), p04_run(10_000));
    assert_eq!(a.summary.result_hash, b.summary.result_hash);
    assert_eq!(a.summary.output_hash, b.summary.output_hash);
}

#[test]
fn flow_buckets_ignore_the_seed() {
    let at = |seed: &str| {
        let mut req = flow_request(
            preset("04-conditional-update"),
            scenario_file("alibaba-2012-mini"),
            10_000,
        );
        req.seed = seed.parse().unwrap();
        run_flow(&req)
    };
    let (a, b) = (at("000000000000002a"), at("000000000000002b"));
    assert!(!a.buckets.is_empty());
    assert_eq!(a.buckets, b.buckets);
    assert_eq!(a.summary.sim_summary, b.summary.sim_summary);
}

#[test]
fn flow_tick_sets_the_sku_gauges() {
    let r = p04_run(1_000);
    let first = &r.buckets[0];
    let last = r.buckets.last().unwrap();
    let f = r.engine.model().facts();
    for (g, v) in [("stock_remaining", f.row), ("stock_true", f.truth)] {
        let id = format!(r#"{g}{{sku="sku-0"}}"#);
        assert!(first.gauges[&id] <= 500.0, "{g}");
        assert_eq!(last.gauges[&id], v, "{g}");
    }
    assert!(f.row < 500.0, "the server sells");
    let s: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(r.summary.sim_summary).unwrap();
    assert_eq!(s.checks.len(), 6);
    assert_eq!(
        (s.skus[0].initial, s.skus[0].row_value),
        (500, f.row.round() as i64)
    );
    assert_eq!(s.skus[0].confirmed, f.confirmed.round() as u64);
}

#[test]
fn build_flow_rejects_an_exact_request() {
    let mut req = flow_request(
        preset("04-conditional-update"),
        scenario_file("alibaba-2012-mini"),
        1_000,
    );
    req.engine = failcraft_schema::EngineKind::Exact;
    assert_eq!(
        try_build_flow(&req).err().unwrap(),
        "engine must be \"flow\" for build_flow"
    );
}

#[test]
fn every_p2a_box_kind_builds_on_flow() {
    // preset 04 has buyers, load_balancer, checkout, postgres and payment
    let d = preset("04-conditional-update");
    let kinds: Vec<&str> = d["boxes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["kind"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        ["buyers", "load_balancer", "checkout", "postgres", "payment"]
    );
    let req = flow_request(d, scenario_file("alibaba-2012-mini"), 1_000);
    try_build_flow(&req).unwrap();
}

#[test]
fn every_p2b_kind_builds_on_flow() {
    for p in [
        "05-group-commit",
        "06-row-per-unit",
        "07-bucketed",
        "08-redis-queue",
    ] {
        let req = flow_request(preset(p), scenario_file("alibaba-2012-mini"), 1_000);
        try_build_flow(&req).unwrap_or_else(|e| panic!("{p}: {e}"));
    }
}

#[test]
fn flow_per_client_windows_and_leaky_buckets_match_exact() {
    let mut limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"fixed_window",
        "rate_per_s":10, "burst":1, "window_ms":100, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["sale"] = json!({"start_ms":10,"clock_skew_max_ms":0});
    traffic["buyers"]["double_click_prob"] = json!(1.0);
    for (algorithm, delay_ms, counts) in [
        ("fixed_window", 89, [4, 4, 0]),
        ("fixed_window", 90, [8, 0, 0]),
        ("sliding_window", 90, [4, 4, 0]),
        ("sliding_window", 91, [8, 0, 0]),
        ("leaky_bucket", 20, [4, 0, 4]),
    ] {
        limiter["algorithm"] = json!(algorithm);
        traffic["buyers"]["double_click_delay"] =
            json!({"kind":"constant","ns":delay_ms * 1_000_000});
        let mut req = flow_request(
            common::edge_design(std::slice::from_ref(&limiter)),
            traffic.clone(),
            300,
        );
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (outcome, expected) in ["allowed", "throttled", "delayed"].into_iter().zip(counts) {
            let metric = format!(r#"requests_total{{box="limiter",outcome="{outcome}"}}"#);
            assert_eq!(
                exact.counters.get(&metric).copied().unwrap_or_default(),
                expected,
                "Exact {algorithm} {delay_ms} ms"
            );
            assert_eq!(
                total(&flow, &metric),
                expected,
                "Flow {algorithm} {delay_ms} ms"
            );
        }
    }
}

#[test]
fn flow_shared_rate_limit_retries_at_retry_after() {
    let mut limiter = testdata("flashsale/box-defaults.json")["rate_limiter"].clone();
    limiter["id"] = json!("limiter");
    limiter["kind"] = json!("rate_limiter");
    limiter["rate_per_s"] = json!(5);
    limiter["burst"] = json!(5);
    limiter["retry_after_ms"] = json!(1000);
    let design = common::edge_design(&[limiter]);
    let mut traffic = scenario(20, 100, 1);
    set(&mut traffic, "/skus/0/per_user_limit", json!(1));
    set(
        &mut traffic,
        "/buyers/retry",
        json!({
            "max_attempts": 2,
            "backoff": {"kind":"fixed", "ms": 10}
        }),
    );
    let req = flow_request(design, traffic, 3000);
    let flow = run_flow(&req);
    let mut req = req;
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let throttled = r#"requests_total{box="buyers",outcome="throttled"}"#;
    let retries = r#"retries_total{box="buyers"}"#;
    assert!(total(&flow, allowed).abs_diff(exact.counters[allowed]) <= 1);
    assert!(total(&flow, throttled).abs_diff(exact.counters[throttled]) <= 1);
    assert_eq!(total(&flow, retries), 15);
    let mut no_early_retry = flow
        .buckets
        .iter()
        .filter(|b| b.start_ns >= 100_000_000 && b.end_ns <= 1_000_000_000);
    assert!(
        no_early_retry
            .clone()
            .all(|b| !b.counters.contains_key(allowed))
    );
    assert!(no_early_retry.all(|b| !b.counters.contains_key(throttled)));
}

#[test]
fn flow_shared_window_limit_uses_aligned_and_decaying_budgets() {
    let mut limiter = testdata("flashsale/box-defaults.json")["rate_limiter"].clone();
    limiter["id"] = json!("limiter");
    limiter["kind"] = json!("rate_limiter");
    limiter["rate_per_s"] = json!(10);
    limiter["scope"] = json!({"kind": "per_instance", "instances": 2});
    let mut traffic = scenario(80, 100, 2000);
    set(&mut traffic, "/skus/0/per_user_limit", json!(1));
    let mut counts = Vec::new();
    for algorithm in ["fixed_window", "sliding_window"] {
        limiter["algorithm"] = json!(algorithm);
        let run = run_flow(&flow_request(
            common::edge_design(&[limiter.clone()]),
            traffic.clone(),
            3000,
        ));
        let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
        let early_second_window: u64 = run
            .buckets
            .iter()
            .filter(|b| b.start_ns >= 1_000_000_000 && b.end_ns <= 1_200_000_000)
            .map(|b| b.counters.get(allowed).copied().unwrap_or(0))
            .sum();
        counts.push((total(&run, allowed), early_second_window));
    }
    assert_eq!(counts[0].0, 40);
    assert!(counts[0].1 > counts[1].1, "{counts:?}");
}

#[test]
fn flow_shared_leaky_bucket_delays_accepted_overflow() {
    let mut limiter = testdata("flashsale/box-defaults.json")["rate_limiter"].clone();
    limiter["id"] = json!("limiter");
    limiter["kind"] = json!("rate_limiter");
    limiter["algorithm"] = json!("leaky_bucket");
    limiter["rate_per_s"] = json!(4);
    limiter["burst"] = json!(2);
    let mut traffic = scenario(12, 100, 1);
    set(&mut traffic, "/skus/0/per_user_limit", json!(1));
    let req = flow_request(common::edge_design(&[limiter]), traffic, 3000);
    let flow = run_flow(&req);
    let mut req = req;
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for outcome in ["allowed", "delayed", "throttled"] {
        let metric = format!(r#"requests_total{{box="limiter",outcome="{outcome}"}}"#);
        assert_eq!(total(&flow, &metric), exact.counters[&metric], "{outcome}");
    }
    assert!(flow.buckets.iter().any(|b| b.start_ns >= 200_000_000
        && b.counters.get(CONFIRMED).is_some_and(|&v| v > 0)));
}

#[test]
fn flow_leaky_bucket_backend_preserves_queue_and_attempt_deadlines() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"leaky_bucket",
        "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"global"},
        "retry_after_ms":120, "on_backend_down":"fail_open",
        "backend_rtt":{"kind":"constant","ns":30_000_000}
    });
    let mut design = common::edge_design(&[limiter]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");

    let delayed = r#"requests_total{box="limiter",outcome="delayed"}"#;
    let timed_out = r#"requests_total{box="buyers",outcome="timeout"}"#;
    for fault in ["latency", "fail_open", "fail_closed"] {
        let mut design = design.clone();
        let outage = fault != "latency";
        let closed = fault == "fail_closed";
        let buyers = if outage { 3 } else { 2 };
        let mut traffic = scenario(buyers, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["arrival"] =
            json!({"kind":"waves","count":buyers,"window_ms":1,"gap_ms":39});
        traffic["buyers"]["timeout_ms"] = json!(if outage { 200 } else { 80 });
        let effect = if outage {
            common::set_box(&mut design, "limiter", "/on_backend_down", json!(fault));
            json!({"kind":"down","duration_ms":30})
        } else {
            json!({"kind":"latency","duration_ms":30,"latency_ms":20})
        };
        traffic["faults"] = json!([{"at_ms":35,"target":"ratelimit_backend","kind":effect}]);
        if closed {
            traffic["buyers"]["retry"] =
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":5}});
        }

        let mut req = flow_request(design, traffic, 600);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, expected) in [
            (
                r#"requests_total{box="limiter",outcome="allowed"}"#,
                if fault == "fail_open" { 2 } else { 1 },
            ),
            (delayed, if closed { 2 } else { 1 }),
            (
                r#"requests_total{box="limiter",outcome="throttled"}"#,
                u64::from(closed),
            ),
            (timed_out, u64::from(!outage)),
            (CONFIRMED, u64::from(buyers)),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "{fault}: Exact {metric}"
            );
            assert_eq!(total(&flow, metric), expected, "{fault}: Flow {metric}");
        }
        for buckets in [&exact.buckets, &flow.buckets] {
            let at = |metric| {
                buckets
                    .iter()
                    .filter_map(|b| {
                        (b.counters.get(metric).copied().unwrap_or(0) > 0)
                            .then_some(b.start_ns / 1_000_000)
                    })
                    .collect::<Vec<_>>()
            };
            let confirmed = at(CONFIRMED);
            assert_eq!(confirmed.first(), Some(&30), "{fault}");
            if !outage {
                assert_eq!(at(timed_out), [120]);
                assert!(confirmed.last().is_some_and(|&ms| ms >= 150));
            } else if closed {
                assert_eq!(at(delayed), [80, 160]);
            } else {
                assert!(confirmed.contains(&40));
            }
        }
    }
}

#[test]
fn flow_per_client_leaky_bucket_accounts_for_backend_time_and_outages() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"leaky_bucket",
        "rate_per_s":10, "burst":1, "window_ms":100, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":30_000_000}
    });
    let mut design = common::edge_design(&[limiter]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(
        &mut design,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    common::set_box(&mut design, "checkout", "/idempotency", json!(false));
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    let mut traffic = scenario(4, 100, 1);
    traffic["sale"] = json!({"start_ms":10,"clock_skew_max_ms":0});
    traffic["buyers"]["double_click_prob"] = json!(1.0);
    traffic["buyers"]["double_click_delay"] = json!({"kind":"constant","ns":20_000_000});
    traffic["buyers"]["timeout_ms"] = json!(80);
    let timeout = r#"requests_total{box="buyers",outcome="timeout"}"#;
    for (fault, counts, confirmed_at) in [
        ("latency", [4, 4, 0, 0, 4, 8], Some(&[40, 160][..])),
        ("fail_open", [8, 0, 0, 4, 0, 8], Some(&[30, 40][..])),
        ("fail_closed", [4, 0, 4, 4, 0, 4], Some(&[40][..])),
        ("saturated", [4, 4, 4, 0, 4, 8], None),
    ] {
        if fault == "saturated" {
            traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":1});
            common::set_box(&mut design, "checkout", "/app_time/ns", json!(30_000_000));
        }
        let effect = if matches!(fault, "latency" | "saturated") {
            json!({"kind":"latency","duration_ms":30,"latency_ms":20})
        } else {
            common::set_box(&mut design, "limiter", "/on_backend_down", json!(fault));
            json!({"kind":"down","duration_ms":30})
        };
        traffic["faults"] = json!([{"at_ms":25,"target":"ratelimit_backend","kind":effect}]);
        let mut req = flow_request(design.clone(), traffic.clone(), 300);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, expected) in [
            r#"requests_total{box="limiter",outcome="allowed"}"#,
            r#"requests_total{box="limiter",outcome="delayed"}"#,
            r#"requests_total{box="limiter",outcome="throttled"}"#,
            r#"backend_errors_total{box="limiter"}"#,
            timeout,
            CONFIRMED,
        ]
        .into_iter()
        .zip(counts)
        {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or_default(),
                expected,
                "Exact {fault}: {metric}"
            );
            if metric == CONFIRMED {
                let confirmed = flow.engine.model().facts().confirmed;
                assert!(
                    (confirmed - expected as f64).abs() < 1e-9,
                    "Flow {fault}: {confirmed}"
                );
            } else {
                assert_eq!(total(&flow, metric), expected, "Flow {fault}: {metric}");
            }
        }
        for buckets in [&exact.buckets, &flow.buckets] {
            let at = |metric| {
                buckets
                    .iter()
                    .filter_map(|b| {
                        b.counters
                            .contains_key(metric)
                            .then_some(b.start_ns / 1_000_000)
                    })
                    .collect::<Vec<_>>()
            };
            if let Some(confirmed_at) = confirmed_at {
                assert_eq!(at(CONFIRMED), confirmed_at, "{fault}");
            }
            if matches!(fault, "latency" | "saturated") {
                assert_eq!(at(timeout), [110]);
            }
        }
    }
}

#[test]
fn flow_limiter_delays_count_toward_the_same_attempt_deadline() {
    let limiter = |rtt| {
        json!({
            "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
            "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"global"},
        "on_backend_down":"fail_open",
            "backend_rtt":{"kind":"constant", "ns":rtt}
        })
    };
    for (rtt, threads) in [(90_000_000, 64), (90_000_000, 1), (180_000_000, 64)] {
        let mut design = common::edge_design(&[limiter(rtt)]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::push_box(
            &mut design,
            json!({
                "id":"backend", "kind":"cache_kv", "flavor":"valkey",
                "cmd_time":{"kind":"constant", "ns":20_000},
                "script_time":{"kind":"constant", "ns":50_000},
                "strategy":{"kind":"lua_reservation"}
            }),
        );
        common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
        common::set_box(
            &mut design,
            "checkout",
            "/threads_per_replica",
            json!(threads),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant", "ns":80_000_000}),
        );
        let mut traffic = scenario(12, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["timeout_ms"] = json!(150);
        let mut req = flow_request(design, traffic, 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let timed_out = r#"requests_total{box="buyers",outcome="timeout"}"#;
        let buyer_ok = r#"requests_total{box="buyers",outcome="ok"}"#;
        for label in [timed_out, CONFIRMED] {
            assert_eq!(exact.counters[label], 12, "{rtt}/{threads} Exact {label}");
            assert!(
                total(&flow, label).abs_diff(12) <= 1,
                "{rtt}/{threads} Flow {label}: {}",
                total(&flow, label)
            );
        }
        assert_eq!(total(&flow, buyer_ok), 0, "{rtt}/{threads}");
        for buckets in [&flow.buckets, &exact.buckets] {
            assert!(
                buckets
                    .iter()
                    .filter(|b| b.counters.contains_key(timed_out))
                    .all(|b| b.start_ns == 150_000_000)
            );
        }
    }
}

#[test]
fn flow_leaky_bucket_keeps_forwarding_after_the_buyer_times_out() {
    let mut limiter = testdata("flashsale/box-defaults.json")["rate_limiter"].clone();
    limiter["id"] = json!("limiter");
    limiter["kind"] = json!("rate_limiter");
    limiter["algorithm"] = json!("leaky_bucket");
    limiter["rate_per_s"] = json!(4);
    limiter["burst"] = json!(2);
    let mut design = common::edge_design(&[limiter]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    let mut traffic = scenario(12, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(100);
    let mut req = flow_request(design, traffic, 1_000);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    let timed_out = r#"requests_total{box="buyers",outcome="timeout"}"#;
    let buyer_ok = r#"requests_total{box="buyers",outcome="ok"}"#;
    let observed = [
        timed_out,
        buyer_ok,
        CONFIRMED,
        r#"requests_total{box="limiter",outcome="allowed"}"#,
        r#"requests_total{box="limiter",outcome="delayed"}"#,
    ]
    .map(|label| total(&flow, label));
    for (label, expected) in [(timed_out, 2), (buyer_ok, 1), (CONFIRMED, 3)] {
        assert_eq!(exact.counters[label], expected, "Exact {label}");
        assert_eq!(total(&flow, label), expected, "Flow {label} {observed:?}");
    }
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.counters.contains_key(timed_out))
            .all(|b| b.start_ns == 100_000_000)
    );
}

#[test]
fn flow_cdn_origin_hold_rearms_the_buyer_deadline() {
    let mut cdn = testdata("flashsale/box-defaults.json")["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["origin_time"] = json!({"kind":"constant", "ns":200_000_000});
    cdn["origin_concurrency"] = json!(16);
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(100);
    traffic["buyers"]["arrival"] = json!({"kind":"waves", "count":2, "window_ms":1,"gap_ms":700});
    let timeout = r#"requests_total{box="buyers",outcome="timeout"}"#;
    let ok = r#"requests_total{box="buyers",outcome="ok"}"#;
    for collapsing in [true, false] {
        cdn["collapsing"] = json!(collapsing);
        for (edge_ns, failed) in [(40_000_000, 0), (120_000_000, 8)] {
            cdn["edge_time"] = json!({"kind":"constant", "ns":edge_ns});
            let mut design = common::edge_design(&[cdn.clone()]);
            common::drop_box(&mut design, "pay");
            common::set_box(
                &mut design,
                "pg",
                "/strategy",
                json!({"kind":"conditional_update"}),
            );
            let mut req = flow_request(design, traffic.clone(), 2_000);
            req.options.bucket_ms = 10;
            let flow = run_flow(&req);
            req.engine = failcraft_schema::EngineKind::Exact;
            let exact = run(&req);
            for (label, expected) in [(timeout, failed), (ok, 8 - failed), (CONFIRMED, 8)] {
                assert_eq!(
                    exact.counters.get(label).copied().unwrap_or(0),
                    expected,
                    "Exact {collapsing}/{edge_ns} {label}"
                );
                assert!(
                    total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                    "Flow {collapsing}/{edge_ns} {label}: {}",
                    total(&flow, label)
                );
            }
            if failed > 0 {
                for buckets in [&flow.buckets, &exact.buckets] {
                    let dates: Vec<_> = buckets
                        .iter()
                        .filter(|b| b.counters.contains_key(timeout))
                        .map(|b| b.start_ns)
                        .collect();
                    assert_eq!(dates, [300_000_000, 800_000_000], "{collapsing}/{edge_ns}");
                }
            }
        }
    }
}

/// The loadgen checks patience only before a waiting-room poll: a retry past it still goes out.
#[test]
fn flow_patience_never_cuts_a_retry() {
    let defaults = testdata("flashsale/box-defaults.json");
    let mut cdn = defaults["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["origin_time"] = json!({"kind":"constant", "ns":200_000_000});
    cdn["edge_time"] = json!({"kind":"constant", "ns":40_000_000});
    let mut limiter = defaults["rate_limiter"].clone();
    limiter["id"] = json!("limiter");
    limiter["kind"] = json!("rate_limiter");
    limiter["rate_per_s"] = json!(1);
    limiter["burst"] = json!(1);
    limiter["retry_after_ms"] = json!(20);
    let mut design = common::edge_design(&[cdn, limiter]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(100);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"none"}});
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    let retries = r#"retries_total{box="buyers"}"#;
    for (patience, expected) in [(250, [0, 7]), (270, [0, 7])] {
        traffic["buyers"]["patience_ms"] = json!(patience);
        let mut req = flow_request(design.clone(), traffic.clone(), 1_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [abandoned, retries].into_iter().zip(expected) {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "Exact {patience} {label}"
            );
            assert_eq!(total(&flow, label), expected, "Flow {patience} {label}");
        }
    }
}

#[test]
fn flow_lottery_filter_reduces_bot_orders() {
    let scenario = scenario_file("snkrs-draw-mini");
    let mut design = preset("10-lottery");
    let with_filter = run_flow(&flow_request(design.clone(), scenario.clone(), 60_000));
    common::drop_box(&mut design, "filter");
    common::push_link(&mut design, "buyers", "limiter", "http");
    common::push_link(&mut design, "bots", "limiter", "http");
    let without_filter = run_flow(&flow_request(design, scenario, 60_000));
    let bot_orders = r#"bot_orders_confirmed_total{sku="sku-0"}"#;
    assert!(total(&with_filter, bot_orders) > 0);
    assert!(total(&with_filter, bot_orders) < total(&without_filter, bot_orders));
    for run in [&with_filter, &without_filter] {
        let issued = total(run, r#"tokens_issued_total{box="lottery",who="human"}"#)
            + total(run, r#"tokens_issued_total{box="lottery",who="bot"}"#);
        // Human and bot counters round their cohort mass separately.
        assert!((599..=600).contains(&issued));
        assert!(total(run, CONFIRMED).abs_diff(500) <= 1);
        assert!(
            run.buckets
                .iter()
                .filter(|b| b.end_ns <= 10_000_000_000)
                .all(|b| !b.counters.contains_key(CONFIRMED))
        );
    }
}

#[test]
fn flow_lottery_rechecks_queued_human_and_bot_tokens_at_checkout() {
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":20,
        "dedupe":true, "token_ttl_ms":40, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let bots = json!({
        "count":4, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
        "attempts_per_account":1, "gap":{"kind":"constant","ns":0}, "solve_prob":1.0,
        "adapt":true
    });
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    let (mut design, traffic) =
        common::with_bots(common::edge_design(&[draw]), traffic, "lottery", bots);
    common::drop_box(&mut design, "pay");
    common::set_box(&mut design, "checkout", "/replicas", json!(1));
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(1));
    common::set_box(
        &mut design,
        "checkout",
        "/app_time",
        json!({"kind":"constant","ns":100_000_000}),
    );
    let blocked = r#"requests_total{box="checkout",outcome="blocked"}"#;
    let bot_blocked = r#"requests_total{box="bots",outcome="blocked"}"#;
    for (verify, expected) in [(true, 11), (false, 0)] {
        common::set_box(&mut design, "lottery", "/verify_at_checkout", json!(verify));
        let mut req = flow_request(design.clone(), traffic.clone(), 3_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert_eq!(exact.counters.get(blocked).copied().unwrap_or(0), expected);
        assert_eq!(exact.counters[CONFIRMED], 12 - expected);
        assert!(total(&flow, blocked).abs_diff(expected) <= u64::from(verify));
        assert!(total(&flow, CONFIRMED).abs_diff(12 - expected) <= 1);
        let expected_bot = exact.counters.get(bot_blocked).copied().unwrap_or(0);
        assert!(total(&flow, bot_blocked).abs_diff(expected_bot) <= u64::from(verify));
        if verify {
            assert!(expected_bot >= 3);
            assert!(total(&flow, bot_blocked) >= 3);
        }
    }
}

#[test]
fn flow_lottery_winner_retry_respects_token_expiry_not_patience() {
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":4,
        "dedupe":true, "token_ttl_ms":80, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let mut design = common::edge_design(&[draw]);
    common::drop_box(&mut design, "pay");
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(
        &mut design,
        "checkout",
        "/app_time",
        json!({"kind":"constant","ns":130_000_000}),
    );
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(50);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":120}});
    for (ttl, patience, expired, retries, prefixed) in [
        (80, None, 4, 4, false),
        (400, None, 0, 4, false),
        (400, Some(250), 0, 4, false), // patience never cuts a retry
        (400, Some(300), 0, 4, false),
        (400, Some(250), 0, 4, true),
        (400, Some(300), 0, 4, true),
    ] {
        let mut design = design.clone();
        if prefixed {
            design["links"][0]["to"] = json!("limiter");
            common::push_box(
                &mut design,
                json!({
                    "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
                    "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
                    "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":30_000_000}
                }),
            );
            common::push_box(
                &mut design,
                json!({
                    "id":"backend", "kind":"cache_kv", "flavor":"valkey",
                    "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
                    "strategy":{"kind":"lua_reservation"}
                }),
            );
            common::push_link(&mut design, "limiter", "lottery", "http");
            common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
        }
        common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(ttl));
        let mut traffic = traffic.clone();
        if let Some(ms) = patience {
            traffic["buyers"]["patience_ms"] = json!(ms);
        }
        let mut req = flow_request(design, traffic, 400);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (
                r#"requests_total{box="lottery",outcome="token_expired"}"#,
                expired,
            ),
            (r#"requests_total{box="buyers",outcome="blocked"}"#, expired),
            (
                r#"requests_total{box="lottery",outcome="pass"}"#,
                4 + retries - expired,
            ),
            (r#"retries_total{box="buyers"}"#, retries),
            (r#"abandoned_total{box="buyers"}"#, 4 - retries),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "TTL {ttl}, prefixed {prefixed}, patience {patience:?}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "TTL {ttl}, prefixed {prefixed}, patience {patience:?}: {label} = {}",
                total(&flow, label)
            );
        }
    }
}

#[test]
fn flow_lottery_routes_winners_through_downstream_limiters() {
    let mut draw = json!({
        "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":4,
        "token_ttl_ms":150,"dedupe":true,"verify_at_checkout":true,
        "notify":{"kind":"constant","ns":10_000_000}
    });
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let delayed = r#"requests_total{box="limiter",outcome="delayed"}"#;
    let throttled = r#"requests_total{box="limiter",outcome="throttled"}"#;
    let expired = r#"requests_total{box="lottery",outcome="token_expired"}"#;
    let checkout_blocked = r#"requests_total{box="checkout",outcome="blocked"}"#;
    for (algorithm, burst, verify, expected) in [
        ("fixed_window", 1, true, [2, 0, 5, 2, 0, 2]),
        ("leaky_bucket", 3, true, [1, 3, 0, 0, 2, 2]),
        ("leaky_bucket", 3, false, [1, 3, 0, 0, 0, 4]),
    ] {
        draw["verify_at_checkout"] = json!(verify);
        let limiter = json!({
            "id":"limiter","kind":"rate_limiter","algorithm":algorithm,
            "scope":{"kind":"global"},"rate_per_s":10,"burst":burst,"window_ms":100,
            "retry_after_ms":100,"on_backend_down":"fail_open","backend_rtt":{"kind":"constant","ns":0}
        });
        let mut design = common::edge_design(&[draw.clone(), limiter]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["retry"] = json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":100}});
        traffic["buyers"]["timeout_ms"] = json!(500);
        let mut req = flow_request(design, traffic, 600);
        req.options.bucket_ms = 1;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            allowed,
            delayed,
            throttled,
            expired,
            checkout_blocked,
            CONFIRMED,
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact {algorithm}, verify {verify}: {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                count,
                "Flow {algorithm}, verify {verify}: {metric}"
            );
        }
    }
}

#[test]
fn flow_checkout_verifies_tokens_when_one_route_bypasses_the_lottery() {
    for (buyers_draw, verify, bot_attempts, shared_suffix, expected) in [
        (true, true, 1, false, [4, 4, 0, 2, 0, 2, 4]),
        (true, false, 1, false, [4, 4, 0, 0, 0, 0, 6]),
        (false, true, 1, false, [2, 0, 2, 4, 4, 0, 2]),
        (false, false, 1, false, [2, 0, 2, 0, 0, 0, 6]),
        (true, true, 3, false, [4, 4, 0, 4, 0, 4, 4]), // one blocked send per account
        (true, true, 1, true, [4, 4, 0, 2, 0, 2, 4]),
        (false, true, 1, true, [2, 0, 2, 8, 8, 0, 2]),
    ] {
        let draw = json!({
            "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":4,
            "token_ttl_ms":150,"dedupe":true,"verify_at_checkout":verify,
            "notify":{"kind":"constant","ns":10_000_000}
        });
        let mut edges = vec![draw];
        if shared_suffix {
            edges.push(json!({
                "id":"limiter","kind":"rate_limiter","algorithm":"token_bucket",
                "scope":{"kind":"global"},"rate_per_s":1000,"burst":100,"window_ms":100,
                "retry_after_ms":100,"on_backend_down":"fail_open","backend_rtt":{"kind":"constant","ns":0}
            }));
        }
        let bypass = if shared_suffix { "limiter" } else { "lb" };
        let mut design = common::edge_design(&edges);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        if !buyers_draw {
            let links = design["links"].as_array_mut().unwrap();
            links
                .iter_mut()
                .find(|link| link["from"] == "buyers" && link["role"] == "http")
                .unwrap()["to"] = json!(bypass);
        }
        let mut traffic = scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["sale"] = json!({"start_ms":5,"clock_skew_max_ms":0});
        if shared_suffix && !buyers_draw {
            traffic["buyers"]["double_click_prob"] = json!(1.0);
            traffic["buyers"]["double_click_delay"] = json!({"kind":"constant","ns":10_000_000});
        }
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            if buyers_draw { bypass } else { "lottery" },
            json!({
                "count":2,"accounts_per_bot":if bot_attempts > 1 { 2 } else { 1 },
                "arrival":{"kind":"uniform","window_ms":1},"attempts_per_account":bot_attempts,
                "gap":{"kind":"constant","ns":10_000_000},"solve_prob":1.0,"adapt":bot_attempts == 1
            }),
        );
        let mut req = flow_request(design, traffic, 500);
        req.options.bucket_ms = 1;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            r#"entries_total{box="lottery"}"#,
            r#"tokens_issued_total{box="lottery",who="human"}"#,
            r#"tokens_issued_total{box="lottery",who="bot"}"#,
            r#"requests_total{box="checkout",outcome="blocked"}"#,
            r#"requests_total{box="buyers",outcome="blocked"}"#,
            r#"requests_total{box="bots",outcome="blocked"}"#,
            CONFIRMED,
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact buyers draw {buyers_draw}, verify {verify}: {metric}"
            );
            if metric == CONFIRMED {
                let confirmed = flow.engine.model().facts().confirmed;
                assert!(
                    (confirmed - count as f64).abs() < 0.001,
                    "Flow buyers draw {buyers_draw}, verify {verify}: confirmed {confirmed}"
                );
            } else {
                assert_eq!(
                    total(&flow, metric),
                    count,
                    "Flow buyers draw {buyers_draw}, verify {verify}, bot attempts {bot_attempts}: {metric}"
                );
            }
        }
    }
}

#[test]
fn flow_lottery_cdn_preserves_winners_across_origin_fetches() {
    let mut draw = json!({
        "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":4,
        "token_ttl_ms":150,"dedupe":true,"verify_at_checkout":true,
        "notify":{"kind":"constant","ns":10_000_000}
    });
    let mut cdn = testdata("flashsale/box-defaults.json")["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["edge_time"] = json!({"kind":"constant","ns":5_000_000});
    cdn["origin_concurrency"] = json!(2);
    for (cdn_first, origin_ms, cacheable, collapsing, verify, expected) in [
        (true, 20, true, true, true, [1, 1, 3, 4, 4, 0, 4, 4, 0]),
        (true, 60, true, true, true, [1, 1, 3, 0, 0, 4, 0, 0, 0]),
        (false, 60, true, true, true, [1, 1, 3, 0, 4, 0, 4, 4, 0]),
        (false, 150, true, true, true, [1, 1, 3, 0, 4, 0, 4, 0, 4]),
        (false, 150, true, true, false, [1, 1, 3, 0, 4, 0, 4, 4, 0]),
        (false, 60, false, true, true, [4, 1, 3, 0, 4, 0, 4, 2, 2]),
        (false, 60, false, false, true, [4, 4, 0, 0, 4, 0, 4, 4, 0]),
    ] {
        draw["verify_at_checkout"] = json!(verify);
        cdn["origin_time"] = json!({"kind":"constant","ns":origin_ms * 1_000_000});
        cdn["cacheable"] = json!(cacheable);
        cdn["collapsing"] = json!(collapsing);
        let edges = if cdn_first {
            [cdn.clone(), draw.clone()]
        } else {
            [draw.clone(), cdn.clone()]
        };
        let mut design = common::edge_design(&edges);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["sale"] = json!({"start_ms":5,"clock_skew_max_ms":0});
        let mut req = flow_request(design, traffic, 500);
        req.options.bucket_ms = 1;
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = run_flow(&req);
        let case = format!(
            "CDN first {cdn_first}, origin {origin_ms}, cacheable {cacheable}, collapsing {collapsing}, verify {verify}"
        );
        for (metric, count) in [
            r#"origin_fetches_total{box="cdn"}"#,
            r#"requests_total{box="cdn",outcome="miss"}"#,
            r#"requests_total{box="cdn",outcome="collapsed"}"#,
            r#"requests_total{box="cdn",outcome="hit"}"#,
            r#"entries_total{box="lottery"}"#,
            r#"requests_total{box="lottery",outcome="not_selected"}"#,
            r#"requests_total{box="lottery",outcome="pass"}"#,
            CONFIRMED,
            r#"requests_total{box="checkout",outcome="blocked"}"#,
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact {case}: {metric}"
            );
            assert_eq!(total(&flow, metric), count, "Flow {case}: {metric}");
        }
    }
}

#[test]
fn flow_lottery_cdn_keeps_bot_requests_out_of_the_sale_page_cache() {
    let draw = json!({
        "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":6,
        "token_ttl_ms":150,"dedupe":true,"verify_at_checkout":true,
        "notify":{"kind":"constant","ns":10_000_000}
    });
    let mut cdn = testdata("flashsale/box-defaults.json")["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["edge_time"] = json!({"kind":"constant","ns":5_000_000});
    for (cdn_first, origin_ms, bot_passes, blocked, orders) in
        [(true, 20, 4, 0, 6), (false, 150, 2, 4, 2)]
    {
        cdn["origin_time"] = json!({"kind":"constant","ns":origin_ms * 1_000_000});
        let (edges, first) = if cdn_first {
            ([cdn.clone(), draw.clone()], "cdn")
        } else {
            ([draw.clone(), cdn.clone()], "lottery")
        };
        let mut design = common::edge_design(&edges);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["sale"] = json!({"start_ms":5,"clock_skew_max_ms":0});
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            first,
            json!({
                "count":2,"accounts_per_bot":1,"arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":1,"gap":{"kind":"constant","ns":1_000_000},
                "solve_prob":1.0,"adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 500);
        req.options.bucket_ms = 1;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            (r#"origin_fetches_total{box="cdn"}"#, 1),
            (r#"requests_total{box="cdn",outcome="pass"}"#, bot_passes),
            (
                r#"requests_total{box="checkout",outcome="blocked"}"#,
                blocked,
            ),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, 2),
            (CONFIRMED, orders),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact CDN first {cdn_first}: {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                count,
                "Flow CDN first {cdn_first}: {metric}"
            );
        }
    }
}

#[test]
fn flow_lottery_and_waiting_room_preserve_winners_and_sessions() {
    let draw = json!({
        "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":4,
        "token_ttl_ms":150,"dedupe":true,"verify_at_checkout":true,
        "notify":{"kind":"constant","ns":10_000_000}
    });
    let mut room = common::testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["session_ms"] = json!(25);
    for (room_first, outflow, expected) in [
        (true, 10_000, [8, 4, 0, 4, 4, 0, 4]),
        (true, 10, [4, 0, 4, 0, 0, 0, 0]),
        (false, 10, [4, 4, 0, 4, 1, 3, 0]),
    ] {
        room["outflow_per_s"] = json!(outflow);
        let edges = if room_first {
            [room.clone(), draw.clone()]
        } else {
            [draw.clone(), room.clone()]
        };
        let mut design = common::edge_design(&edges);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["sale"] = json!({"start_ms":5,"clock_skew_max_ms":0});
        let mut req = flow_request(design, traffic, 550);
        req.options.bucket_ms = 1;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            r#"admitted_total{box="room"}"#,
            r#"entries_total{box="lottery"}"#,
            r#"requests_total{box="lottery",outcome="not_selected"}"#,
            r#"requests_total{box="lottery",outcome="pass"}"#,
            CONFIRMED,
            r#"requests_total{box="checkout",outcome="blocked"}"#,
            r#"sessions_expired_total{box="room"}"#,
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(exact.counters.get(metric).copied().unwrap_or(0), count);
            assert_eq!(
                total(&flow, metric),
                count,
                "room first {room_first}, outflow {outflow}: {metric}"
            );
        }
    }
}

#[test]
fn flow_waiting_room_checks_queued_bot_winners_once() {
    let mut draw = json!({
        "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":4,
        "token_ttl_ms":150,"dedupe":true,"verify_at_checkout":true,
        "notify":{"kind":"constant","ns":10_000_000}
    });
    let room = json!({
        "id":"room","kind":"waiting_room","mode":"fifo","outflow_per_s":10,
        "max_active":4,"datacenters":1,"poll_ms":100,"sync_ms":10,
        "verify_at_checkout":true,"session_ms":20
    });
    for (verify, blocked, orders) in [(true, 3, 1), (false, 0, 4)] {
        draw["verify_at_checkout"] = json!(verify);
        let mut design = common::edge_design(&[draw.clone(), room.clone()]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(1, 100, 1);
        traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":1_000_000_000});
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["sale"] = json!({"start_ms":5,"clock_skew_max_ms":0});
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "lottery",
            json!({
                "count":4,"accounts_per_bot":1,"arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":1,"gap":{"kind":"constant","ns":1_000_000},
                "solve_prob":1.0,"adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 550);
        req.options.bucket_ms = 1;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            (r#"admitted_total{box="room"}"#, 4),
            (
                r#"requests_total{box="checkout",outcome="blocked"}"#,
                blocked,
            ),
            (r#"requests_total{box="bots",outcome="blocked"}"#, blocked),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, orders),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact, verify {verify}: {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                count,
                "Flow, verify {verify}: {metric}"
            );
        }
    }
}

#[test]
fn flow_lottery_claims_checkout_after_downstream_transit() {
    let draw = json!({
        "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":4,
        "token_ttl_ms":200,"dedupe":true,"verify_at_checkout":true,
        "notify":{"kind":"constant","ns":10_000_000}
    });
    let limiter = json!({
        "id":"limiter","kind":"rate_limiter","algorithm":"token_bucket",
        "scope":{"kind":"per_client"},"rate_per_s":100,"burst":1,"window_ms":100,
        "on_backend_down":"fail_open","backend_rtt":{"kind":"constant","ns":0}
    });
    let mut design = common::edge_design(&[draw, limiter]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(
        &mut design,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    common::push_box(
        &mut design,
        json!({
            "id":"backend","kind":"cache_kv","flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    let mut traffic = scenario(4, 100, 1);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":10}});
    traffic["buyers"]["timeout_ms"] = json!(30);
    traffic["faults"] = json!([{"at_ms":55,"target":"ratelimit_backend",
        "kind":{"kind":"latency","duration_ms":15,"latency_ms":70}}]);
    for (idempotent, confirmations) in [(true, 4), (false, 8)] {
        common::set_box(&mut design, "checkout", "/idempotency", json!(idempotent));
        let mut req = flow_request(design.clone(), traffic.clone(), 400);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            (r#"requests_total{box="limiter",outcome="allowed"}"#, 8),
            (r#"requests_total{box="buyers",outcome="timeout"}"#, 4),
            (r#"retries_total{box="buyers"}"#, 4),
        ] {
            assert_eq!(
                exact.counters[metric], count,
                "Exact idempotent {idempotent}: {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                count,
                "Flow idempotent {idempotent}: {metric}"
            );
        }
        assert_eq!(exact.counters[CONFIRMED], confirmations);
        let confirmed = flow.engine.model().facts().confirmed;
        assert!(
            (confirmed - confirmations as f64).abs() < 0.001,
            "Flow idempotent {idempotent}: confirmed mass {confirmed}"
        );
        for buckets in [&exact.buckets, &flow.buckets] {
            let first = buckets
                .iter()
                .find(|bucket| bucket.counters.contains_key(CONFIRMED));
            assert_eq!(first.map(|bucket| bucket.start_ns), Some(100_000_000));
        }
    }
}

#[test]
fn flow_lottery_screens_humans_and_bots_after_the_draw() {
    let draw = json!({
        "id":"lottery","kind":"lottery","entry_window_ms":50,"tokens":4,
        "token_ttl_ms":150,"dedupe":true,"verify_at_checkout":true,
        "notify":{"kind":"constant","ns":10_000_000}
    });
    for (tarpit_ms, confirmations, bot_confirmed, checkout_blocked, first_order_ns) in [
        (None, 2, 0, 0, Some(60_000_000)),
        (Some(90), 4, 2, 0, Some(150_000_000)),
        (Some(160), 0, 0, 4, None),
    ] {
        let tarpit = tarpit_ms.is_some();
        let filter = json!({
            "id":"filter","kind":"bot_filter","detect_prob":1.0,
            "false_positive_prob":if tarpit { 1.0 } else { 0.0 },
            "inspect_time":{"kind":"constant","ns":0},
            "action":tarpit_ms.map_or_else(
                || json!({"kind":"deny"}),
                |ms| json!({"kind":"tarpit","delay_ms":ms}),
            )
        });
        let mut design = common::edge_design(&[draw.clone(), filter]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(2, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "lottery",
            json!({
                "count":2,"accounts_per_bot":1,"arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":1,"gap":{"kind":"constant","ns":0},"solve_prob":1.0,"adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 400);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            (r#"requests_total{box="lottery",outcome="pass"}"#, 4),
            (
                r#"requests_total{box="filter",outcome="deny"}"#,
                if tarpit { 0 } else { 2 },
            ),
            (
                r#"requests_total{box="filter",outcome="tarpit"}"#,
                if tarpit { 4 } else { 0 },
            ),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, bot_confirmed),
            (
                r#"requests_total{box="checkout",outcome="blocked"}"#,
                checkout_blocked,
            ),
            (CONFIRMED, confirmations),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact tarpit {tarpit_ms:?}: {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                count,
                "Flow tarpit {tarpit_ms:?}: {metric}"
            );
        }
        for buckets in [&exact.buckets, &flow.buckets] {
            let first = buckets
                .iter()
                .find(|bucket| bucket.counters.contains_key(CONFIRMED));
            assert_eq!(first.map(|bucket| bucket.start_ns), first_order_ns);
        }
    }
}

#[test]
fn flow_lottery_retry_from_a_limiter_must_enter_before_selection() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_closed", "backend_rtt":{"kind":"constant","ns":0}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":4,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let mut design = common::edge_design(&[limiter, draw]);
    common::drop_box(&mut design, "pay");
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":200}});
    for (window, down_at, selected) in [(100, 0, 0), (250, 0, 4), (100, 90, 4)] {
        traffic["faults"] = json!([{"at_ms":down_at,"target":"ratelimit_backend","kind":{
            "kind":"down","duration_ms":50
        }}]);
        common::set_box(&mut design, "lottery", "/entry_window_ms", json!(window));
        let mut req = flow_request(design.clone(), traffic.clone(), 800);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (
                r#"tokens_issued_total{box="lottery",who="human"}"#,
                selected,
            ),
            (
                r#"requests_total{box="lottery",outcome="not_selected"}"#,
                4 - selected,
            ),
            (r#"retries_total{box="buyers"}"#, 4),
            (CONFIRMED, selected),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "window {window}, fault at {down_at}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "window {window}, fault at {down_at}: {label} = {}",
                total(&flow, label)
            );
        }
    }
}

#[test]
fn flow_lottery_notifications_revisit_the_prefix_without_rescreening_winners() {
    let filter = json!({
        "id":"filter", "kind":"bot_filter", "detect_prob":0.5, "false_positive_prob":0.25,
        "inspect_time":{"kind":"constant","ns":15_000_000}, "action":{"kind":"deny"}
    });
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":1000, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":10_000_000}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":200,
        "dedupe":true, "token_ttl_ms":20, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let bots = json!({
        "count":40, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
        "attempts_per_account":1, "gap":{"kind":"constant","ns":0}, "solve_prob":1.0,
        "adapt":true
    });
    let mut traffic = scenario(80, 200, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    let (mut design, traffic) = common::with_bots(
        common::edge_design(&[filter, limiter, draw]),
        traffic,
        "filter",
        bots,
    );
    common::drop_box(&mut design, "pay");
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    let entries = r#"entries_total{box="lottery"}"#;
    let screened = r#"requests_total{box="filter",outcome="pass"}"#;
    let rate_allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let passed = r#"requests_total{box="lottery",outcome="pass"}"#;
    let expired = r#"requests_total{box="lottery",outcome="token_expired"}"#;
    for ttl in [20, 300] {
        common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(ttl));
        let mut req = flow_request(design.clone(), traffic.clone(), 800);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (counters, tolerance) in [(&flow.counters, 1), (&exact.counters, 0)] {
            let entries = counters[entries];
            let count = |label| counters.get(label).copied().unwrap_or(0);
            assert!(entries > 0);
            assert!(count(screened).abs_diff(2 * entries) <= tolerance);
            assert!(count(rate_allowed).abs_diff(2 * entries) <= tolerance);
            let (present, absent) = if ttl == 20 {
                (expired, passed)
            } else {
                (passed, expired)
            };
            assert!(count(present).abs_diff(entries) <= tolerance);
            assert_eq!(count(absent), 0);
        }
    }
}

#[test]
fn flow_lottery_winners_keep_their_tarpit_screening() {
    let filter = json!({
        "id":"filter", "kind":"bot_filter", "detect_prob":0.5, "false_positive_prob":0.25,
        "inspect_time":{"kind":"constant","ns":5_000_000},
        "action":{"kind":"tarpit","delay_ms":60}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":200,
        "dedupe":true, "token_ttl_ms":30, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let bots = json!({
        "count":40, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
        "attempts_per_account":1, "gap":{"kind":"constant","ns":0}, "solve_prob":1.0,
        "adapt":true
    });
    let mut traffic = scenario(80, 200, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    let (mut design, traffic) = common::with_bots(
        common::edge_design(&[filter, draw]),
        traffic,
        "filter",
        bots,
    );
    common::drop_box(&mut design, "pay");
    let passed = r#"requests_total{box="lottery",outcome="pass"}"#;
    let expired = r#"requests_total{box="lottery",outcome="token_expired"}"#;
    let filter_pass = r#"requests_total{box="filter",outcome="pass"}"#;
    let tarpitted = r#"requests_total{box="filter",outcome="tarpit"}"#;
    let entries = r#"entries_total{box="lottery"}"#;
    for (window, retry) in [(40, false), (100, false), (40, true)] {
        let mut traffic = traffic.clone();
        common::set_box(&mut design, "lottery", "/entry_window_ms", json!(window));
        if retry {
            common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(400));
            common::set_box(&mut design, "checkout", "/threads_per_replica", json!(128));
            common::set_box(
                &mut design,
                "checkout",
                "/app_time",
                json!({"kind":"constant","ns":150_000_000}),
            );
            traffic["buyers"]["timeout_ms"] = json!(100);
            traffic["buyers"]["retry"] =
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":30}});
        }
        let mut req = flow_request(design.clone(), traffic, 600);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (counters, tolerance) in [(&flow.counters, 1), (&exact.counters, 0)] {
            let count = |label| counters.get(label).copied().unwrap_or(0);
            let expired_orders = count(expired);
            assert!(count(passed) > 0);
            if retry {
                let humans = count(r#"tokens_issued_total{box="lottery",who="human"}"#);
                let retries = count(r#"retries_total{box="buyers"}"#);
                assert!(retries.abs_diff(humans) <= tolerance);
                assert!(count(passed).abs_diff(count(entries) + retries) <= tolerance);
                assert!(count(filter_pass).abs_diff(count(entries) + count(passed)) <= tolerance);
                assert_eq!(expired_orders, 0);
                continue;
            }
            assert!(count(filter_pass).abs_diff(2 * count(passed)) <= tolerance);
            assert!((count(passed) + expired_orders).abs_diff(count(entries)) <= tolerance);
            if window == 40 {
                assert_eq!(expired_orders, 0);
            } else {
                assert!(expired_orders > 0);
                assert!(count(tarpitted).abs_diff(2 * expired_orders) <= tolerance);
            }
        }
    }
}

#[test]
fn flow_lottery_attempt_deadlines_include_all_upstream_delays() {
    let filter = json!({
        "id":"filter", "kind":"bot_filter", "detect_prob":0.0, "false_positive_prob":1.0,
        "inspect_time":{"kind":"constant","ns":0},
        "action":{"kind":"tarpit","delay_ms":120}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":200, "tokens":4,
        "dedupe":true, "token_ttl_ms":100, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":1000, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let mut design = common::edge_design(&[filter, limiter, draw]);
    common::drop_box(&mut design, "pay");
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(
        &mut design,
        "checkout",
        "/app_time",
        json!({"kind":"constant","ns":30_000_000}),
    );
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(50);
    let timeout = r#"requests_total{box="buyers",outcome="timeout"}"#;
    for (delay, rtt, ttl, timeouts, confirmed) in [
        (120, 0, 100, 8, 0),
        (120, 0, 1000, 8, 4),
        (25, 30, 45, 8, 0),
        (10, 20, 1000, 4, 4),
    ] {
        common::set_box(&mut design, "filter", "/action/delay_ms", json!(delay));
        common::set_box(
            &mut design,
            "limiter",
            "/backend_rtt/ns",
            json!(rtt * 1_000_000),
        );
        common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(ttl));
        let mut req = flow_request(design.clone(), traffic.clone(), 600);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (r#"entries_total{box="lottery"}"#, 4),
            (
                r#"requests_total{box="lottery",outcome="token_expired"}"#,
                4 - confirmed,
            ),
            (r#"requests_total{box="buyers",outcome="blocked"}"#, 0),
            (timeout, timeouts),
            (CONFIRMED, confirmed),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "delay {delay}, TTL {ttl}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "delay {delay}, TTL {ttl}: {label} = {}",
                total(&flow, label)
            );
        }
        let expected_ticks: &[u64] = if timeouts == 8 { &[50, 250] } else { &[250] };
        for buckets in [&flow.buckets, &exact.buckets] {
            let seen: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(timeout))
                .map(|b| b.start_ns / 1_000_000)
                .collect();
            assert_eq!(seen, expected_ticks, "delay {delay}, TTL {ttl}");
        }
    }
}

#[test]
fn flow_lottery_counts_each_buyer_once_across_overlapping_visits() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":500, "tokens":20,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let mut design = common::edge_design(&[limiter, draw]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000},
            "script_time":{"kind":"constant","ns":50_000}, "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":20,"latency_ms":120
    }}]);
    let entered = r#"requests_total{box="lottery",outcome="entered"}"#;
    for click in [false, true] {
        let mut traffic = traffic.clone();
        if click {
            traffic["buyers"]["double_click_prob"] = json!(1.0);
            traffic["buyers"]["double_click_delay"] = json!({"kind":"constant","ns":30_000_000});
        } else {
            traffic["buyers"]["timeout_ms"] = json!(50);
            traffic["buyers"]["retry"] =
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":10}});
        }
        let mut req = flow_request(design.clone(), traffic, 900);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (entered, 8),
            (r#"entries_total{box="lottery"}"#, 4),
            (r#"tokens_issued_total{box="lottery",who="human"}"#, 4),
            (CONFIRMED, 4),
        ] {
            assert_eq!(
                exact.counters[label], expected,
                "double-click {click}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= 1,
                "double-click {click}: {label} = {}",
                total(&flow, label)
            );
        }
        let first_entry = if click { 30 } else { 60 };
        for buckets in [&flow.buckets, &exact.buckets] {
            let first = buckets
                .iter()
                .find(|b| b.counters.contains_key(entered))
                .unwrap();
            assert_eq!(first.start_ns / 1_000_000, first_entry);
        }
    }
    common::set_box(&mut design, "limiter", "/scope/kind", json!("global"));
    common::set_box(&mut design, "limiter", "/burst", json!(2));
    traffic.as_object_mut().unwrap().remove("faults");
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":200}});
    let mut req = flow_request(design, traffic, 950);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for label in [entered, r#"entries_total{box="lottery"}"#, CONFIRMED] {
        assert_eq!(exact.counters[label], 4);
        assert!(
            total(&flow, label).abs_diff(4) <= 1,
            "{label}: {}",
            total(&flow, label)
        );
    }
}

#[test]
fn flow_lottery_prefixed_winner_revisits_keep_checkout_ownership() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":4,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":100_000_000}
    });
    let mut design = common::edge_design(&[limiter, draw]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    for (click, ttl, fault_at, passes, expired, first_order) in [
        (Some(150), 500, None, 8, 0, 150),
        (Some(250), 500, None, 8, 0, 200),
        (Some(150), 80, None, 4, 4, 150),
        (Some(250), 120, None, 4, 4, 200),
        (Some(30), 500, Some(0), 8, 0, 120),
        (None, 500, Some(190), 8, 0, 260),
    ] {
        let mut design = design.clone();
        common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(ttl));
        let mut traffic = scenario(if fault_at.is_some() { 4 } else { 8 }, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        if let Some(click) = click {
            traffic["buyers"]["double_click_prob"] = json!(1.0);
            traffic["buyers"]["double_click_delay"] =
                json!({"kind":"constant","ns":click * 1_000_000});
        } else {
            traffic["buyers"]["retry"] =
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":10}});
        }
        if let Some(at_ms) = fault_at {
            traffic["buyers"]["timeout_ms"] = json!(50);
            traffic["faults"] = json!([{"at_ms":at_ms,"target":"ratelimit_backend","kind":{
                "kind":"latency","duration_ms":20,"latency_ms":120
            }}]);
        }
        let mut req = flow_request(design, traffic, 600);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (r#"requests_total{box="lottery",outcome="pass"}"#, passes),
            (
                r#"requests_total{box="lottery",outcome="token_expired"}"#,
                expired,
            ),
            (
                r#"requests_total{box="lottery",outcome="not_selected"}"#,
                if fault_at.is_some() { 0 } else { 4 },
            ),
            (
                r#"requests_total{box="buyers",outcome="timeout"}"#,
                if fault_at.is_some() { 4 } else { 0 },
            ),
            (
                r#"retries_total{box="buyers"}"#,
                if click.is_none() { 4 } else { 0 },
            ),
            (CONFIRMED, 4),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "click {click:?}, TTL {ttl}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "click {click:?}, TTL {ttl}: {label} = {}",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let first = buckets
                .iter()
                .find(|b| b.counters.contains_key(CONFIRMED))
                .unwrap();
            assert_eq!(first.start_ns / 1_000_000, first_order);
        }
    }
}

#[test]
fn flow_lottery_bot_deadline_spans_edge_and_checkout() {
    for (delay_at, app_ms, ttl, threads, timeout_at, ok) in [
        // 70 ms limiter RTT + app + the stock and key-write transactions + the hot-row queue of
        // four bots: app 20 puts the last reply ~at the 100 ms deadline, 15 fits with room (rows 1, 6)
        (None, 15, 500, 64, None, 4),
        (None, 60, 500, 64, Some(220), 0),
        (None, 60, 500, 1, Some(220), 0),
        (Some(110), 20, 500, 64, Some(220), 0),
        (Some(110), 20, 140, 64, Some(220), 0),
        (Some(0), 15, 500, 64, Some(100), 4),
    ] {
        let before_draw = delay_at == Some(0);
        let entry_window = if before_draw { 250 } else { 100 };
        let limiter = json!({
            "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
            "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
            "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":70_000_000}
        });
        let draw = json!({
            "id":"lottery", "kind":"lottery", "entry_window_ms":entry_window, "tokens":5,
            "dedupe":true, "token_ttl_ms":ttl, "verify_at_checkout":true,
            "notify":{"kind":"constant","ns":20_000_000}
        });
        let mut design = common::edge_design(&[limiter, draw]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/threads_per_replica",
            json!(threads),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant","ns":app_ms * 1_000_000}),
        );
        common::push_box(
            &mut design,
            json!({
                "id":"backend", "kind":"cache_kv", "flavor":"valkey",
                "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
                "strategy":{"kind":"lua_reservation"}
            }),
        );
        common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
        let mut traffic = scenario(1, 100, 1);
        traffic["buyers"]["timeout_ms"] = json!(100);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        if let Some(at_ms) = delay_at {
            traffic["faults"] = json!([{"at_ms":at_ms,"target":"ratelimit_backend","kind":{
                "kind":"latency","duration_ms":20,"latency_ms":120
            }}]);
        }
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "limiter",
            json!({
                "count":4, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":1, "gap":{"kind":"constant","ns":0}, "solve_prob":1.0,
                "adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 1000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let timeout = r#"requests_total{box="bots",outcome="timeout"}"#;
        for (label, expected) in [
            (timeout, if timeout_at.is_some() { 4 } else { 0 }),
            (
                r#"requests_total{box="bots",outcome="entered"}"#,
                if before_draw { 0 } else { 4 },
            ),
            (r#"requests_total{box="bots",outcome="ok"}"#, ok),
            (r#"requests_total{box="bots",outcome="blocked"}"#, 0),
            (r#"tokens_issued_total{box="lottery",who="bot"}"#, 4),
            (r#"entries_total{box="lottery"}"#, 5),
            (
                r#"requests_total{box="lottery",outcome="token_expired"}"#,
                if ttl == 140 { 5 } else { 0 },
            ),
            (
                r#"bot_orders_confirmed_total{sku="sku-0"}"#,
                if ttl == 140 { 0 } else { 4 },
            ),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "fault {delay_at:?}, app {app_ms}, TTL {ttl}, threads {threads}: Exact {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "fault {delay_at:?}, app {app_ms}, TTL {ttl}, threads {threads}: Flow {label} = {}",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let first = buckets.iter().find(|b| b.counters.contains_key(timeout));
            assert_eq!(first.map(|b| b.start_ns / 1_000_000), timeout_at);
        }
    }
}

#[test]
fn flow_lottery_bot_accounts_retry_and_advance_on_results() {
    // Each bot's second account sends 10 ms after its first, whatever the first was answered.
    for (prefix, active_ticks, physical_entries, unique_entries, issued) in [
        // all 8 accounts time out and retry 10 ms later; the late originals enter again
        ("delayed original", &[60, 70][..], 17, 9, 8),
        // a 429's 40 ms Retry-After replaces the 10 ms backoff
        ("backend down", &[40, 50][..], 8, 8, 8),
        // first accounts retry at 40 ms into the outage and stop; second ones retry at 50 ms
        ("retry cap", &[50][..], 4, 4, 4),
        // the 70 ms tarpit lets both accounts enter before the 120 ms window closes
        ("tarpit", &[70, 80][..], 9, 9, 8),
        ("deny", &[][..], 1, 1, 0),
    ] {
        let mut traffic = scenario(1, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        let filter = matches!(prefix, "tarpit" | "deny");
        let route = if filter {
            traffic["buyers"]["timeout_ms"] = json!(100);
            let action = if prefix == "tarpit" {
                json!({"kind":"tarpit","delay_ms":70})
            } else {
                json!({"kind":"deny"})
            };
            json!({
                "id":"prefix", "kind":"bot_filter", "false_positive_prob":0.0,
                "detect_prob":1.0, "inspect_time":{"kind":"constant","ns":0},
                "action":action
            })
        } else {
            traffic["buyers"]["timeout_ms"] = json!(50);
            let kind = if prefix == "delayed original" {
                json!({"kind":"latency","duration_ms":20,"latency_ms":120})
            } else {
                let duration = if prefix == "retry cap" { 45 } else { 20 };
                json!({"kind":"down","duration_ms":duration})
            };
            traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":kind}]);
            json!({
                "id":"prefix", "kind":"rate_limiter", "algorithm":"token_bucket",
                "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
                "retry_after_ms":40, "on_backend_down":"fail_closed",
                "backend_rtt":{"kind":"constant","ns":0}
            })
        };
        let window = if prefix == "tarpit" { 120 } else { 150 };
        let draw = json!({
            "id":"lottery", "kind":"lottery", "entry_window_ms":window, "tokens":9,
            "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
            "notify":{"kind":"constant","ns":20_000_000}
        });
        let mut design = common::edge_design(&[route, draw]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        if !filter {
            common::push_box(
                &mut design,
                json!({
                    "id":"backend", "kind":"cache_kv", "flavor":"valkey",
                    "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
                    "strategy":{"kind":"lua_reservation"}
                }),
            );
            common::push_link(&mut design, "prefix", "backend", "ratelimit_backend");
        }
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "prefix",
            json!({
                "count":4, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":1.0,
                "adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 800);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let entered = r#"requests_total{box="bots",outcome="entered"}"#;
        for (label, expected) in [
            (
                r#"requests_total{box="lottery",outcome="entered"}"#,
                physical_entries,
            ),
            (r#"entries_total{box="lottery"}"#, unique_entries),
            (r#"tokens_issued_total{box="lottery",who="bot"}"#, issued),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, issued),
            (entered, issued),
            (
                r#"requests_total{box="bots",outcome="timeout"}"#,
                if prefix == "delayed original" { 8 } else { 0 },
            ),
            (r#"requests_total{box="bots",outcome="not_selected"}"#, 0),
            (
                r#"requests_total{box="bots",outcome="throttled"}"#,
                match prefix {
                    "backend down" => 8,
                    "retry cap" => 12,
                    _ => 0,
                },
            ),
            (
                r#"requests_total{box="bots",outcome="blocked"}"#,
                if prefix == "deny" { 8 } else { 0 },
            ),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{prefix}: Exact {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{prefix}: Flow {label} = {} (expected {expected})",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let ticks: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(entered))
                .map(|b| b.start_ns / 1_000_000)
                .collect();
            assert_eq!(ticks, active_ticks, "{prefix}");
        }
    }
}

fn bot_lottery_with_limiter() -> serde_json::Value {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":4,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":100_000_000}
    });
    let mut design = common::edge_design(&[limiter, draw]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    design
}

#[test]
fn flow_lottery_routes_buyer_and_bot_notices_through_their_own_prefixes() {
    for (bots_delayed, limiter) in [
        (true, ""),
        (false, ""),
        (true, "shared"),
        (true, "buyers-limiter"),
    ] {
        let filter = json!({
            "id":"filter", "kind":"bot_filter", "inspect_time":{"kind":"constant","ns":0},
            "detect_prob":1.0, "false_positive_prob":1.0,
            "action":{"kind":"tarpit","delay_ms":70}
        });
        let draw = json!({
            "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":8,
            "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
            "notify":{"kind":"constant","ns":20_000_000}
        });
        let mut design = common::edge_design(&[draw]);
        common::push_box(&mut design, filter);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant","ns":60_000_000}),
        );
        let mut traffic = scenario(4, 100, 1);
        traffic["buyers"]["timeout_ms"] = json!(100);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        if !limiter.is_empty() {
            let scope = if limiter == "shared" {
                "per_client"
            } else {
                "global"
            };
            let rtt = if limiter == "shared" { 10_000_000 } else { 0 };
            common::push_box(
                &mut design,
                json!({
                    "id":limiter, "kind":"rate_limiter", "algorithm":"token_bucket",
                    "rate_per_s":100, "burst":16, "window_ms":1000, "scope":{"kind":scope},
                    "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":rtt}
                }),
            );
            design["links"][0]["to"] = json!(limiter);
            common::push_link(&mut design, limiter, "lottery", "http");
            traffic["buyers"]["refresh"] = json!({"after_ms":30,"max":1});
            if limiter == "shared" {
                common::push_box(
                    &mut design,
                    json!({
                        "id":"backend", "kind":"cache_kv", "flavor":"valkey",
                        "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
                        "strategy":{"kind":"lua_reservation"}
                    }),
                );
                common::push_link(&mut design, limiter, "backend", "ratelimit_backend");
            }
        }
        common::push_link(
            &mut design,
            "filter",
            if limiter == "shared" {
                "shared"
            } else {
                "lottery"
            },
            "http",
        );
        if !bots_delayed {
            design["links"][0]["to"] = json!("filter");
        }
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            if bots_delayed { "filter" } else { "lottery" },
            json!({
                "count":4, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":1, "gap":{"kind":"constant","ns":0}, "solve_prob":1.0,
                "adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 650);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let refreshes = if limiter.is_empty() { 0 } else { 4 };
        let draw_pass = r#"requests_total{box="lottery",outcome="pass"}"#;
        for (label, expected) in [
            (r#"entries_total{box="lottery"}"#, 8),
            (r#"tokens_issued_total{box="lottery",who="human"}"#, 4),
            (r#"tokens_issued_total{box="lottery",who="bot"}"#, 4),
            (draw_pass, 8 + refreshes),
            (r#"requests_total{box="filter",outcome="tarpit"}"#, 8),
            (r#"requests_total{box="filter",outcome="pass"}"#, 0),
            (
                r#"requests_total{box="bots",outcome="timeout"}"#,
                if bots_delayed { 4 } else { 0 },
            ),
            (
                r#"requests_total{box="buyers",outcome="timeout"}"#,
                if bots_delayed { 0 } else { 4 },
            ),
            (r#"refreshes_total{box="buyers"}"#, refreshes),
            (
                r#"requests_total{box="shared",outcome="allowed"}"#,
                if limiter == "shared" {
                    16 + refreshes
                } else {
                    0
                },
            ),
            (
                r#"requests_total{box="buyers-limiter",outcome="allowed"}"#,
                if limiter == "buyers-limiter" {
                    8 + refreshes
                } else {
                    0
                },
            ),
            (CONFIRMED, 8),
        ] {
            let case = format!("bots delayed {bots_delayed}, limiter {limiter:?}");
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{case}: Exact {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{case}: Flow {label} = {} (expected {expected})",
                total(&flow, label)
            );
        }
        let expected = match limiter {
            "shared" => &[130, 160, 200][..],
            "buyers-limiter" => &[120, 150, 190][..],
            _ => &[120, 190][..],
        };
        for buckets in [&flow.buckets, &exact.buckets] {
            let dates: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(draw_pass))
                .map(|b| b.start_ns / 1_000_000)
                .collect();
            assert_eq!(
                dates, expected,
                "bots delayed {bots_delayed}, limiter {limiter:?}"
            );
        }
    }
}

#[test]
fn flow_lottery_shared_limiters_handle_buyer_and_bot_traffic() {
    for (algorithm, instances, accepted, delayed, throttled, winners) in [
        ("token_bucket", 1, 2, 0, 1, 1),
        ("token_bucket", 2, 4, 0, 0, 2),
        ("fixed_window", 1, 2, 0, 1, 1),
        ("sliding_window", 1, 2, 0, 1, 1),
        ("leaky_bucket", 1, 2, 2, 0, 2),
        ("leaky_bucket", 2, 4, 0, 0, 2),
    ] {
        let scope = if instances == 1 {
            json!({"kind":"global"})
        } else {
            json!({"kind":"per_instance","instances":instances})
        };
        let limiter = json!({
            "id":"limiter", "kind":"rate_limiter", "algorithm":algorithm,
            "rate_per_s":10, "burst":1, "window_ms":100, "scope":scope,
            "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
        });
        let draw = json!({
            "id":"lottery", "kind":"lottery", "entry_window_ms":200, "tokens":2,
            "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
            "notify":{"kind":"constant","ns":20_000_000}
        });
        let mut design = common::edge_design(&[limiter, draw]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(1, 100, 1);
        traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":40_000_000});
        traffic["buyers"]["timeout_ms"] = json!(160);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "limiter",
            json!({
                "count":1, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":1, "gap":{"kind":"constant","ns":0}, "solve_prob":1.0,
                "adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 650);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (
                r#"requests_total{box="limiter",outcome="allowed"}"#,
                accepted,
            ),
            (
                r#"requests_total{box="limiter",outcome="delayed"}"#,
                delayed,
            ),
            (
                r#"requests_total{box="limiter",outcome="throttled"}"#,
                throttled,
            ),
            (r#"entries_total{box="lottery"}"#, winners),
            (r#"tokens_issued_total{box="lottery",who="bot"}"#, 1),
            (CONFIRMED, winners),
        ] {
            let case = format!("{algorithm}, {instances} instances");
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{case}: Exact {label}"
            );
            let tolerance =
                u64::from(algorithm == "token_bucket" && instances == 1 && expected > 0);
            assert!(
                total(&flow, label).abs_diff(expected) <= tolerance,
                "{case}: Flow {label} = {} (expected {expected})",
                total(&flow, label)
            );
        }
    }
}

#[test]
fn flow_lottery_bot_only_shared_limiter_retries_at_its_rate() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":1, "window_ms":100, "scope":{"kind":"global"},
        "retry_after_ms":100, "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":200, "tokens":3,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":20_000_000}
    });
    let mut design = common::edge_design(&[limiter, draw]);
    design["links"][0]["to"] = json!("lottery");
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    let mut traffic = scenario(1, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    let (design, traffic) = common::with_bots(
        design,
        traffic,
        "limiter",
        json!({
            "count":4, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":1.0,
            "adapt":true
        }),
    );
    let mut req = flow_request(design, traffic, 650);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    let entered = r#"requests_total{box="bots",outcome="entered"}"#;
    for (label, expected) in [
        (entered, 2),
        (r#"requests_total{box="limiter",outcome="allowed"}"#, 3),
        (r#"requests_total{box="limiter",outcome="throttled"}"#, 6),
        (r#"requests_total{box="bots",outcome="throttled"}"#, 6),
        (r#"tokens_issued_total{box="lottery",who="human"}"#, 1),
        (r#"tokens_issued_total{box="lottery",who="bot"}"#, 2),
        (CONFIRMED, 2),
    ] {
        assert_eq!(
            exact.counters.get(label).copied().unwrap_or(0),
            expected,
            "Exact {label}"
        );
        assert_eq!(total(&flow, label), expected, "Flow {label}");
    }
    for buckets in [&flow.buckets, &exact.buckets] {
        let dates: Vec<_> = buckets
            .iter()
            .filter(|b| b.counters.contains_key(entered))
            .map(|b| b.start_ns / 1_000_000)
            .collect();
        assert_eq!(dates, [0, 100]);
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_clicks_and_draw_notices() {
    for (case, buyers, clicks_ms, allowed, blocked, confirmed, unselected) in [
        ("direct", 2, 20, 2, 2, 2, 0),
        ("late arrival", 2, 20, 3, 2, 1, 1),
        ("partial draw", 4, 160, 8, 2, 2, 2),
        ("tarpit timeout", 4, 20, 8, 4, 4, 0),
    ] {
        let tarpit = case == "tarpit timeout";
        let limiter = json!({
            "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
            "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
            "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
        });
        let mut route = vec![limiter];
        if tarpit {
            route.insert(
                0,
                json!({
                    "id":"filter", "kind":"bot_filter", "detect_prob":0.0,
                    "false_positive_prob":1.0, "inspect_time":{"kind":"constant","ns":0},
                    "action":{"kind":"tarpit","delay_ms":30}
                }),
            );
        }
        if case != "direct" {
            let notify = if case == "late arrival" { 20 } else { 50 };
            route.push(json!({
                "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":confirmed,
                "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
                "notify":{"kind":"constant","ns":notify * 1_000_000}
            }));
        }
        let mut design = common::edge_design(&route);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        let mut traffic = scenario(buyers, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["double_click_prob"] = json!(1.0);
        traffic["buyers"]["double_click_delay"] =
            json!({"kind":"constant","ns":clicks_ms * 1_000_000});
        if tarpit {
            traffic["buyers"]["timeout_ms"] = json!(20);
        } else if case != "partial draw" {
            let gap = if case == "direct" { 39 } else { 119 };
            traffic["buyers"]["arrival"] =
                json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":gap});
        }
        let mut req = flow_request(design, traffic, 650);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let denied = r#"requests_total{box="limiter",outcome="throttled"}"#;
        for (metric, expected) in [
            (
                r#"requests_total{box="limiter",outcome="allowed"}"#,
                allowed,
            ),
            (denied, blocked),
            (
                r#"requests_total{box="buyers",outcome="throttled"}"#,
                if tarpit { 0 } else { blocked },
            ),
            (
                r#"requests_total{box="buyers",outcome="timeout"}"#,
                if tarpit { 12 } else { 0 },
            ),
            (
                r#"requests_total{box="buyers",outcome="not_selected"}"#,
                unselected,
            ),
            (CONFIRMED, confirmed),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "{case}: Exact {metric}"
            );
            assert_eq!(total(&flow, metric), expected, "{case}: Flow {metric}");
        }
        let expected = match case {
            "direct" => &[20, 60][..],
            "late arrival" => &[20, 140][..],
            "tarpit timeout" => &[50][..],
            _ => &[160][..],
        };
        for buckets in [&exact.buckets, &flow.buckets] {
            let times: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(denied))
                .map(|b| b.start_ns / 1_000_000)
                .collect();
            assert_eq!(times, expected, "{case}");
        }
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_checkout_retries() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
        "retry_after_ms":110, "on_backend_down":"fail_open",
        "backend_rtt":{"kind":"constant","ns":0}
    });
    let mut design = common::edge_design(&[limiter]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(
        &mut design,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    common::set_box(&mut design, "checkout", "/app_time/ns", json!(30_000_000));
    let mut traffic = scenario(4, 100, 1);
    traffic["buyers"]["timeout_ms"] = json!(20);
    traffic["buyers"]["retry"] = json!({"max_attempts":3,"backoff":{"kind":"none"}});
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let blocked = r#"requests_total{box="limiter",outcome="throttled"}"#;
    for (case, threads, idempotent, timeouts, confirmed) in [
        ("fresh", 64, false, 8, 8),
        ("queued", 1, false, 8, 8),
        ("replay", 64, true, 4, 4),
    ] {
        common::set_box(
            &mut design,
            "checkout",
            "/threads_per_replica",
            json!(threads),
        );
        common::set_box(&mut design, "checkout", "/idempotency", json!(idempotent));
        let mut req = flow_request(design.clone(), traffic.clone(), 500);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert!(
            (flow.engine.model().facts().confirmed - confirmed as f64).abs() < 1e-9,
            "{case}: Flow physical confirmations"
        );
        for (metric, expected) in [
            (allowed, 8),
            (blocked, 4),
            (r#"requests_total{box="buyers",outcome="throttled"}"#, 4),
            (
                r#"requests_total{box="buyers",outcome="timeout"}"#,
                timeouts,
            ),
            (r#"requests_total{box="buyers",outcome="ok"}"#, 8 - timeouts),
            (r#"retries_total{box="buyers"}"#, 8),
            (CONFIRMED, confirmed),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "{case}: Exact {metric}"
            );
            let modeled = total(&flow, metric);
            // The queue splits a whole burst into fractional starts. A sum just
            // below the integer boundary emits one fewer counter increment.
            if case == "queued"
                && (metric == blocked
                    || metric.contains("outcome=\"timeout\"")
                    || metric == CONFIRMED)
            {
                assert!(
                    modeled == expected || modeled + 1 == expected,
                    "{case}: Flow {metric} {modeled} != {expected}"
                );
            } else {
                assert_eq!(modeled, expected, "{case}: Flow {metric}");
            }
        }
        for (metric, expected) in [(allowed, &[0, 130][..]), (blocked, &[20][..])] {
            for buckets in [&exact.buckets, &flow.buckets] {
                let times: Vec<_> = buckets
                    .iter()
                    .filter(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
                    .collect();
                assert_eq!(times, expected, "{case}: {metric}");
            }
        }
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_checkout_refreshes() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
        "retry_after_ms":110, "on_backend_down":"fail_open",
        "backend_rtt":{"kind":"constant","ns":0}
    });
    let mut base = common::edge_design(&[limiter]);
    common::drop_box(&mut base, "pay");
    common::set_box(
        &mut base,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut base, "checkout", "/idempotency", json!(false));
    common::set_box(
        &mut base,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    common::set_box(&mut base, "checkout", "/pool_size", json!(64));
    common::set_box(&mut base, "pg", "/max_connections", json!(500));
    common::set_box(&mut base, "checkout", "/app_time/ns", json!(185_000_000));
    let refresh = r#"refreshes_total{box="buyers"}"#;
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let blocked = r#"requests_total{box="limiter",outcome="throttled"}"#;
    for case in ["checkout", "queued", "transit", "retry", "replay"] {
        let mut design = base.clone();
        let mut traffic = scenario(4, 100, 1);
        let replay = case == "replay";
        let retry = case == "retry" || replay;
        let threads = if case == "queued" { 1 } else { 64 };
        common::set_box(
            &mut design,
            "checkout",
            "/threads_per_replica",
            json!(threads),
        );
        traffic["buyers"]["timeout_ms"] = json!(if retry { 160 } else { 500 });
        traffic["buyers"]["refresh"] = json!({"after_ms":60, "max":if retry { 3 } else { 2 }});
        common::set_box(&mut design, "checkout", "/idempotency", json!(replay));
        if retry {
            traffic["buyers"]["retry"] =
                json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":10}});
        }
        if case == "transit" {
            common::set_box(&mut design, "limiter", "/backend_rtt/ns", json!(90_000_000));
            common::push_box(
                &mut design,
                json!({
                    "id":"backend", "kind":"cache_kv", "flavor":"valkey",
                    "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
                    "strategy":{"kind":"lua_reservation"}
                }),
            );
            common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
        }
        let mut req = flow_request(design, traffic, 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let timing = if replay {
            [
                (refresh, &[60, 120][..]),
                (allowed, &[0, 120, 280][..]),
                (blocked, &[60, 170][..]),
            ]
        } else if retry {
            [
                (refresh, &[60, 120, 340][..]),
                (allowed, &[0, 120, 280][..]),
                (blocked, &[60, 170, 340][..]),
            ]
        } else {
            [
                (refresh, &[60, 120][..]),
                (allowed, &[0, 120][..]),
                (blocked, &[60][..]),
            ]
        };
        for (metric, expected) in timing {
            for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
                let times: Vec<_> = buckets
                    .iter()
                    .filter(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
                    .collect();
                assert_eq!(times, expected, "{case}: {engine} {metric}");
            }
            let count = 4 * expected.len() as u64;
            assert_eq!(exact.counters[metric], count, "{case}: Exact {metric}");
            let modeled = total(&flow, metric);
            // Checkout probes partition buyer ranges before these counters floor the mass.
            assert!(
                modeled <= count && count - modeled <= 1,
                "{case}: Flow {metric} {modeled} != {count}"
            );
        }
        let confirmed = if replay {
            4
        } else if retry {
            12
        } else {
            8
        };
        assert_eq!(
            exact.counters[CONFIRMED], confirmed,
            "{case}: Exact physical confirmations"
        );
        assert!(
            (flow.engine.model().facts().confirmed - confirmed as f64).abs() < 1e-9,
            "{case}: Flow physical confirmations"
        );
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_lottery_checkout() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
        "retry_after_ms":110, "on_backend_down":"fail_open",
        "backend_rtt":{"kind":"constant","ns":0}
    });
    let lottery = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":2,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":20_000_000}
    });
    let mut base = common::edge_design(&[limiter, lottery]);
    common::drop_box(&mut base, "pay");
    common::set_box(
        &mut base,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(
        &mut base,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let denied = r#"requests_total{box="limiter",outcome="throttled"}"#;
    let refreshed = r#"refreshes_total{box="buyers"}"#;
    let checkout_pass = r#"requests_total{box="lottery",outcome="pass"}"#;
    for case in [
        "retry",
        "replay",
        "expired",
        "queued refresh",
        "queued replay",
    ] {
        let mut design = base.clone();
        let queued_replay = case == "queued replay";
        let queued = case == "queued refresh" || queued_replay;
        let expired = case == "expired";
        let mut traffic = scenario(if queued { 8 } else { 4 }, 100, 1);
        let winners = if queued { 4 } else { 2 };
        let expected_orders = match case {
            "retry" | "queued replay" => 4,
            "queued refresh" => 8,
            _ => 2,
        };
        common::set_box(
            &mut design,
            "checkout",
            "/idempotency",
            json!(case == "replay" || queued_replay),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/threads_per_replica",
            json!(if queued { 1 } else { 64 }),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/app_time/ns",
            json!(if queued { 185_000_000 } else { 70_000_000 }),
        );
        common::set_box(&mut design, "lottery", "/tokens", json!(winners));
        if queued_replay {
            common::set_box(&mut design, "limiter", "/rate_per_s", json!(100));
            traffic["buyers"]["timeout_ms"] = json!(20);
            traffic["buyers"]["refresh"] = json!({"after_ms":10,"max":2});
            traffic["buyers"]["retry"] =
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":10}});
        } else if queued {
            common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(1_500));
            traffic["buyers"]["timeout_ms"] = json!(600);
            traffic["buyers"]["refresh"] = json!({"after_ms":60,"max":2});
        } else {
            traffic["buyers"]["timeout_ms"] = json!(20);
            traffic["buyers"]["retry"] =
                json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":10}});
        }
        if expired {
            common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(150));
        }
        let mut req = flow_request(design, traffic, 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let (retry_at, denied_at) = if queued { (240, 180) } else { (260, 150) };
        let pass_times = if queued_replay {
            &[120, 130, 150, 160][..]
        } else if expired {
            &[120][..]
        } else {
            &[120, retry_at][..]
        };
        let refresh_times = if queued_replay {
            &[130, 160][..]
        } else if queued {
            &[180, 240][..]
        } else {
            &[][..]
        };
        let allowed_times = if queued_replay {
            &[0, 120, 130, 150, 160][..]
        } else {
            &[0, 120, retry_at][..]
        };
        let denied_times = if queued_replay {
            &[][..]
        } else {
            &[denied_at][..]
        };
        for (metric, expected, count) in [
            (
                allowed,
                allowed_times,
                (allowed_times.len() as u64 + 1) * winners,
            ),
            (denied, denied_times, denied_times.len() as u64 * winners),
            (
                checkout_pass,
                pass_times,
                (pass_times.len() as u64) * winners,
            ),
            (
                refreshed,
                refresh_times,
                (refresh_times.len() as u64) * winners,
            ),
        ] {
            for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
                let times: Vec<_> = buckets
                    .iter()
                    .filter(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
                    .collect();
                assert_eq!(times, expected, "{case}: {engine} {metric}");
            }
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "{case}: Exact {metric}"
            );
            let modeled = total(&flow, metric);
            assert!(
                modeled <= count && count - modeled <= 1,
                "{case}: Flow {metric} {modeled} != {count}"
            );
        }
        assert_eq!(
            exact.counters[CONFIRMED], expected_orders,
            "{case}: Exact orders"
        );
        assert!(
            (flow.engine.model().facts().confirmed - expected_orders as f64).abs() < 1e-9,
            "{case}: Flow orders"
        );
        if !queued {
            let timeout = r#"requests_total{box="buyers",outcome="timeout"}"#;
            let expected = if case == "retry" {
                2 * winners
            } else {
                winners
            };
            assert_eq!(exact.counters[timeout], expected, "{case}: Exact timeouts");
            assert_eq!(total(&flow, timeout), expected, "{case}: Flow timeouts");
        }
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_cdn_origins() {
    let mut cdn = testdata("flashsale/box-defaults.json")["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["origin_time"] = json!({"kind":"constant","ns":60_000_000});
    cdn["edge_time"] = json!({"kind":"constant","ns":5_000_000});
    cdn["origin_concurrency"] = json!(2);
    cdn["ttl_ms"] = json!(1_600);
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
        "retry_after_ms":110, "on_backend_down":"fail_open",
        "backend_rtt":{"kind":"constant","ns":0}
    });
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let denied = r#"requests_total{box="limiter",outcome="throttled"}"#;
    let fetch = r#"origin_fetches_total{box="cdn"}"#;
    let hit = r#"requests_total{box="cdn",outcome="hit"}"#;
    let buyer_denied = r#"requests_total{box="buyers",outcome="throttled"}"#;
    let timeout = r#"requests_total{box="buyers",outcome="timeout"}"#;
    for (case, cacheable, collapse, bypass, pass_ticks, denied_ticks, orders, fetches) in [
        (
            "collapsed",
            true,
            true,
            false,
            &[45, 505][..],
            &[65, 545][..],
            8,
            1,
        ),
        (
            "parallel",
            true,
            false,
            false,
            &[45, 505][..],
            &[65, 125, 545][..],
            8,
            4,
        ),
        (
            "serial",
            false,
            true,
            false,
            &[45, 185, 245, 545, 685, 745][..],
            &[65, 125, 565, 625][..],
            12,
            8,
        ),
        (
            "hit for miss",
            false,
            true,
            true,
            &[45, 545][..],
            &[65, 125, 565, 625][..],
            8,
            8,
        ),
        ("retry", true, true, false, &[45, 180][..], &[65][..], 8, 1),
        ("timeout", true, true, false, &[75][..], &[95][..], 4, 1),
    ] {
        cdn["cacheable"] = json!(cacheable);
        cdn["collapsing"] = json!(collapse);
        cdn["hit_for_miss"] = json!(bypass);
        let retry = case == "retry";
        let timed_out = case == "timeout";
        let mut traffic = scenario(if retry || timed_out { 4 } else { 8 }, 100, 1);
        traffic["buyers"]["timeout_ms"] = json!(if timed_out { 20 } else { 300 });
        traffic["buyers"]["double_click_prob"] = json!(1.0);
        traffic["buyers"]["double_click_delay"] = json!({"kind":"constant","ns":40_000_000});
        if retry {
            traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"none"}});
        } else if timed_out {
            cdn["edge_time"] = json!({"kind":"constant","ns":35_000_000});
        } else {
            traffic["buyers"]["arrival"] =
                json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":499});
        }
        let mut design = common::edge_design(&[cdn.clone(), limiter.clone()]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/idempotency", json!(false));
        common::set_box(
            &mut design,
            "checkout",
            "/per_user_limit_check",
            json!("none"),
        );
        let mut req = flow_request(design, traffic, 1_000);
        req.options.bucket_ms = 5;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let sent = if retry {
            12
        } else if timed_out {
            8
        } else {
            16
        };
        let denied_count = sent - orders;
        for (metric, expected) in [
            (allowed, orders),
            (denied, denied_count),
            (buyer_denied, if timed_out { 0 } else { denied_count }),
            (fetch, fetches),
            (
                hit,
                if cacheable && !retry && !timed_out {
                    4
                } else {
                    0
                },
            ),
            (timeout, if timed_out { 8 } else { 0 }),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "{case}: Exact {metric}"
            );
            assert_eq!(total(&flow, metric), expected, "{case}: Flow {metric}");
        }
        assert_eq!(exact.counters[CONFIRMED], orders, "{case}: Exact orders");
        assert!(
            (flow.engine.model().facts().confirmed - orders as f64).abs() < 1e-9,
            "{case}: Flow orders"
        );
        for (metric, expected) in [(allowed, pass_ticks), (denied, denied_ticks)] {
            for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
                let times: Vec<_> = buckets
                    .iter()
                    .filter(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
                    .collect();
                assert_eq!(times, expected, "{case}: {engine} {metric}");
            }
        }
    }
}

#[test]
fn flow_bots_share_room_capacity_and_reuse_seats_on_retry() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["outflow_per_s"] = json!(20);
    room["max_active"] = json!(1);
    room["poll_ms"] = json!(100);
    room["sync_ms"] = json!(10);
    room["session_ms"] = json!(200);
    let limiter = json!({
        "id":"limiter","kind":"rate_limiter","algorithm":"fixed_window","scope":{"kind":"global"},
        "rate_per_s":10,"burst":1,"window_ms":100,"retry_after_ms":100,
        "on_backend_down":"fail_open","backend_rtt":{"kind":"constant","ns":0}
    });
    let admitted = r#"admitted_total{box="room"}"#;
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    let bot_orders = r#"bot_orders_confirmed_total{sku="sku-0"}"#;
    let throttled = r#"requests_total{box="limiter",outcome="throttled"}"#;
    let bot_timeouts = r#"requests_total{box="bots",outcome="timeout"}"#;
    for (mode, buyers_through_room, bots_through_room, patience, retry, counts) in [
        ("fifo", true, true, None, false, [3, 0, 3, 2, 0]),
        ("fifo", true, true, Some(25), false, [2, 1, 2, 2, 0]),
        ("fifo", true, false, None, false, [1, 0, 1, 0, 0]),
        ("fifo", false, true, None, false, [2, 0, 2, 2, 0]),
        // the second bot account sends at 10 ms on its fixed plan, ahead of the human at 20 ms,
        // so the human is admitted third, into the limiter window the second account used
        ("fifo", true, true, None, true, [3, 0, 2, 2, 1]),
        (
            "shuffled_prequeue",
            true,
            true,
            Some(25),
            false,
            [2, 1, 2, 2, 0],
        ),
        (
            "fair_timestamp",
            true,
            true,
            Some(25),
            false,
            [2, 1, 2, 2, 0],
        ),
        ("random", true, true, Some(25), false, [2, 1, 2, 2, 0]),
    ] {
        room["mode"] = json!(mode);
        let mut design = if retry {
            common::edge_design(&[room.clone(), limiter.clone()])
        } else {
            common::edge_design(&[room.clone()])
        };
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/app_time/ns", json!(5_000_000));
        if !buyers_through_room {
            let links = design["links"].as_array_mut().unwrap();
            links
                .iter_mut()
                .find(|link| link["from"] == "buyers" && link["role"] == "http")
                .unwrap()["to"] = json!("lb");
        }
        let mut traffic = scenario(1, 100, 1);
        traffic["sale"] = json!({"start_ms":10,"clock_skew_max_ms":0});
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
        traffic["buyers"]["timeout_ms"] = json!(30);
        if let Some(ms) = patience {
            traffic["buyers"]["patience_ms"] = json!(ms);
        }
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            if bots_through_room { "room" } else { "lb" },
            json!({
                "count":1,"accounts_per_bot":2,"arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":if retry { 2 } else { 1 },
                "gap":{"kind":"constant","ns":10_000_000},"solve_prob":1.0,"adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 500);
        req.options.bucket_ms = 1;
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = run_flow(&req);
        let case = format!(
            "{mode}, buyer in room {buyers_through_room}, bot in room {bots_through_room}, patience {patience:?}, retry {retry}"
        );
        for (label, expected) in [admitted, abandoned, CONFIRMED, bot_orders, throttled]
            .into_iter()
            .zip(counts)
            .chain([(bot_timeouts, 0)])
        {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "Exact {case}: {label}"
            );
            assert_eq!(total(&flow, label), expected, "Flow {case}: {label}");
        }
    }
}

#[test]
fn flow_checkout_blocks_expired_bot_room_sessions() {
    let mut design = room_with_delayed_limiter(true, 25_000_000, 10_000);
    common::set_box(&mut design, "room", "/max_active", json!(null));
    let mut traffic = scenario(1, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
    let (mut design, mut traffic) = common::with_bots(
        design,
        traffic,
        "room",
        json!({
            "count":1,"accounts_per_bot":2,"arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":1,"gap":{"kind":"constant","ns":10_000_000},
            "solve_prob":1.0,"adapt":true
        }),
    );
    for (session_ms, timeout_ms, bot_blocks, bot_timeouts) in [(10, 100, 2, 0), (200, 10, 0, 2)] {
        common::set_box(&mut design, "room", "/session_ms", json!(session_ms));
        traffic["buyers"]["timeout_ms"] = json!(timeout_ms);
        let mut req = flow_request(design.clone(), traffic.clone(), 300);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            (r#"admitted_total{box="room"}"#, 3),
            (r#"requests_total{box="checkout",outcome="blocked"}"#, 3),
            (
                r#"requests_total{box="bots",outcome="blocked"}"#,
                bot_blocks,
            ),
            (
                r#"requests_total{box="bots",outcome="timeout"}"#,
                bot_timeouts,
            ),
            (CONFIRMED, 0),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact TTL {session_ms}, timeout {timeout_ms}: {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                count,
                "Flow TTL {session_ms}, timeout {timeout_ms}: {metric}"
            );
        }
    }
}

#[test]
fn flow_checkout_rechecks_bot_room_sessions_at_thread_start() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["outflow_per_s"] = json!(10_000);
    room["session_ms"] = json!(30);
    let mut design = common::edge_design(&[room]);
    common::drop_box(&mut design, "pay");
    common::set_box(&mut design, "checkout", "/replicas", json!(1));
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(1));
    common::set_box(&mut design, "checkout", "/app_time/ns", json!(240_000_000));
    common::push_box(
        &mut design,
        json!({
            "id":"screen","kind":"bot_filter","inspect_time":{"kind":"constant","ns":30_000_000},
            "detect_prob":0.0,"false_positive_prob":0.0,"action":{"kind":"deny"}
        }),
    );
    common::push_link(&mut design, "screen", "room", "http");
    let mut traffic = scenario(5, 100, 1);
    traffic["sale"] = json!({"start_ms":1,"clock_skew_max_ms":0});
    traffic["skus"][0]["per_user_limit"] = json!(1);
    let (design, traffic) = common::with_bots(
        design,
        traffic,
        "screen",
        json!({
            "count":1,"accounts_per_bot":1,"arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":1,"gap":{"kind":"constant","ns":0},
            "solve_prob":1.0,"adapt":true
        }),
    );
    let mut req = flow_request(design, traffic, 2_000);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (metric, expected) in [
        (r#"admitted_total{box="room"}"#, 6),
        (r#"requests_total{box="bots",outcome="blocked"}"#, 1),
        (r#"requests_total{box="checkout",outcome="blocked"}"#, 5),
        (r#"bot_orders_confirmed_total{sku="sku-0"}"#, 0),
    ] {
        assert_eq!(
            exact.counters.get(metric).copied().unwrap_or(0),
            expected,
            "Exact {metric}"
        );
        assert_eq!(total(&flow, metric), expected, "Flow {metric}");
    }
}

#[test]
fn flow_bot_checkout_replay_keeps_a_live_room_seat() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["outflow_per_s"] = json!(10_000);
    room["session_ms"] = json!(200);
    let mut design = common::edge_design(&[room]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/app_time/ns", json!(45_000_000));
    let mut traffic = scenario(1, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":200_000_000});
    traffic["buyers"]["timeout_ms"] = json!(20);
    let (design, traffic) = common::with_bots(
        design,
        traffic,
        "room",
        json!({
            "count":1,"accounts_per_bot":1,"arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":2,"gap":{"kind":"constant","ns":10_000_000},
            "solve_prob":1.0,"adapt":true
        }),
    );
    let mut req = flow_request(design, traffic, 500);
    req.options.bucket_ms = 1;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (metric, expected) in [
        (r#"admitted_total{box="room"}"#, 2),
        (r#"requests_total{box="bots",outcome="timeout"}"#, 1),
        (r#"requests_total{box="bots",outcome="ok"}"#, 1),
        (r#"requests_total{box="checkout",outcome="blocked"}"#, 0),
        (r#"bot_orders_confirmed_total{sku="sku-0"}"#, 1),
    ] {
        assert_eq!(
            exact.counters.get(metric).copied().unwrap_or(0),
            expected,
            "Exact {metric}"
        );
        assert_eq!(total(&flow, metric), expected, "Flow {metric}");
    }
}

#[test]
fn flow_shared_limiters_preserve_waiting_room_sessions() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["poll_ms"] = json!(100);
    let mut limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"fixed_window", "scope":{"kind":"global"},
        "rate_per_s":10, "burst":1, "window_ms":100, "retry_after_ms":110,
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    for (algorithm, instances, room_first, outflow, counts) in [
        ("fixed_window", 1, true, 10_000, [3, 0, 6, 4, 0, 3]),
        ("fixed_window", 1, false, 10_000, [3, 0, 6, 3, 0, 3]),
        ("fixed_window", 2, true, 10_000, [4, 0, 2, 4, 0, 4]),
        ("fixed_window", 2, false, 10_000, [4, 0, 2, 4, 0, 4]),
        ("leaky_bucket", 1, true, 10_000, [1, 1, 2, 4, 1, 1]),
        ("leaky_bucket", 1, false, 10_000, [1, 1, 2, 2, 0, 2]),
        ("leaky_bucket", 2, true, 10_000, [2, 2, 0, 4, 2, 2]),
        ("leaky_bucket", 2, false, 10_000, [2, 2, 0, 4, 0, 4]),
        ("leaky_bucket", 2, true, 1000, [2, 2, 0, 4, 2, 2]),
        ("leaky_bucket", 2, false, 1000, [2, 2, 0, 4, 0, 4]),
    ] {
        room["outflow_per_s"] = json!(outflow);
        limiter["algorithm"] = json!(algorithm);
        limiter["scope"] = if instances == 1 {
            json!({"kind":"global"})
        } else {
            json!({"kind":"per_instance","instances":instances})
        };
        room["session_ms"] = json!(if algorithm == "fixed_window" {
            1000
        } else {
            70
        });
        let mut traffic = scenario(4, 100, 1);
        traffic["sale"] = json!({"start_ms":10,"clock_skew_max_ms":0});
        traffic["skus"][0]["per_user_limit"] = json!(1);
        if algorithm == "fixed_window" {
            traffic["buyers"]["retry"] =
                json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":110}});
        }
        let mut design = if room_first {
            common::edge_design(&[room.clone(), limiter.clone()])
        } else {
            common::edge_design(&[limiter.clone(), room.clone()])
        };
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut req = flow_request(design, traffic, 500);
        req.options.bucket_ms = 1;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
        let blocked = r#"requests_total{box="checkout",outcome="blocked"}"#;
        for (metric, count) in [
            allowed,
            r#"requests_total{box="limiter",outcome="delayed"}"#,
            r#"requests_total{box="limiter",outcome="throttled"}"#,
            r#"admitted_total{box="room"}"#,
            blocked,
            CONFIRMED,
        ]
        .into_iter()
        .zip(counts)
        {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or_default(),
                count,
                "Exact {algorithm} instances={instances} room first={room_first} outflow={outflow}: {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                count,
                "Flow {algorithm} instances={instances} room first={room_first} outflow={outflow}: {metric}"
            );
        }
        if room_first && outflow == 1000 {
            for (label, expected) in [(allowed, [11, 12]), (blocked, [111, 112])] {
                for buckets in [&exact.buckets, &flow.buckets] {
                    let at: Vec<_> = buckets
                        .iter()
                        .filter(|bucket| bucket.counters.contains_key(label))
                        .map(|bucket| bucket.start_ns / 1_000_000)
                        .collect();
                    assert_eq!(at, expected, "{label}");
                }
            }
        }
    }
}

#[test]
fn flow_shared_limiter_rechecks_individual_waiting_room_sessions() {
    let mut design = room_with_delayed_limiter(true, 0, 1000);
    common::set_box(&mut design, "room", "/max_active", json!(null));
    common::set_box(&mut design, "room", "/session_ms", json!(40));
    common::set_box(&mut design, "limiter", "/scope", json!({"kind":"global"}));
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":49});
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":10_000_000});
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":20,"latency_ms":50
    }}]);
    let mut req = flow_request(design, traffic, 300);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (metric, count) in [
        (r#"admitted_total{box="room"}"#, 4),
        (r#"requests_total{box="checkout",outcome="blocked"}"#, 2),
        (CONFIRMED, 2),
    ] {
        assert_eq!(exact.counters[metric], count, "Exact {metric}");
        assert_eq!(total(&flow, metric), count, "Flow {metric}");
    }
}

#[test]
fn flow_shared_limiter_checks_waiting_room_sessions_for_double_clicks() {
    let mut design = room_with_delayed_limiter(true, 0, 1000);
    common::set_box(&mut design, "room", "/max_active", json!(null));
    common::set_box(&mut design, "room", "/session_ms", json!(40));
    common::set_box(&mut design, "limiter", "/scope", json!({"kind":"global"}));
    common::set_box(
        &mut design,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    common::set_box(&mut design, "checkout", "/app_time/ns", json!(20_000_000));
    let mut traffic = scenario(4, 100, 1);
    traffic["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":49});
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":10_000_000});
    traffic["buyers"]["double_click_prob"] = json!(1.0);
    traffic["buyers"]["double_click_delay"] = json!({"kind":"constant","ns":5_000_000});
    traffic["faults"] = json!([{"at_ms":12,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":8,"latency_ms":50
    }}]);
    for (idempotent, orders) in [(true, 4), (false, 6)] {
        common::set_box(&mut design, "checkout", "/idempotency", json!(idempotent));
        let mut req = flow_request(design.clone(), traffic.clone(), 300);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let blocked = r#"requests_total{box="checkout",outcome="blocked"}"#;
        assert_eq!(exact.counters[blocked], 2);
        assert_eq!(total(&flow, blocked), 2, "Flow idempotency={idempotent}");
        assert_eq!(exact.counters[CONFIRMED], orders);
        let mass = flow.engine.model().facts().confirmed;
        assert!(
            (mass - orders as f64).abs() < 1e-9,
            "Flow idempotency={idempotent}: {mass}"
        );
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_waiting_room_retries() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["kind"] = json!("waiting_room");
    room["id"] = json!("room");
    room["outflow_per_s"] = json!(100);
    room["poll_ms"] = json!(100);
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":1, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
        "retry_after_ms":1100, "on_backend_down":"fail_open",
        "backend_rtt":{"kind":"constant","ns":0}
    });
    let mut traffic = scenario(4, 100, 1);
    traffic["buyers"]["timeout_ms"] = json!(200);
    traffic["buyers"]["retry"] = json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":100}});
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let denied = r#"requests_total{box="limiter",outcome="throttled"}"#;
    let admitted = r#"admitted_total{box="room"}"#;
    for (mode, session_ms, tickets) in [
        ("fifo", 400, 8),
        ("fair_timestamp", 100, 12),
        ("random", 5000, 4),
        ("shuffled_prequeue", 400, 8),
    ] {
        room["mode"] = json!(mode);
        room["session_ms"] = json!(session_ms);
        let mut design = common::edge_design(&[room.clone(), limiter.clone()]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/idempotency", json!(false));
        common::set_box(
            &mut design,
            "checkout",
            "/per_user_limit_check",
            json!("none"),
        );
        common::set_box(&mut design, "checkout", "/app_time/ns", json!(350_000_000));
        let mut traffic = traffic.clone();
        let shuffled = mode == "shuffled_prequeue";
        if shuffled {
            // The arrival window straddles opening so this exercises the pre-sale pool.
            traffic["sale"] = json!({"start_ms":500, "clock_skew_max_ms":10});
        }
        let mut req = flow_request(design, traffic, 6_000);
        req.options.bucket_ms = 100;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, expected) in [
            (allowed, 8),
            (denied, 4),
            (admitted, tickets),
            (r#"requests_total{box="buyers",outcome="timeout"}"#, 8),
            (r#"retries_total{box="buyers"}"#, 8),
            (r#"requests_total{box="checkout",outcome="blocked"}"#, 0),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "{mode}: Exact {metric}"
            );
            let modeled = total(&flow, metric);
            assert!(
                modeled <= expected && expected - modeled <= u64::from(expected > 0),
                "{mode}: Flow {metric} {modeled} != {expected}"
            );
        }
        assert_eq!(exact.counters[CONFIRMED], 8, "{mode}: Exact orders");
        assert!(
            (flow.engine.model().facts().confirmed - 8.0).abs() < 1e-9,
            "{mode}: Flow orders"
        );
        let polled = mode == "fair_timestamp" || mode == "random";
        for (metric, expected) in if shuffled {
            [(allowed, &[500, 1900][..]), (denied, &[800][..])]
        } else if polled {
            [(allowed, &[100, 1500][..]), (denied, &[400][..])]
        } else {
            [(allowed, &[0, 1400][..]), (denied, &[300][..])]
        } {
            for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
                let times: Vec<_> = buckets
                    .iter()
                    .filter(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
                    .collect();
                assert_eq!(times, expected, "{mode}: {engine} {metric}");
            }
        }
    }
}

#[test]
fn flow_per_client_buyer_buckets_keep_expired_room_sessions_ended() {
    let mut design = room_with_delayed_limiter(true, 150_000_000, 1000);
    common::set_box(&mut design, "room", "/max_active", json!(null));
    common::set_box(&mut design, "limiter", "/burst", json!(1));
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
    traffic["buyers"]["timeout_ms"] = json!(100);
    traffic["buyers"]["patience_ms"] = json!(140);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":60}});
    let mut req = flow_request(design, traffic, 500);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (metric, expected) in [
        // patience never cuts the retry, which finds the session expired and re-queues
        (r#"admitted_total{box="room"}"#, 4),
        (r#"requests_total{box="buyers",outcome="timeout"}"#, 8),
        (r#"abandoned_total{box="buyers"}"#, 0),
        (r#"requests_total{box="limiter",outcome="allowed"}"#, 8),
        (r#"requests_total{box="checkout",outcome="blocked"}"#, 4),
        (CONFIRMED, 4),
    ] {
        assert_eq!(
            exact.counters.get(metric).copied().unwrap_or(0),
            expected,
            "Exact {metric}"
        );
        assert_eq!(total(&flow, metric), expected, "Flow {metric}");
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_secondary_waiting_room_visits() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["kind"] = json!("waiting_room");
    room["id"] = json!("room");
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let denied = r#"requests_total{box="limiter",outcome="throttled"}"#;
    let admitted = r#"admitted_total{box="room"}"#;
    let refreshed = r#"refreshes_total{box="buyers"}"#;
    for (case, rate, outflow, session, delay, app, tickets, pass_times, deny_times) in [
        ("held click", 1, 1, 500, 50, 2, 1, &[1000][..], &[1000][..]),
        (
            "held click on poll",
            1,
            1,
            500,
            50,
            2,
            1,
            &[1000][..],
            &[1000][..],
        ),
        (
            "click after checkout",
            1,
            10,
            500,
            250,
            2,
            2,
            &[100][..],
            &[250][..],
        ),
        (
            "click with a seat",
            1,
            10,
            500,
            150,
            120,
            1,
            &[100][..],
            &[150][..],
        ),
        (
            "refresh after expiry",
            10,
            1000,
            40,
            60,
            185,
            3,
            &[20, 140][..],
            &[80][..],
        ),
        (
            "held refresh",
            10,
            10,
            30,
            35,
            185,
            2,
            &[110][..],
            &[200][..],
        ),
    ] {
        room["mode"] = json!(if case == "held click on poll" {
            "fair_timestamp"
        } else {
            "fifo"
        });
        room["outflow_per_s"] = json!(outflow);
        room["session_ms"] = json!(session);
        let limiter = json!({
            "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
            "rate_per_s":rate, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
            "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
        });
        let mut design = common::edge_design(&[room.clone(), limiter]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/idempotency", json!(false));
        common::set_box(
            &mut design,
            "checkout",
            "/per_user_limit_check",
            json!("none"),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/app_time/ns",
            json!(app * 1_000_000),
        );
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        common::set_box(&mut design, "checkout", "/pool_size", json!(64));
        common::set_box(&mut design, "pg", "/max_connections", json!(500));
        let held_refresh = case == "held refresh";
        let refresh = case == "refresh after expiry" || held_refresh;
        let buyers = if case == "refresh after expiry" { 4 } else { 1 };
        let mut traffic = scenario(buyers, 100, 1);
        if refresh {
            traffic["buyers"]["think_time"] =
                json!({"kind":"constant","ns":if held_refresh {110_000_000} else {20_000_000}});
            traffic["buyers"]["refresh"] = json!({"after_ms":delay,"max":2});
        } else {
            traffic["buyers"]["double_click_prob"] = json!(1.0);
            traffic["buyers"]["double_click_delay"] =
                json!({"kind":"constant","ns":delay * 1_000_000});
        }
        traffic["buyers"]["timeout_ms"] = json!(500);
        let mut req = flow_request(design, traffic, 2_000);
        req.options.bucket_ms = 5;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, per_buyer) in [
            (admitted, tickets),
            (allowed, pass_times.len() as u64),
            (denied, if held_refresh { 2 } else { 1 }),
            (refreshed, if refresh { 2 } else { 0 }),
        ] {
            let expected = per_buyer * u64::from(buyers);
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "{case}: Exact {metric}"
            );
            let modeled = total(&flow, metric);
            // Reply probes divide refreshes into fractional ranges before counters floor them.
            assert!(
                modeled <= expected && expected - modeled <= u64::from(refresh),
                "{case}: Flow {metric} {modeled} != {expected}"
            );
        }
        let orders = pass_times.len() as u64 * u64::from(buyers);
        assert_eq!(exact.counters[CONFIRMED], orders, "{case}: Exact orders");
        assert!(
            (flow.engine.model().facts().confirmed - orders as f64).abs() < 1e-9,
            "{case}: Flow orders"
        );
        for (metric, timing) in [(allowed, pass_times), (denied, deny_times)] {
            for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
                let times: Vec<_> = buckets
                    .iter()
                    .filter(|bucket| bucket.counters.contains_key(metric))
                    .map(|bucket| bucket.start_ns / 1_000_000)
                    .collect();
                assert_eq!(times, timing, "{case}: {engine} {metric}");
            }
        }
    }
}

#[test]
fn flow_per_client_buyer_buckets_expire_attempts_on_shared_room_tickets() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["kind"] = json!("waiting_room");
    room["id"] = json!("room");
    let admitted = r#"admitted_total{box="room"}"#;
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let denied = r#"requests_total{box="limiter",outcome="throttled"}"#;
    for (case, patience, delay, tickets, expired, accepted, refused, pass_times) in [
        ("click stays", 900, 200, 1, 1, 1, 0, &[1000][..]),
        ("both abandon", 700, 100, 0, 2, 0, 0, &[][..]),
        (
            "first tick before deadline",
            1000,
            200,
            1,
            0,
            1,
            1,
            &[1000][..],
        ),
        ("click keeps its rank", 900, 200, 1, 3, 1, 0, &[1000][..]),
        ("refresh stays", 45, 35, 2, 1, 1, 1, &[110][..]),
        ("shuffled abandon", 100, 10, 0, 2, 0, 0, &[][..]),
    ] {
        let refresh = case == "refresh stays";
        let shuffled = case == "shuffled abandon";
        room["mode"] = json!(if shuffled {
            "shuffled_prequeue"
        } else {
            "fifo"
        });
        room["outflow_per_s"] = json!(if refresh { 10 } else { 1 });
        room["session_ms"] = json!(if refresh { 30 } else { 500 });
        let limiter = json!({
            "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
            "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
            "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
        });
        let mut design = common::edge_design(&[room.clone(), limiter]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/idempotency", json!(false));
        common::set_box(
            &mut design,
            "checkout",
            "/per_user_limit_check",
            json!("none"),
        );
        let mut traffic = scenario(if case == "click keeps its rank" { 2 } else { 1 }, 100, 1);
        traffic["buyers"]["patience_ms"] = json!(patience);
        traffic["buyers"]["timeout_ms"] = json!(500);
        if refresh {
            common::set_box(&mut design, "checkout", "/app_time/ns", json!(185_000_000));
            common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
            common::set_box(&mut design, "checkout", "/pool_size", json!(64));
            common::set_box(&mut design, "pg", "/max_connections", json!(500));
            traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":110_000_000});
            traffic["buyers"]["refresh"] = json!({"after_ms":delay,"max":2});
        } else {
            traffic["buyers"]["double_click_prob"] = json!(1.0);
            traffic["buyers"]["double_click_delay"] =
                json!({"kind":"constant","ns":delay * 1_000_000});
        }
        if case == "click keeps its rank" {
            traffic["buyers"]["arrival"] =
                json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":49});
        } else if shuffled {
            traffic["sale"] = json!({"start_ms":3000, "clock_skew_max_ms":500});
        }
        let mut req = flow_request(design, traffic, if shuffled { 5_000 } else { 1_400 });
        req.options.bucket_ms = 5;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, expected) in [
            (admitted, tickets),
            (abandoned, expired),
            (allowed, accepted),
            (denied, refused),
            (CONFIRMED, accepted),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "{case}: Exact {metric}"
            );
            let modeled = total(&flow, metric);
            let rounding = u64::from((refresh || shuffled) && expected > 0);
            assert!(
                modeled <= expected && expected - modeled <= rounding,
                "{case}: Flow {metric} {modeled} != {expected}"
            );
        }
        if refresh {
            for (ms, label, expected) in [
                (195, r#"queue_depth{box="room"}"#, 1.0),
                (200, r#"queue_depth{box="room"}"#, 0.0),
                (200, r#"active_sessions{box="room"}"#, 1.0),
            ] {
                let bucket = flow
                    .buckets
                    .iter()
                    .find(|bucket| bucket.start_ns == ms * 1_000_000)
                    .unwrap();
                assert!(
                    (bucket.gauges[label] - expected).abs() < 1e-9,
                    "{case}: {label} at {ms} ms"
                );
            }
        }
        for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
            let times: Vec<_> = buckets
                .iter()
                .filter(|bucket| bucket.counters.contains_key(allowed))
                .map(|bucket| bucket.start_ns / 1_000_000)
                .collect();
            assert_eq!(times, pass_times, "{case}: {engine} limit admission");
        }
    }
}

#[test]
fn flow_per_client_buyer_buckets_follow_live_waiting_room_polls() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["kind"] = json!("waiting_room");
    room["id"] = json!("room");
    let admitted = r#"admitted_total{box="room"}"#;
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    let denied = r#"requests_total{box="limiter",outcome="throttled"}"#;
    for mode in ["fair_timestamp", "random"] {
        room["mode"] = json!(mode);
        for (case, rate, period, patience, click, expired, tickets, pass, block) in [
            (
                "surviving click polls",
                1,
                300,
                950,
                200,
                1,
                1,
                &[1100][..],
                &[][..],
            ),
            (
                "click admits a waiting ticket",
                1,
                800,
                1500,
                1100,
                0,
                1,
                &[1100][..],
                &[1100][..],
            ),
            (
                "first poll wins a tie",
                10,
                100,
                100,
                50,
                0,
                1,
                &[100][..],
                &[100][..],
            ),
            (
                "later poll loses a tie",
                5,
                100,
                200,
                30,
                2,
                0,
                &[][..],
                &[][..],
            ),
            if mode == "fair_timestamp" {
                ("re-entry", 10, 100, 500, 130, 0, 2, &[100][..], &[130][..])
            } else {
                (
                    "re-entry",
                    10,
                    100,
                    500,
                    130,
                    0,
                    2,
                    &[100, 230][..],
                    &[][..],
                )
            },
        ] {
            room["outflow_per_s"] = json!(rate);
            room["poll_ms"] = json!(period);
            room["session_ms"] = json!(500);
            let limiter = json!({
                "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
                "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
                "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
            });
            let mut design = common::edge_design(&[room.clone(), limiter]);
            common::drop_box(&mut design, "pay");
            common::set_box(
                &mut design,
                "pg",
                "/strategy",
                json!({"kind":"conditional_update"}),
            );
            common::set_box(&mut design, "checkout", "/idempotency", json!(false));
            common::set_box(
                &mut design,
                "checkout",
                "/per_user_limit_check",
                json!("none"),
            );
            let mut traffic = scenario(1, 100, 1);
            traffic["buyers"]["patience_ms"] = json!(patience);
            traffic["buyers"]["double_click_prob"] = json!(1.0);
            traffic["buyers"]["double_click_delay"] =
                json!({"kind":"constant","ns":click * 1_000_000});
            let mut req = flow_request(design, traffic, 1_500);
            req.options.bucket_ms = 5;
            let flow = run_flow(&req);
            req.engine = failcraft_schema::EngineKind::Exact;
            let exact = run(&req);
            for (metric, expected) in [
                (admitted, tickets),
                (abandoned, expired),
                (allowed, pass.len() as u64),
                (denied, block.len() as u64),
                (CONFIRMED, pass.len() as u64),
            ] {
                assert_eq!(
                    exact.counters.get(metric).copied().unwrap_or(0),
                    expected,
                    "{mode} {case}: Exact {metric}"
                );
                assert_eq!(
                    total(&flow, metric),
                    expected,
                    "{mode} {case}: Flow {metric}"
                );
            }
            for (metric, expected) in [(allowed, pass), (denied, block)] {
                for (engine, buckets) in [("Exact", &exact.buckets), ("Flow", &flow.buckets)] {
                    let times: Vec<_> = buckets
                        .iter()
                        .filter(|bucket| bucket.counters.contains_key(metric))
                        .map(|bucket| bucket.start_ns / 1_000_000)
                        .collect();
                    assert_eq!(times, expected, "{mode} {case}: {engine} {metric}");
                }
            }
        }
    }
}

#[test]
fn flow_lottery_preserves_primary_retries_across_notification() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":1, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let lottery = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":2,
        "dedupe":true, "token_ttl_ms":600, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":300_000_000}
    });
    let mut design = common::edge_design(&[limiter, lottery]);
    common::drop_box(&mut design, "pay");
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(
        &mut design,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(&mut design, "checkout", "/app_time/ns", json!(75_000_000));
    let mut traffic = scenario(4, 100, 1);
    traffic["buyers"]["timeout_ms"] = json!(60);
    traffic["buyers"]["retry"] = json!({"max_attempts":3,"backoff":{"kind":"fixed","ms":60}});
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":20,"latency_ms":80
    }}]);
    for (notify_ms, duration_ms) in [(300, 350), (50, 350), (80, 540), (110, 540), (140, 540)] {
        common::set_box(
            &mut design,
            "lottery",
            "/notify/ns",
            json!(notify_ms * 1_000_000),
        );
        for (burst, idempotent) in [(1, false), (1, true), (10, false), (10, true)] {
            common::set_box(&mut design, "limiter", "/burst", json!(burst));
            common::set_box(&mut design, "checkout", "/idempotency", json!(idempotent));
            let mut req = flow_request(design.clone(), traffic.clone(), duration_ms);
            req.options.bucket_ms = 10;
            let flow = run_flow(&req);
            req.engine = failcraft_schema::EngineKind::Exact;
            let exact = run(&req);
            let case = format!("notice {notify_ms}, burst {burst}, idempotency {idempotent}");
            for metric in [
                r#"entries_total{box="lottery"}"#,
                r#"requests_total{box="limiter",outcome="allowed"}"#,
                r#"requests_total{box="limiter",outcome="throttled"}"#,
                r#"requests_total{box="buyers",outcome="not_selected"}"#,
                r#"requests_total{box="buyers",outcome="timeout"}"#,
                r#"retries_total{box="buyers"}"#,
                r#"requests_total{box="lottery",outcome="pass"}"#,
            ] {
                let mut expected = 0;
                let mut actual = 0;
                let mut exact_buckets = exact.buckets.iter().peekable();
                let mut flow_buckets = flow.buckets.iter().peekable();
                for start_ms in (0..duration_ms).step_by(10) {
                    let start_ns = start_ms * 1_000_000;
                    expected += exact_buckets
                        .next_if(|bucket| bucket.start_ns == start_ns)
                        .and_then(|bucket| bucket.counters.get(metric))
                        .copied()
                        .unwrap_or_default();
                    actual += flow_buckets
                        .next_if(|bucket| bucket.start_ns == start_ns)
                        .and_then(|bucket| bucket.counters.get(metric))
                        .copied()
                        .unwrap_or_default();
                    // A split cohort can leave the counter just short of the next integer.
                    assert!(
                        (actual..=actual + 1).contains(&expected),
                        "{case}: {metric} through {}ms, Flow {actual}, Exact {expected}",
                        start_ms + 10
                    );
                }
            }

            let orders = match (idempotent, burst, notify_ms) {
                (true, _, _) => 2,
                (false, 10, 80 | 110 | 140) => 8,
                (false, 10, 50) | (false, 1, 80) => 6,
                (false, _, _) => 4,
            };
            assert_eq!(exact.counters[CONFIRMED], orders, "{case}: Exact orders");
            assert!(
                (flow.engine.model().facts().confirmed - orders as f64).abs() < 1e-9,
                "{case}: Flow orders: {}",
                flow.engine.model().facts().confirmed
            );
        }
    }
}

#[test]
fn flow_routes_bots_and_filters_without_a_lottery() {
    for (case, timeouts, denied, bot_orders, orders) in [
        ("human tarpit", 4, 0, 0, 4),
        ("human challenge", 0, 0, 0, 4),
        ("shared filter", 0, 4, 0, 4), // a blocked bot account never re-sends
        ("bot-only filter", 0, 4, 0, 4),
        ("buyer-only filter", 0, 0, 4, 4),
        ("direct bots", 0, 0, 4, 8),
    ] {
        let action = match case {
            "human tarpit" => json!({"kind":"tarpit","delay_ms":50}),
            "human challenge" => json!({"kind":"challenge","abandon_prob":0.0,
                "solve_time":{"kind":"constant","ns":20_000_000}}),
            _ => json!({"kind":"deny"}),
        };
        let mut design = if case == "direct bots" {
            common::edge_design(&[])
        } else {
            common::edge_design(&[json!({
                "id":"filter", "kind":"bot_filter", "inspect_time":{"kind":"constant","ns":0},
                "detect_prob":1.0, "false_positive_prob": if case == "shared filter" || case == "bot-only filter" {0.0} else {1.0},
                "action":action
            })])
        };
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["timeout_ms"] = json!(if case == "human tarpit" { 20 } else { 60 });
        if !case.starts_with("human") {
            let to = if matches!(case, "direct bots" | "buyer-only filter") {
                "lb"
            } else {
                "filter"
            };
            if case == "bot-only filter" {
                design["links"][0]["to"] = json!("lb");
            }
            (design, traffic) = common::with_bots(
                design,
                traffic,
                to,
                json!({
                    "count":2, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
                    "attempts_per_account":2, "gap":{"kind":"constant","ns":20_000_000},
                    "solve_prob":1.0, "adapt":case == "bot-only filter"
                }),
            );
        }
        let mut req = flow_request(design, traffic, 500);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, expected) in [
            (
                r#"requests_total{box="buyers",outcome="timeout"}"#,
                timeouts,
            ),
            (r#"blocked_total{box="filter",who="bot"}"#, denied),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, bot_orders),
            (CONFIRMED, orders),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "Exact {case}: {metric}"
            );
            if metric == CONFIRMED {
                let mass = flow.engine.model().facts().confirmed;
                assert!((mass - expected as f64).abs() < 1e-9, "Flow {case}: {mass}");
            } else {
                assert_eq!(total(&flow, metric), expected, "Flow {case}: {metric}");
            }
        }
        if case.starts_with("human") {
            let confirmed_at = if case == "human tarpit" { 50 } else { 20 };
            for buckets in [&exact.buckets, &flow.buckets] {
                let bucket = buckets.iter().find(|b| b.counters.contains_key(CONFIRMED));
                assert_eq!(
                    bucket.map(|b| b.start_ns / 1_000_000),
                    Some(confirmed_at),
                    "{case}"
                );
            }
        }
    }
}

#[test]
fn flow_direct_bots_retry_after_checkout_rejects_an_early_send() {
    let mut design = common::edge_design(&[]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/reject_before_start", json!(true));
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["sale"] = json!({"start_ms":50,"clock_skew_max_ms":0});
    let (design, traffic) = common::with_bots(
        design,
        traffic,
        "lb",
        json!({
            "count":2, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":4, "gap":{"kind":"constant","ns":20_000_000},
            "solve_prob":1.0, "adapt":false
        }),
    );
    let mut req = flow_request(design, traffic, 500);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    // Each account retries its 503s every 20 ms until the 50 ms start; the second account sends
    // at 20 ms on the fixed plan, whatever the first was answered: 3 + 2 rejects per bot.
    for (metric, count) in [
        (r#"requests_total{box="bots",outcome="not_started"}"#, 10),
        (r#"bot_orders_confirmed_total{sku="sku-0"}"#, 4),
        (CONFIRMED, 8),
    ] {
        assert_eq!(
            exact.counters.get(metric).copied().unwrap_or(0),
            count,
            "Exact {metric}"
        );
        assert_eq!(total(&flow, metric), count, "Flow {metric}");
    }
}

#[test]
fn flow_direct_bot_retries_preserve_checkout_idempotency() {
    let mut design = bot_lottery_with_limiter();
    common::drop_box(&mut design, "lottery");
    design["links"][0]["to"] = json!("lb");
    common::push_link(&mut design, "limiter", "lb", "http");
    common::set_box(
        &mut design,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    let mut traffic = scenario(4, 100, 1);
    traffic["buyers"]["timeout_ms"] = json!(60);
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":20,"latency_ms":80
    }}]);
    let (mut design, traffic) = common::with_bots(
        design,
        traffic,
        "limiter",
        json!({
            "count":2, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":2, "gap":{"kind":"constant","ns":30_000_000},
            "solve_prob":1.0, "adapt":false
        }),
    );
    for (idempotency, orders) in [(true, 4), (false, 6)] {
        common::set_box(&mut design, "checkout", "/idempotency", json!(idempotency));
        let mut req = flow_request(design.clone(), traffic.clone(), 500);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            (r#"requests_total{box="bots",outcome="timeout"}"#, 2),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, orders),
            (CONFIRMED, orders + 4),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                count,
                "Exact {idempotency}: {metric}"
            );
            if metric == CONFIRMED {
                let mass = flow.engine.model().facts().confirmed;
                assert!(
                    (mass - count as f64).abs() < 1e-9,
                    "Flow {idempotency}: {mass}"
                );
            } else {
                assert_eq!(total(&flow, metric), count, "Flow {idempotency}: {metric}");
            }
        }
    }
}

#[test]
fn flow_lottery_counts_duplicate_tickets_and_notifies_unique_buyers() {
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":8,
        "dedupe":false, "token_ttl_ms":100, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":50_000_000}
    });
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":2, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let mut traffic = scenario(4, 100, 1);
    traffic["buyers"]["double_click_prob"] = json!(1.0);
    traffic["buyers"]["double_click_delay"] = json!({"kind":"constant","ns":10_000_000});
    let design_for = |edges: &[serde_json::Value]| {
        let mut design = common::edge_design(edges);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/per_user_limit_check",
            json!("none"),
        );
        design
    };
    for has_limiter in [false, true] {
        let mut design = if has_limiter {
            design_for(&[limiter.clone(), draw.clone()])
        } else {
            design_for(std::slice::from_ref(&draw))
        };
        for (tokens, expected_flow) in [(8, 4.0_f64), (4, 22.0 / 7.0)] {
            common::set_box(&mut design, "lottery", "/tokens", json!(tokens));
            let mut req = flow_request(design.clone(), traffic.clone(), 600);
            let flow = run_flow(&req);
            req.engine = failcraft_schema::EngineKind::Exact;
            let exact = run(&req);
            for (metric, count) in [
                (r#"entries_total{box="lottery"}"#, 8),
                (r#"losers_total{box="lottery"}"#, 8 - tokens),
            ] {
                assert_eq!(exact.counters.get(metric).copied().unwrap_or(0), count);
                assert_eq!(total(&flow, metric), count);
            }
            let issued = r#"tokens_issued_total{box="lottery",who="human"}"#;
            let exact_notices = exact.counters[issued];
            assert_eq!(
                exact.counters.get(CONFIRMED).copied().unwrap_or(0),
                exact_notices,
                "limiter {has_limiter}, tokens {tokens}"
            );
            if tokens == 8 {
                assert_eq!(exact_notices, 4);
            } else {
                assert!((2..=4).contains(&exact_notices));
            }
            assert_eq!(total(&flow, issued), expected_flow.floor() as u64);
            assert!((flow.engine.model().facts().confirmed - expected_flow).abs() < 1e-9);
        }
    }

    // Half the second visits enter the draw. The other half revisit afterwards.
    // Two-ticket buyers win with probability 0.8 and one-ticket buyers with 0.5.
    let mut design = design_for(&[draw]);
    common::set_box(&mut design, "lottery", "/tokens", json!(3));
    traffic["buyers"]["double_click_delay"] =
        json!({"kind":"uniform","min_ns":50_000_000,"max_ns":150_000_000});
    for (idempotent, orders) in [(true, 2.6), (false, 3.6)] {
        common::set_box(&mut design, "checkout", "/idempotency", json!(idempotent));
        let flow = run_flow(&flow_request(design.clone(), traffic.clone(), 600));
        assert_eq!(total(&flow, r#"entries_total{box="lottery"}"#), 6);
        assert_eq!(total(&flow, r#"losers_total{box="lottery"}"#), 3);
        assert_eq!(
            total(
                &flow,
                r#"requests_total{box="lottery",outcome="not_selected"}"#
            ),
            1
        );
        assert!((flow.engine.model().facts().confirmed - orders).abs() < 1e-9);
    }
}

#[test]
fn flow_lottery_uses_duplicate_bot_tickets_in_the_shared_draw() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":10, "burst":2, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
    });
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":200, "tokens":6,
        "dedupe":false, "token_ttl_ms":100, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":0}
    });
    let bots = json!({
        "count":2, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
        "attempts_per_account":2, "gap":{"kind":"constant","ns":60_000_000},
        "solve_prob":1.0, "adapt":true
    });
    let (mut design, mut traffic) = common::with_bots(
        common::edge_design(&[limiter, draw]),
        scenario(2, 100, 1),
        "limiter",
        bots,
    );
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(
        &mut design,
        "checkout",
        "/per_user_limit_check",
        json!("none"),
    );
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    traffic["buyers"]["timeout_ms"] = json!(60);
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":20,"latency_ms":80
    }}]);

    for (tokens, human, bot) in [(6, 2.0_f64, 2.0_f64), (3, 1.0, 1.6)] {
        common::set_box(&mut design, "lottery", "/tokens", json!(tokens));
        let mut req = flow_request(design.clone(), traffic.clone(), 600);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, count) in [
            (r#"entries_total{box="lottery"}"#, 6),
            (r#"losers_total{box="lottery"}"#, 6 - tokens),
        ] {
            assert_eq!(exact.counters.get(metric).copied().unwrap_or(0), count);
            assert_eq!(total(&flow, metric), count);
        }
        let human_notices = r#"tokens_issued_total{box="lottery",who="human"}"#;
        let bot_notices = r#"tokens_issued_total{box="lottery",who="bot"}"#;
        assert_eq!(total(&flow, human_notices), human.floor() as u64);
        assert_eq!(total(&flow, bot_notices), bot.floor() as u64);
        assert!((flow.engine.model().facts().confirmed - human - bot).abs() < 1e-9);
        if tokens == 6 {
            assert_eq!(exact.counters[human_notices], 2);
            assert_eq!(exact.counters[bot_notices], 2);
            assert_eq!(exact.counters[CONFIRMED], 4);
        }
    }
}

#[test]
fn flow_per_client_windows_and_leaky_buckets_track_bot_accounts() {
    let mut design = bot_lottery_with_limiter();
    design["links"][0]["to"] = json!("lottery");
    common::set_box(&mut design, "limiter", "/rate_per_s", json!(10));
    common::set_box(&mut design, "limiter", "/burst", json!(1));
    common::set_box(&mut design, "limiter", "/window_ms", json!(100));
    common::set_box(&mut design, "lottery", "/entry_window_ms", json!(200));
    let mut traffic = scenario(2, 100, 1);
    traffic["buyers"]["timeout_ms"] = json!(60);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":20,"latency_ms":80
    }}]);
    let (mut design, traffic) = common::with_bots(
        design,
        traffic,
        "limiter",
        json!({
            "count":2, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":2, "gap":{"kind":"constant","ns":30_000_000}, "solve_prob":1.0,
            "adapt":true
        }),
    );
    for (algorithm, delayed, throttled) in [
        ("fixed_window", 0, 2),
        ("sliding_window", 0, 2),
        ("leaky_bucket", 2, 0),
    ] {
        common::set_box(&mut design, "limiter", "/algorithm", json!(algorithm));
        let mut req = flow_request(design.clone(), traffic.clone(), 550);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (metric, expected) in [
            (r#"requests_total{box="limiter",outcome="allowed"}"#, 4),
            (
                r#"requests_total{box="limiter",outcome="delayed"}"#,
                delayed,
            ),
            (
                r#"requests_total{box="limiter",outcome="throttled"}"#,
                throttled,
            ),
            (r#"requests_total{box="bots",outcome="timeout"}"#, 2),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, 2),
            (CONFIRMED, 4),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or_default(),
                expected,
                "Exact {algorithm}: {metric}"
            );
            assert_eq!(total(&flow, metric), expected, "Flow {algorithm}: {metric}");
        }
    }
}

#[test]
fn flow_lottery_per_client_bot_buckets_follow_account_identity() {
    // Both accounts of a bot send by 10 ms and time out behind the 70 ms backend; their
    // retries 10 ms later find their own one-token buckets empty. The notices come after a refill.
    for (outage, notify_ms, allowed, throttled, confirmed) in [
        (false, 20, 8, 4, 5),
        (false, 100, 8, 4, 5),
        (true, 20, 8, 0, 5),
    ] {
        let mut design = bot_lottery_with_limiter();
        design["links"][0]["to"] = json!("lottery");
        common::set_box(&mut design, "limiter", "/rate_per_s", json!(10));
        common::set_box(&mut design, "limiter", "/burst", json!(1));
        common::set_box(&mut design, "lottery", "/tokens", json!(5));
        common::set_box(
            &mut design,
            "lottery",
            "/entry_window_ms",
            json!(if outage { 50 } else { 100 }),
        );
        common::set_box(
            &mut design,
            "lottery",
            "/notify/ns",
            json!(notify_ms * 1_000_000),
        );
        let mut traffic = scenario(1, 100, 1);
        traffic["buyers"]["timeout_ms"] = json!(50);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        let fault = if outage {
            json!({"kind":"down","duration_ms":20})
        } else {
            json!({"kind":"latency","duration_ms":20,"latency_ms":70})
        };
        traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":fault}]);
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "limiter",
            json!({
                "count":2, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":1.0,
                "adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 650);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let refused = r#"requests_total{box="limiter",outcome="throttled"}"#;
        for (metric, expected) in [
            (
                r#"requests_total{box="limiter",outcome="allowed"}"#,
                allowed,
            ),
            (refused, throttled),
            (
                r#"requests_total{box="bots",outcome="timeout"}"#,
                if outage { 0 } else { 4 },
            ),
            (r#"tokens_issued_total{box="lottery",who="bot"}"#, 4),
            (r#"tokens_issued_total{box="lottery",who="human"}"#, 1),
            (CONFIRMED, confirmed),
        ] {
            assert_eq!(
                exact.counters.get(metric).copied().unwrap_or(0),
                expected,
                "Exact outage {outage}, notice {notify_ms} ms, {metric}"
            );
            assert_eq!(
                total(&flow, metric),
                expected,
                "Flow outage {outage}, notice {notify_ms} ms, {metric}"
            );
        }
        if !outage {
            for buckets in [&exact.buckets, &flow.buckets] {
                let times: Vec<_> = buckets
                    .iter()
                    .filter(|b| b.counters.contains_key(refused))
                    .map(|b| b.start_ns / 1_000_000)
                    .collect();
                assert_eq!(times, [60, 70]);
            }
        }
    }
}

#[test]
/// A bot's throttled notice is its last send: no account waits on its Retry-After.
fn flow_lottery_throttled_bot_notice_sends_nothing_more() {
    let mut design = bot_lottery_with_limiter();
    common::set_box(&mut design, "limiter", "/rate_per_s", json!(10));
    common::set_box(&mut design, "limiter", "/burst", json!(2));
    common::set_box(&mut design, "limiter", "/retry_after_ms", json!(120));
    common::set_box(&mut design, "lottery", "/tokens", json!(5));
    common::set_box(&mut design, "lottery", "/entry_window_ms", json!(90));
    common::set_box(&mut design, "lottery", "/notify/ns", json!(5_000_000));
    let mut traffic = scenario(1, 100, 1);
    traffic["buyers"]["timeout_ms"] = json!(50);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["faults"] = json!([
        {"at_ms":0,"target":"ratelimit_backend","kind":{"kind":"latency","duration_ms":20,"latency_ms":70}},
        {"at_ms":55,"target":"ratelimit_backend","kind":{"kind":"latency","duration_ms":20,"latency_ms":120}}
    ]);
    let (design, traffic) = common::with_bots(
        design,
        traffic,
        "limiter",
        json!({
            "count":2, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":1.0,
            "adapt":true
        }),
    );
    let mut req = flow_request(design, traffic, 650);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    // Every account and its retry time out behind the two backend faults; the five entries all
    // win, and the four bot notices find their accounts' buckets spent.
    for (metric, expected) in [
        (r#"requests_total{box="bots",outcome="throttled"}"#, 4),
        (r#"requests_total{box="bots",outcome="timeout"}"#, 8),
        (r#"requests_total{box="buyers",outcome="timeout"}"#, 1),
        (r#"requests_total{box="bots",outcome="not_selected"}"#, 0),
        (CONFIRMED, 5),
    ] {
        assert_eq!(
            exact.counters.get(metric).copied().unwrap_or(0),
            expected,
            "Exact {metric}"
        );
        assert_eq!(total(&flow, metric), expected, "Flow {metric}");
    }
    for buckets in [&exact.buckets, &flow.buckets] {
        let last = buckets
            .iter()
            .filter(|b| b.counters.keys().any(|k| k.contains(r#"box="bots""#)))
            .map(|b| b.start_ns / 1_000_000)
            .max();
        // the retries' timeouts; nothing follows the 90 ms notices' 120 ms Retry-After
        assert_eq!(last, Some(120));
    }
}

#[test]
/// A real bot account is a loadgen buyer, which never re-sends a 403: each account sends once.
fn flow_lottery_bots_never_resend_blocked_accounts() {
    for (kind, detect) in [("deny", 1.0), ("deny", 0.5), ("challenge", 1.0)] {
        let action = if kind == "deny" {
            json!({"kind":"deny"})
        } else {
            json!({"kind":"challenge","abandon_prob":0.0,"solve_time":{"kind":"constant","ns":1_000_000}})
        };
        let filter = json!({
            "id":"filter", "kind":"bot_filter", "inspect_time":{"kind":"constant","ns":0},
            "detect_prob":detect, "false_positive_prob":0.0, "action":action
        });
        let draw = json!({
            "id":"lottery", "kind":"lottery", "entry_window_ms":150, "tokens":64,
            "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
            "notify":{"kind":"constant","ns":20_000_000}
        });
        let mut design = common::edge_design(&[filter, draw]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        let mut traffic = scenario(1, 100, 1);
        traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":1_000_000_000});
        traffic["skus"][0]["per_user_limit"] = json!(1);
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "filter",
            json!({
                "count":32, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":0.0,
                "adapt":false
            }),
        );
        let mut req = flow_request(design, traffic, 600);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let blocked = r#"requests_total{box="bots",outcome="blocked"}"#;
        let entered = r#"requests_total{box="bots",outcome="entered"}"#;
        let exact_blocked = exact.counters[blocked];
        let exact_entered = exact.counters.get(entered).copied().unwrap_or(0);
        assert_eq!(exact_blocked + exact_entered, 64);
        assert_eq!(total(&flow, blocked) + total(&flow, entered), 64);
        if detect == 1.0 {
            assert_eq!(exact_blocked, 64);
            for buckets in [&flow.buckets, &exact.buckets] {
                let dates: Vec<_> = buckets
                    .iter()
                    .filter(|b| b.counters.contains_key(blocked))
                    .map(|b| b.start_ns / 1_000_000)
                    .collect();
                assert_eq!(dates, [0, 10]);
            }
        } else {
            assert!(exact_blocked > 0 && exact_entered > 0);
            assert_eq!(total(&flow, blocked), 32);
            assert_eq!(total(&flow, entered), 32);
        }
    }
}

#[test]
fn flow_lottery_bot_retries_keep_challenge_and_tarpit_outcomes() {
    for (kind, downtime, screened_count, passes) in [("challenge", 5, 8, 12), ("tarpit", 35, 20, 0)]
    {
        let mut design = bot_lottery_with_limiter();
        design["links"][0]["to"] = json!("filter");
        common::push_link(&mut design, "filter", "limiter", "http");
        let action = if kind == "challenge" {
            json!({"kind":"challenge","abandon_prob":0.0,"solve_time":{"kind":"constant","ns":10_000_000}})
        } else {
            json!({"kind":"tarpit","delay_ms":30})
        };
        common::push_box(
            &mut design,
            json!({
                "id":"filter", "kind":"bot_filter", "inspect_time":{"kind":"constant","ns":1_000_000},
                "detect_prob":1.0, "false_positive_prob":0.0, "action":action
            }),
        );
        common::set_box(
            &mut design,
            "limiter",
            "/on_backend_down",
            json!("fail_closed"),
        );
        common::set_box(&mut design, "lottery", "/tokens", json!(8));
        common::set_box(&mut design, "lottery", "/entry_window_ms", json!(200));
        let mut traffic = scenario(1, 100, 1);
        traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":1_000_000_000});
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
            "kind":"down","duration_ms":downtime
        }}]);
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "filter",
            json!({
                "count":4, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":1.0,
                "adapt":false
            }),
        );
        let mut req = flow_request(design, traffic, 600);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let screened = format!(r#"requests_total{{box="filter",outcome="{kind}"}}"#);
        for (label, expected) in [
            (screened.as_str(), screened_count),
            (r#"requests_total{box="filter",outcome="pass"}"#, passes),
            (r#"requests_total{box="bots",outcome="throttled"}"#, 4),
            (r#"requests_total{box="bots",outcome="entered"}"#, 8),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, 8),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{kind}: Exact {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{kind}: Flow {label} = {} (expected {expected})",
                total(&flow, label)
            );
        }
    }
}

#[test]
fn flow_lottery_overtaking_bot_retry_clears_challenge_for_delayed_original() {
    let mut design = bot_lottery_with_limiter();
    for link in design["links"].as_array_mut().unwrap() {
        if link["from"] == "limiter" && link["to"] == "lottery" {
            link["to"] = json!("filter");
        }
    }
    common::push_link(&mut design, "filter", "lottery", "http");
    common::push_box(
        &mut design,
        json!({
            "id":"filter", "kind":"bot_filter", "inspect_time":{"kind":"constant","ns":1_000_000},
            "detect_prob":1.0, "false_positive_prob":0.0,
            "action":{"kind":"challenge","abandon_prob":0.0,"solve_time":{"kind":"constant","ns":1_000_000}}
        }),
    );
    common::set_box(&mut design, "lottery", "/entry_window_ms", json!(150));
    let mut traffic = scenario(1, 100, 1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":1_000_000_000});
    traffic["buyers"]["timeout_ms"] = json!(50);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":20,"latency_ms":120
    }}]);
    let (design, traffic) = common::with_bots(
        design,
        traffic,
        "limiter",
        json!({
            "count":4, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":1.0,
            "adapt":false
        }),
    );
    let mut req = flow_request(design, traffic, 600);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (label, expected) in [
        (r#"requests_total{box="filter",outcome="challenge"}"#, 4),
        (r#"requests_total{box="filter",outcome="pass"}"#, 8),
        (r#"requests_total{box="lottery",outcome="entered"}"#, 8),
        (r#"entries_total{box="lottery"}"#, 4),
        (r#"requests_total{box="bots",outcome="timeout"}"#, 4),
    ] {
        assert_eq!(
            exact.counters.get(label).copied().unwrap_or(0),
            expected,
            "Exact {label}"
        );
        assert!(
            total(&flow, label).abs_diff(expected) <= 1,
            "Flow {label} = {}",
            total(&flow, label)
        );
    }
}

#[test]
fn flow_lottery_late_bot_packets_share_checkout_with_their_notices() {
    let mut traffic = scenario(1, 100, 1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":1_000_000_000});
    traffic["buyers"]["timeout_ms"] = json!(50);
    let (design, traffic) = common::with_bots(
        bot_lottery_with_limiter(),
        traffic,
        "limiter",
        json!({
            "count":4, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
            "attempts_per_account":2, "gap":{"kind":"constant","ns":10_000_000}, "solve_prob":1.0,
            "adapt":true
        }),
    );
    for (delay, notice, ttl, tokens, idem, app) in [
        (120, 100, 500, 4, true, 2),
        (250, 20, 500, 4, true, 2),
        (120, 100, 80, 4, true, 2),
        (250, 20, 140, 4, true, 2),
        (120, 100, 500, 2, true, 2),
        (120, 100, 500, 4, false, 2),
        (120, 40, 500, 4, true, 100),
        (120, 100, 500, 4, true, 100),
        (120, 160, 500, 4, true, 100),
    ] {
        let mut design = design.clone();
        let mut traffic = traffic.clone();
        common::set_box(&mut design, "lottery", "/tokens", json!(tokens));
        common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(ttl));
        common::set_box(
            &mut design,
            "lottery",
            "/notify/ns",
            json!(notice * 1_000_000),
        );
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant","ns":app * 1_000_000}),
        );
        if idem {
            traffic["skus"][0]["per_user_limit"] = json!(1);
        } else {
            common::set_box(&mut design, "checkout", "/idempotency", json!(false));
            common::set_box(
                &mut design,
                "checkout",
                "/per_user_limit_check",
                json!("none"),
            );
        }
        traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
            "kind":"latency","duration_ms":20,"latency_ms":delay
        }}]);
        let mut req = flow_request(design, traffic, 700);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let confirmed = r#"bot_orders_confirmed_total{sku="sku-0"}"#;
        let expired = if ttl < 500 { tokens } else { 0 };
        let notice_blocked = if ttl == 80 { tokens } else { 0 };
        let notice_timed_out = if app == 100 && notice == 40 {
            tokens
        } else {
            0
        };
        for (label, expected) in [
            (
                r#"requests_total{box="bots",outcome="timeout"}"#,
                4 + notice_timed_out,
            ),
            (r#"requests_total{box="bots",outcome="entered"}"#, 4),
            (
                r#"requests_total{box="bots",outcome="ok"}"#,
                tokens - notice_blocked - notice_timed_out,
            ),
            (
                r#"requests_total{box="bots",outcome="blocked"}"#,
                notice_blocked,
            ),
            (r#"requests_total{box="bots",outcome="not_selected"}"#, 0),
            (
                r#"requests_total{box="lottery",outcome="not_selected"}"#,
                4 - tokens,
            ),
            (
                r#"requests_total{box="lottery",outcome="pass"}"#,
                2 * tokens - expired,
            ),
            (
                r#"requests_total{box="lottery",outcome="token_expired"}"#,
                expired,
            ),
            (
                r#"requests_total{box="checkout",outcome="ok"}"#,
                2 * tokens - expired,
            ),
            (confirmed, if idem { tokens } else { 2 * tokens }),
        ] {
            let case = format!(
                "delay {delay}, notice {notice}, TTL {ttl}, tokens {tokens}, idempotency {idem}, app {app}"
            );
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{case}: Exact {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{case}: Flow {label} = {} (expected {expected})",
                total(&flow, label)
            );
        }
        if app == 2 {
            for buckets in [&flow.buckets, &exact.buckets] {
                let first = buckets
                    .iter()
                    .find(|b| b.counters.contains_key(confirmed))
                    .unwrap();
                assert_eq!(first.start_ns / 1_000_000, 120);
            }
        }
    }
}

#[test]
fn flow_lottery_bot_notice_leaves_the_account_schedule_alone() {
    // Each first account times out at 50 ms and retries 100 ms later, at 150 ms; its original
    // enters at 70 ms. The second accounts send at 100 ms on the fixed plan, after the draw.
    // The winners' notice at 120 ms is one more send: the 150 ms retry still goes out.
    for (tokens, app_ms, passes, bot_timeouts, dates) in [
        (4, 2, 8, 4, &[100][..]),
        // the two losers' retries are refused too
        (2, 2, 4, 4, &[100, 150][..]),
        (4, 35, 8, 4, &[100][..]),
        // the notices and the retries each outlast the 50 ms timeout behind 60 ms checkouts
        (4, 60, 8, 8, &[100][..]),
    ] {
        let mut design = bot_lottery_with_limiter();
        common::set_box(&mut design, "lottery", "/tokens", json!(tokens));
        common::set_box(&mut design, "lottery", "/notify/ns", json!(20_000_000));
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant","ns":app_ms * 1_000_000}),
        );
        let mut traffic = scenario(1, 100, 1);
        traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":1_000_000_000});
        traffic["buyers"]["timeout_ms"] = json!(50);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
            "kind":"latency","duration_ms":20,"latency_ms":70
        }}]);
        let (design, traffic) = common::with_bots(
            design,
            traffic,
            "limiter",
            json!({
                "count":4, "accounts_per_bot":2, "arrival":{"kind":"uniform","window_ms":1},
                "attempts_per_account":2, "gap":{"kind":"constant","ns":100_000_000}, "solve_prob":1.0,
                "adapt":true
            }),
        );
        let mut req = flow_request(design, traffic, 700);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let rejected = r#"requests_total{box="bots",outcome="not_selected"}"#;
        let case = format!("{tokens} tokens, {app_ms} ms checkout");
        for (label, expected) in [
            (r#"entries_total{box="lottery"}"#, 4),
            (r#"requests_total{box="lottery",outcome="pass"}"#, passes),
            (
                r#"requests_total{box="bots",outcome="timeout"}"#,
                bot_timeouts,
            ),
            (r#"bot_orders_confirmed_total{sku="sku-0"}"#, tokens),
            (rejected, 4 + 4 - tokens),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{case}: Exact {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{case}: Flow {label} = {} (expected {expected})",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let got: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(rejected))
                .map(|b| b.start_ns / 1_000_000)
                .collect();
            assert_eq!(got, dates, "{case}");
        }
    }
}

#[test]
fn flow_lottery_double_clicks_follow_the_selected_buyers() {
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":4,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":100_000_000}
    });
    let mut design = common::edge_design(&[draw]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["double_click_prob"] = json!(1.0);
    for (click_ms, ttl, passes, expired, unselected, first_order_ms, idem) in [
        (50, 500, 4, 0, 0, 200, true),
        (150, 500, 8, 0, 4, 150, true),
        (250, 500, 8, 0, 4, 200, true),
        (150, 80, 4, 4, 4, 150, true),
        (250, 120, 4, 4, 4, 200, true),
        (150, 500, 8, 0, 4, 150, false),
    ] {
        common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(ttl));
        if !idem {
            common::set_box(&mut design, "checkout", "/idempotency", json!(false));
            common::set_box(
                &mut design,
                "checkout",
                "/per_user_limit_check",
                json!("none"),
            );
            traffic["skus"][0]["per_user_limit"] = serde_json::Value::Null;
        }
        traffic["buyers"]["double_click_delay"] =
            json!({"kind":"constant","ns":click_ms * 1_000_000});
        let mut req = flow_request(design.clone(), traffic.clone(), 600);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (r#"entries_total{box="lottery"}"#, 8),
            (r#"requests_total{box="lottery",outcome="pass"}"#, passes),
            (
                r#"requests_total{box="lottery",outcome="token_expired"}"#,
                expired,
            ),
            (
                r#"requests_total{box="lottery",outcome="not_selected"}"#,
                unselected,
            ),
            (CONFIRMED, if idem { 4 } else { 8 }),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "click {click_ms}, TTL {ttl}, idempotency {idem}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "click {click_ms}, TTL {ttl}, idempotency {idem}: {label} = {}",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let first = buckets
                .iter()
                .find(|b| b.counters.contains_key(CONFIRMED))
                .unwrap();
            assert_eq!(
                first.start_ns / 1_000_000,
                first_order_ms,
                "click {click_ms}, TTL {ttl}"
            );
        }
    }
}

fn lottery_refresh_design() -> serde_json::Value {
    let draw = json!({
        "id":"lottery", "kind":"lottery", "entry_window_ms":100, "tokens":4,
        "dedupe":true, "token_ttl_ms":500, "verify_at_checkout":true,
        "notify":{"kind":"constant","ns":20_000_000}
    });
    let mut design = common::edge_design(&[draw]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(&mut design, "checkout", "/pool_size", json!(64));
    common::set_box(
        &mut design,
        "checkout",
        "/app_time",
        json!({"kind":"constant","ns":120_000_000}),
    );
    design
}

#[test]
fn flow_lottery_refresh_starts_at_winner_notification() {
    let design = lottery_refresh_design();
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(400);
    traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":2});
    let refresh = r#"refreshes_total{box="buyers"}"#;
    for (humans, bots, ttl, limited) in [
        (4, 0, 500, false),
        (4, 0, 55, false),
        (8, 4, 500, false),
        (4, 0, 500, true),
    ] {
        let mut design = design.clone();
        if limited {
            design["links"][0]["to"] = json!("limiter");
            common::push_box(
                &mut design,
                json!({
                    "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
                    "rate_per_s":100, "burst":20, "window_ms":1000, "scope":{"kind":"per_client"},
                    "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":0}
                }),
            );
            common::push_link(&mut design, "limiter", "lottery", "http");
        }
        let (mut design, traffic) = if bots > 0 {
            common::with_bots(
                design,
                traffic.clone(),
                "lottery",
                json!({
                    "count":bots, "accounts_per_bot":1, "arrival":{"kind":"uniform","window_ms":1},
                    "attempts_per_account":1, "gap":{"kind":"constant","ns":0}, "solve_prob":1.0,
                    "adapt":true
                }),
            )
        } else {
            (design, traffic.clone())
        };
        common::set_box(&mut design, "lottery", "/tokens", json!(humans + bots));
        common::set_box(&mut design, "lottery", "/token_ttl_ms", json!(ttl));
        let mut req = flow_request(design, traffic, 600);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let expired = if ttl == 55 { 2 * humans } else { 0 };
        for (label, expected) in [
            (refresh, 2 * humans),
            (
                r#"requests_total{box="lottery",outcome="pass"}"#,
                3 * humans + bots - expired,
            ),
            (
                r#"requests_total{box="lottery",outcome="token_expired"}"#,
                expired,
            ),
            (r#"requests_total{box="lottery",outcome="not_selected"}"#, 0),
            (CONFIRMED, humans + bots),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{humans} humans, {bots} bots, TTL {ttl}, limiter {limited}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{humans} humans, {bots} bots, TTL {ttl}, limiter {limited}: {label} = {}",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let dates: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(refresh))
                .map(|b| b.start_ns)
                .collect();
            assert_eq!(dates, [160_000_000, 200_000_000]);
        }
    }
}

#[test]
fn flow_lottery_refresh_shares_budget_across_delayed_prefix_and_notice() {
    for (prefix, count, interval, dates, expected_refresh, rejected) in [
        ("limiter", 4, 40, &[40, 160][..], 8, 0),
        ("tarpit", 4, 40, &[40, 160][..], 8, 0),
        ("slow original", 4, 70, &[70, 190][..], 8, 0),
        ("slow original", 8, 70, &[70, 140, 190][..], 16, 8),
        ("slow notice", 4, 40, &[160, 200][..], 8, 0),
        ("slow notice retry", 4, 40, &[40, 160][..], 8, 0),
    ] {
        let mut design = lottery_refresh_design();
        let mut traffic = scenario(count, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        let retry_notice = prefix == "slow notice retry";
        traffic["buyers"]["timeout_ms"] = json!(if retry_notice { 100 } else { 400 });
        traffic["buyers"]["refresh"] = json!({"after_ms":interval,"max":2});
        if retry_notice {
            traffic["buyers"]["retry"] =
                json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":10}});
        }
        design["links"][0]["to"] = json!("prefix");
        common::push_link(&mut design, "prefix", "lottery", "http");
        if prefix == "tarpit" {
            common::push_box(
                &mut design,
                json!({
                    "id":"prefix", "kind":"bot_filter", "false_positive_prob":1.0,
                    "detect_prob":0.0, "inspect_time":{"kind":"constant","ns":0},
                    "action":{"kind":"tarpit","delay_ms":70}
                }),
            );
        } else {
            let rtt = if prefix == "limiter" || retry_notice {
                70_000_000
            } else {
                0
            };
            common::push_box(
                &mut design,
                json!({
                    "id":"prefix", "kind":"rate_limiter", "algorithm":"token_bucket",
                    "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
                    "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":rtt}
                }),
            );
            common::push_box(
                &mut design,
                json!({
                    "id":"backend", "kind":"cache_kv", "flavor":"valkey",
                    "cmd_time":{"kind":"constant","ns":20_000}, "script_time":{"kind":"constant","ns":50_000},
                    "strategy":{"kind":"lua_reservation"}
                }),
            );
            common::push_link(&mut design, "prefix", "backend", "ratelimit_backend");
            if prefix != "limiter" {
                let at_ms = if prefix == "slow original" { 0 } else { 110 };
                traffic["faults"] = json!([{"at_ms":at_ms,"target":"ratelimit_backend","kind":{
                    "kind":"latency","duration_ms":20,"latency_ms":150
                }}]);
            }
        }

        let mut req = flow_request(design, traffic, 700);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let refresh = r#"refreshes_total{box="buyers"}"#;
        for (label, expected) in [
            (refresh, expected_refresh),
            (r#"entries_total{box="lottery"}"#, u64::from(count)),
            (
                r#"requests_total{box="lottery",outcome="pass"}"#,
                if retry_notice { 16 } else { 12 },
            ),
            (
                r#"requests_total{box="lottery",outcome="not_selected"}"#,
                rejected,
            ),
            (
                r#"retries_total{box="buyers"}"#,
                if retry_notice { 4 } else { 0 },
            ),
            (CONFIRMED, 4),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{prefix}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{prefix}: {label} = {} (expected {expected})",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let observed: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(refresh))
                .map(|b| b.start_ns / 1_000_000)
                .collect();
            assert_eq!(observed, dates, "{prefix}");
        }
    }
}

#[test]
fn flow_mixed_room_rearms_held_requests_and_keeps_immediate_deadlines() {
    let defaults = testdata("flashsale/box-defaults.json");
    let mut cdn = defaults["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["origin_time"] = json!({"kind":"constant", "ns":20_000_000});
    cdn["edge_time"] = json!({"kind":"constant", "ns":60_000_000});
    let mut traffic = scenario(12, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["sale"] = json!({"start_ms":1,"clock_skew_max_ms":0});
    traffic["buyers"]["timeout_ms"] = json!(100);
    let timed_out = r#"requests_total{box="buyers",outcome="timeout"}"#;
    let ok = r#"requests_total{box="buyers",outcome="ok"}"#;
    for mode in ["fifo", "fair_timestamp", "shuffled_prequeue", "random"] {
        let mut room = defaults["waiting_room"].clone();
        room["id"] = json!("room");
        room["kind"] = json!("waiting_room");
        room["mode"] = json!(mode);
        room["outflow_per_s"] = json!(50);
        room["max_active"] = json!(null);
        room["poll_ms"] = json!(100);
        let mut design = common::edge_design(&[cdn.clone(), room]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant", "ns":70_000_000}),
        );
        let mut req = flow_request(design, traffic.clone(), 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [(timed_out, 4), (ok, 8), (CONFIRMED, 12)] {
            assert_eq!(exact.counters[label], expected, "Exact {mode} {label}");
            assert!(
                total(&flow, label).abs_diff(expected) <= 1,
                "Flow {mode} {label}: {}",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            assert!(
                buckets
                    .iter()
                    .filter(|b| b.counters.contains_key(timed_out))
                    .all(|b| b.start_ns == 120_000_000),
                "{mode}"
            );
        }
    }
}

fn room_with_delayed_limiter(
    room_first: bool,
    rtt_ns: u64,
    outflow_per_s: u32,
) -> serde_json::Value {
    let defaults = testdata("flashsale/box-defaults.json");
    let mut room = defaults["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["outflow_per_s"] = json!(outflow_per_s);
    if room_first {
        room["max_active"] = json!(1);
        room["sync_ms"] = json!(10);
    }
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":100, "burst":100, "window_ms":1000, "scope":{"kind":"per_client"},
        "on_backend_down":"fail_open", "backend_rtt":{"kind":"constant","ns":rtt_ns}
    });
    let edges = if room_first {
        [room, limiter]
    } else {
        [limiter, room]
    };
    let mut design = common::edge_design(&edges);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant", "ns":20_000}, "script_time":{"kind":"constant", "ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    design
}

#[test]
fn flow_timed_room_retries_with_no_session_wait_for_admission() {
    let design = room_with_delayed_limiter(false, 30_000_000, 4);
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(100);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":10}});
    traffic["faults"] = json!([{"at_ms":0,"target":"ratelimit_backend","kind":{
        "kind":"latency","duration_ms":90,"latency_ms":120
    }}]);
    let mut req = flow_request(design, traffic, 2_000);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for label in [
        r#"admitted_total{box="room"}"#,
        r#"requests_total{box="buyers",outcome="ok"}"#,
        r#"requests_total{box="buyers",outcome="timeout"}"#,
        r#"retries_total{box="buyers"}"#,
        CONFIRMED,
    ] {
        assert_eq!(exact.counters[label], 4, "Exact {label}");
        assert!(
            total(&flow, label).abs_diff(4) <= 1,
            "Flow {label}: {}",
            total(&flow, label)
        );
    }
    assert!(
        flow.buckets
            .iter()
            .filter(|b| b.end_ns <= 250_000_000)
            .all(|b| !b.counters.contains_key(CONFIRMED))
    );
}

#[test]
fn flow_room_slot_releases_when_a_later_edge_times_out() {
    let admitted = r#"admitted_total{box="room"}"#;
    let timed_out = r#"requests_total{box="buyers",outcome="timeout"}"#;
    let checkout_blocked = r#"requests_total{box="checkout",outcome="blocked"}"#;
    let buyer_blocked = r#"requests_total{box="buyers",outcome="blocked"}"#;
    for (room_first, verify, timeout, session, expected) in [
        (true, false, 100, 120_000, [4, 4, 0, 0, 4]),
        (true, true, 100, 120_000, [4, 4, 4, 0, 0]),
        (true, true, 1_000, 50, [4, 0, 4, 4, 0]),
        (false, true, 100, 120_000, [4, 4, 0, 0, 4]),
    ] {
        let mut design = room_with_delayed_limiter(room_first, 120_000_000, 100);
        common::set_box(&mut design, "room", "/verify_at_checkout", json!(verify));
        common::set_box(&mut design, "room", "/session_ms", json!(session));
        let mut traffic = scenario(4, 100, 1);
        traffic["skus"][0]["per_user_limit"] = json!(1);
        traffic["buyers"]["timeout_ms"] = json!(timeout);
        let mut req = flow_request(design, traffic, 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            admitted,
            timed_out,
            checkout_blocked,
            buyer_blocked,
            CONFIRMED,
        ]
        .into_iter()
        .zip(expected)
        {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "Exact {room_first}/{verify}/{timeout}/{session} {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "Flow {room_first}/{verify}/{timeout}/{session} {label}: {}",
                total(&flow, label)
            );
        }
        if room_first {
            let checkout_result = if verify { checkout_blocked } else { CONFIRMED };
            for buckets in [&flow.buckets, &exact.buckets] {
                let before_checkout = buckets
                    .iter()
                    .take_while(|b| !b.counters.contains_key(checkout_result))
                    .map(|b| b.counters.get(admitted).copied().unwrap_or(0))
                    .sum::<u64>();
                assert!(before_checkout >= 2);
            }
        }
    }
}

#[test]
fn flow_uncacheable_cdn_distinguishes_serial_collapse_from_hit_for_miss() {
    let mut cdn = testdata("flashsale/box-defaults.json")["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["cacheable"] = json!(false);
    cdn["origin_concurrency"] = json!(2);
    cdn["origin_time"] = json!({"kind": "constant", "ns": 100_000_000});
    let mut traffic = scenario(6, 100, 1);
    set(&mut traffic, "/skus/0/per_user_limit", json!(1));
    for bypass in [false, true] {
        cdn["hit_for_miss"] = json!(bypass);
        let mut req = flow_request(common::edge_design(&[cdn.clone()]), traffic.clone(), 3000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for counter in [
            r#"origin_fetches_total{box="cdn"}"#,
            r#"requests_total{box="cdn",outcome="miss"}"#,
            r#"requests_total{box="cdn",outcome="collapsed"}"#,
        ] {
            assert_eq!(
                total(&flow, counter),
                exact.counters.get(counter).copied().unwrap_or(0),
                "{counter}"
            );
        }
        let queue = gauges(&flow, r#"queue_depth{box="cdn"}"#);
        assert_eq!(queue.into_iter().any(|v| v > 0.0), bypass);
    }
}

#[test]
fn flow_room_modes_match_exact_fairness_at_a_tight_session_cap() {
    let room_request = |mode: &str, datacenters| {
        let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
        room["id"] = json!("room");
        room["kind"] = json!("waiting_room");
        room["mode"] = json!(mode);
        room["datacenters"] = json!(datacenters);
        room["max_active"] = json!(5);
        room["outflow_per_s"] = json!(100);
        room["sync_ms"] = json!(1000);
        let mut traffic = scenario(500, 40, 500);
        set(&mut traffic, "/skus/0/per_user_limit", json!(1));
        if mode == "shuffled_prequeue" {
            set(
                &mut traffic,
                "/sale",
                json!({"start_ms": 500, "clock_skew_max_ms": 400}),
            );
        }
        flow_request(common::edge_design(&[room]), traffic, 16_000)
    };
    let run_room = |mode, datacenters| run_flow(&room_request(mode, datacenters));
    let fifo = run_room("fifo", 1);
    let shuffled = run_room("shuffled_prequeue", 1);
    let random = run_room("random", 1);
    let many_dc = run_room("fifo", 8);
    let fairness = |summary: &failcraft_schema::RunSummary| {
        summary.sim_summary["checks"]
            .as_array()
            .unwrap()
            .iter()
            .find(|c| c["id"] == "fairness")
            .unwrap()["value"]
            .as_f64()
            .unwrap()
    };
    for (mode, flow) in [("fifo", &fifo), ("random", &random)] {
        let mut req = room_request(mode, 1);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let admits = r#"admitted_total{box="room"}"#;
        assert!(
            total(flow, admits).abs_diff(exact.counters[admits]) <= 1,
            "{mode}"
        );
        // A random draw's share is one sample of ~40 winners (seeds 1-12: 0.95-0.975, 2a: 0.9),
        // so flow's mean-field share is held to the exact mean over four seeds.
        let seeds: &[&str] = if mode == "random" {
            &["0000000000000001", "0000000000000002", "0000000000000003"]
        } else {
            &[]
        };
        let mut exact_fairness = fairness(&exact.summary);
        for seed in seeds {
            req.seed = seed.parse().unwrap();
            exact_fairness += fairness(&run(&req).summary);
        }
        exact_fairness /= (seeds.len() + 1) as f64;
        let flow_fairness = fairness(&flow.summary);
        assert!(
            (flow_fairness - exact_fairness).abs() <= failcraft_sim_flashsale::flow::FAIRNESS_ABS,
            "{mode}: Exact fairness {exact_fairness}, Flow fairness {flow_fairness}"
        );
    }
    assert!(total(&shuffled, CONFIRMED) > 0);
    let overshoot = r#"overshoot{box="room"}"#;
    assert!(gauges(&fifo, overshoot).into_iter().all(|v| v < 1e-8));
    assert!(gauges(&many_dc, overshoot).into_iter().any(|v| v > 0.0));
}

#[test]
fn flow_waiting_room_keeps_prequeue_out_of_checkout() {
    let mut scenario = scenario_file("kylie-2016-mini");
    set(&mut scenario, "/sale/clock_skew_max_ms", json!(500));
    let design = preset("09-waiting-room");
    let flow = run_flow(&flow_request(design.clone(), scenario.clone(), 60_000));
    let exact = run(&common::request(
        design,
        scenario,
        "000000000000002a",
        60_000,
    ));
    let admitted = r#"admitted_total{box="room"}"#;
    let mut pre_sale = flow.buckets.iter().filter(|b| b.end_ns <= 2_000_000_000);
    assert!(pre_sale.clone().all(|b| !b.counters.contains_key(admitted)));
    assert!(
        pre_sale
            .clone()
            .all(|b| !b.counters.contains_key(CONFIRMED))
    );
    assert!(pre_sale.next_back().unwrap().gauges[r#"queue_depth{box="room"}"#] > 0.0);
    assert!(total(&flow, admitted).abs_diff(exact.counters[admitted]) <= 10);
    assert!(total(&flow, CONFIRMED).abs_diff(exact.counters[CONFIRMED]) <= 10);
    assert!(total(&flow, r#"origin_fetches_total{box="cdn"}"#) > 0);
    assert!(total(&flow, r#"requests_total{box="cdn",outcome="collapsed"}"#) > 0);
    assert!(
        gauges(&flow, r#"active_sessions{box="room"}"#)
            .into_iter()
            .all(|active| active <= 400.0 + 1e-8)
    );
}

#[test]
fn flow_slow_primary_triggers_refreshes_without_bypassing_idempotency() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant", "ns": 2_000_000_000_u64}),
    );
    let mut s = scenario(10, 100, 100);
    s["buyers"]["refresh"] = json!({"after_ms":500, "max":2});
    let mut orders = Vec::new();
    for idem in [false, true] {
        set(&mut d, "/boxes/1/idempotency", json!(idem));
        let mut req = flow_request(d.clone(), s.clone(), 10_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let count = r#"refreshes_total{box="buyers"}"#;
        assert_eq!(exact.counters[count], 20);
        assert!(total(&flow, count).abs_diff(20) <= 1);
        orders.push(total(&flow, CONFIRMED));
    }
    assert!(orders[0] > orders[1], "{orders:?}");
    assert!(orders[1].abs_diff(10) <= 1);
}

#[test]
fn flow_refresh_restarts_on_retry_with_the_remaining_buyer_budget() {
    let mut d = tiny(json!({"kind":"conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    set(&mut d, "/boxes/1/idempotency", json!(false));
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind":"constant", "ns": 2_000_000_000_u64}),
    );
    let count = r#"refreshes_total{box="buyers"}"#;
    let retries = r#"retries_total{box="buyers"}"#;
    let mut s = scenario(10, 100, 1);
    s["buyers"]["timeout_ms"] = json!(1250);
    s["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":100}});
    for (cap, expected) in [(2, 20), (3, 30), (4, 40)] {
        s["buyers"]["refresh"] = json!({"after_ms":500, "max":cap});
        let mut req = flow_request(d.clone(), s.clone(), 5_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert_eq!(exact.counters[count], expected);
        assert_eq!(exact.counters[retries], 10);
        assert!(total(&flow, count).abs_diff(expected) <= 1, "cap {cap}");
        assert!(total(&flow, retries).abs_diff(10) <= 1, "cap {cap}");
        let before_retry: u64 = flow
            .buckets
            .iter()
            .filter(|b| b.start_ns < 1_350_000_000)
            .filter_map(|b| b.counters.get(count))
            .sum();
        assert!(before_retry.abs_diff(20) <= 1, "cap {cap}: {before_retry}");
    }
}

#[test]
fn flow_refresh_fires_during_limiter_transit_and_does_not_restart_at_checkout() {
    let limiter = json!({
        "id":"limiter", "kind":"rate_limiter", "algorithm":"token_bucket",
        "rate_per_s":1000, "burst":1000, "window_ms":1000, "scope":{"kind":"global"},
        "on_backend_down":"fail_open",
        "backend_rtt":{"kind":"constant","ns":90_000_000}
    });
    let mut design = common::edge_design(&[limiter]);
    common::drop_box(&mut design, "pay");
    common::push_box(
        &mut design,
        json!({
            "id":"backend", "kind":"cache_kv", "flavor":"valkey",
            "cmd_time":{"kind":"constant", "ns":20_000},
            "script_time":{"kind":"constant", "ns":50_000},
            "strategy":{"kind":"lua_reservation"}
        }),
    );
    common::push_link(&mut design, "limiter", "backend", "ratelimit_backend");
    common::set_box(&mut design, "checkout", "/idempotency", json!(false));
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(&mut design, "checkout", "/pool_size", json!(64));
    common::set_box(
        &mut design,
        "checkout",
        "/app_time",
        json!({"kind":"constant", "ns":80_000_000}),
    );
    let count = r#"refreshes_total{box="buyers"}"#;
    let mut traffic = scenario(10, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(150);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":100}});
    traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":4});
    for rtt in [90_000_000, 180_000_000] {
        common::set_box(&mut design, "limiter", "/backend_rtt/ns", json!(rtt));
        let mut req = flow_request(design.clone(), traffic.clone(), 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert_eq!(exact.counters[count], 40);
        assert!(total(&flow, count).abs_diff(40) <= 1, "RTT {rtt}");
        for (start_ns, end_ns, expected) in [
            (40_000_000, 90_000_000, 20),
            (120_000_000, 150_000_000, 10),
            (290_000_000, 330_000_000, 10),
        ] {
            let seen: u64 = flow
                .buckets
                .iter()
                .filter(|b| (start_ns..end_ns).contains(&b.start_ns))
                .filter_map(|b| b.counters.get(count))
                .sum();
            assert!(
                seen.abs_diff(expected) <= 1,
                "RTT {rtt} at {start_ns}: {seen}"
            );
        }
    }
}

#[test]
fn flow_cdn_origin_hold_cancels_refresh_but_warm_hits_keep_it() {
    let mut cdn = testdata("flashsale/box-defaults.json")["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["edge_time"] = json!({"kind":"constant", "ns":60_000_000});
    cdn["origin_time"] = json!({"kind":"constant", "ns":200_000_000});
    cdn["origin_concurrency"] = json!(16);
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(150);
    traffic["buyers"]["arrival"] = json!({"kind":"waves", "count":2, "window_ms":1,"gap_ms":700});
    traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":2});
    let count = r#"refreshes_total{box="buyers"}"#;
    for collapsing in [true, false] {
        cdn["collapsing"] = json!(collapsing);
        let mut design = common::edge_design(&[cdn.clone()]);
        common::drop_box(&mut design, "pay");
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        common::set_box(&mut design, "checkout", "/pool_size", json!(64));
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant", "ns":60_000_000}),
        );
        let mut req = flow_request(design, traffic.clone(), 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert_eq!(exact.counters[count], 8, "collapsing {collapsing}");
        assert!(
            total(&flow, count).abs_diff(8) <= 1,
            "collapsing {collapsing}"
        );
        for buckets in [&flow.buckets, &exact.buckets] {
            let dates: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(count))
                .map(|b| b.start_ns)
                .collect();
            assert_eq!(dates, [740_000_000, 780_000_000], "collapsing {collapsing}");
        }
    }
}

#[test]
fn flow_room_refresh_preserves_immediate_timers_and_restarts_after_a_held_retry() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["outflow_per_s"] = json!(200);
    room["poll_ms"] = json!(100);
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["sale"] = json!({"start_ms":250,"clock_skew_max_ms":0});
    traffic["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":700});
    traffic["buyers"]["timeout_ms"] = json!(100);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":50}});
    traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":2});
    let refresh = r#"refreshes_total{box="buyers"}"#;
    let admitted = r#"admitted_total{box="room"}"#;
    let blocked = r#"requests_total{box="checkout",outcome="blocked"}"#;
    for mode in ["fifo", "fair_timestamp", "shuffled_prequeue", "random"] {
        room["mode"] = json!(mode);
        let mut design = common::edge_design(&[room.clone()]);
        common::drop_box(&mut design, "pay");
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        common::set_box(&mut design, "checkout", "/pool_size", json!(64));
        common::set_box(&mut design, "checkout", "/idempotency", json!(false));
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant","ns":130_000_000}),
        );
        let mut req = flow_request(design, traffic.clone(), 2_000);
        req.options.bucket_ms = 10;
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [(refresh, 16), (admitted, 8), (blocked, 0)] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "{mode} {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "{mode} {label}: {}",
                total(&flow, label)
            );
        }
        for buckets in [&flow.buckets, &exact.buckets] {
            let first: u64 = buckets
                .iter()
                .filter(|b| b.start_ns < 700_000_000)
                .map(|b| {
                    if let Some(&count) = b.counters.get(refresh) {
                        assert!(b.start_ns >= 440_000_000, "{mode} at {}", b.start_ns);
                        count
                    } else {
                        0
                    }
                })
                .sum();
            assert!(first.abs_diff(8) <= 1, "{mode}: {first}");
        }
    }
}

#[test]
fn flow_room_refresh_reenters_when_the_original_session_expires() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["outflow_per_s"] = json!(1000);
    room["session_ms"] = json!(30);
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
    traffic["buyers"]["timeout_ms"] = json!(150);
    traffic["buyers"]["refresh"] = json!({"after_ms":50,"max":1});
    let mut design = common::edge_design(&[room]);
    common::drop_box(&mut design, "pay");
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(&mut design, "checkout", "/pool_size", json!(64));
    common::set_box(
        &mut design,
        "checkout",
        "/app_time",
        json!({"kind":"constant","ns":90_000_000}),
    );
    let mut req = flow_request(design, traffic, 300);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (label, expected) in [
        (r#"refreshes_total{box="buyers"}"#, 4),
        (r#"admitted_total{box="room"}"#, 8),
        (r#"requests_total{box="checkout",outcome="blocked"}"#, 0),
    ] {
        assert_eq!(
            exact.counters.get(label).copied().unwrap_or(0),
            expected,
            "{label}"
        );
        assert!(
            total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
            "{label}: {}",
            total(&flow, label)
        );
    }
}

#[test]
fn flow_downstream_room_refresh_respects_limiter_transit_and_room_holds() {
    let mut traffic = scenario(1, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
    traffic["buyers"]["timeout_ms"] = json!(500);
    traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":1});
    let refresh = r#"refreshes_total{box="buyers"}"#;
    let admitted = r#"admitted_total{box="room"}"#;
    let allowed = r#"requests_total{box="limiter",outcome="allowed"}"#;
    for (rtt, outflow, max, refresh_count, admitted_at) in [
        (10, 10_000, 1, 1, 30),
        (10, 4, 1, 0, 250),
        (40, 4, 1, 1, 250),
        (80, 4, 1, 1, 250),
        (80, 4, 2, 1, 250),
        (80, 10_000, 2, 2, 100),
    ] {
        traffic["buyers"]["refresh"]["max"] = json!(max);
        let mut design = room_with_delayed_limiter(false, rtt * 1_000_000, outflow);
        common::set_box(&mut design, "room", "/max_active", json!(null));
        common::set_box(&mut design, "checkout", "/app_time/ns", json!(100_000_000));
        let mut req = flow_request(design, traffic.clone(), 1_000);
        req.options.bucket_ms = 10;
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        req.engine = failcraft_schema::EngineKind::Flow;
        let flow = run_flow(&req);
        for (metric, count) in [
            (refresh, refresh_count),
            (allowed, 1 + refresh_count),
            (admitted, 1),
            (CONFIRMED, 1),
        ] {
            assert_eq!(exact.counters.get(metric).copied().unwrap_or(0), count);
            assert_eq!(
                total(&flow, metric),
                count,
                "RTT {rtt}, outflow {outflow}, max {max}: {metric}"
            );
        }
        for buckets in [&exact.buckets, &flow.buckets] {
            let first_admit = buckets.iter().find(|b| b.counters.contains_key(admitted));
            assert_eq!(
                first_admit.map(|b| b.start_ns),
                Some(admitted_at * 1_000_000)
            );
            let refresh_ticks: Vec<_> = buckets
                .iter()
                .filter(|b| b.counters.contains_key(refresh))
                .map(|b| b.start_ns)
                .collect();
            assert_eq!(
                refresh_ticks,
                [60_000_000, 100_000_000][..refresh_count as usize]
            );
        }
    }
}

#[test]
fn flow_downstream_room_refresh_reuses_sessions_after_cdn_hits() {
    let defaults = testdata("flashsale/box-defaults.json");
    let mut cdn = defaults["cdn"].clone();
    cdn["id"] = json!("cdn");
    cdn["kind"] = json!("cdn");
    cdn["edge_time"] = json!({"kind":"constant","ns":60_000_000});
    cdn["origin_time"] = json!({"kind":"constant","ns":200_000_000});
    cdn["origin_concurrency"] = json!(16);
    let mut room = defaults["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["outflow_per_s"] = json!(10_000);
    room["max_active"] = json!(null);
    let mut design = common::edge_design(&[cdn, room]);
    common::drop_box(&mut design, "pay");
    common::set_box(
        &mut design,
        "pg",
        "/strategy",
        json!({"kind":"conditional_update"}),
    );
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(&mut design, "checkout", "/pool_size", json!(64));
    common::set_box(&mut design, "checkout", "/app_time/ns", json!(120_000_000));
    let mut traffic = scenario(8, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["timeout_ms"] = json!(250);
    traffic["buyers"]["arrival"] = json!({"kind":"waves","count":2,"window_ms":1,"gap_ms":700});
    traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":2});
    let mut req = flow_request(design, traffic, 2_000);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for label in [
        r#"refreshes_total{box="buyers"}"#,
        r#"admitted_total{box="room"}"#,
    ] {
        assert_eq!(exact.counters[label], 8, "Exact {label}");
        assert_eq!(total(&flow, label), 8, "Flow {label}");
    }
    assert_eq!(exact.counters[CONFIRMED], 8);
    let confirmed = flow.engine.model().facts().confirmed;
    assert!(
        (confirmed - 8.0).abs() < 0.001,
        "Flow confirmed mass: {confirmed}"
    );
}

#[test]
fn flow_room_refresh_carries_its_session_through_limiter_transit() {
    let mut design = room_with_delayed_limiter(true, 70_000_000, 1000);
    common::set_box(&mut design, "room", "/max_active", json!(null));
    common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
    common::set_box(&mut design, "checkout", "/pool_size", json!(64));
    common::set_box(
        &mut design,
        "checkout",
        "/app_time",
        json!({"kind":"constant","ns":100_000_000}),
    );
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
    traffic["buyers"]["timeout_ms"] = json!(300);
    traffic["buyers"]["refresh"] = json!({"after_ms":40,"max":1});
    for (session_ms, blocked) in [(80, 4), (1000, 0)] {
        common::set_box(&mut design, "room", "/session_ms", json!(session_ms));
        let mut req = flow_request(design.clone(), traffic.clone(), 600);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (r#"refreshes_total{box="buyers"}"#, 4),
            (r#"admitted_total{box="room"}"#, 4),
            (
                r#"requests_total{box="checkout",outcome="blocked"}"#,
                blocked,
            ),
            (CONFIRMED, 4),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "TTL {session_ms} {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "TTL {session_ms} {label}: {}",
                total(&flow, label)
            );
        }
    }
}

#[test]
fn flow_room_retry_with_patience_reenters_after_session_expiry() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("random");
    room["outflow_per_s"] = json!(1000);
    let mut traffic = scenario(4, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
    traffic["buyers"]["timeout_ms"] = json!(60);
    traffic["buyers"]["retry"] = json!({"max_attempts":2,"backoff":{"kind":"fixed","ms":10}});
    for (session_ms, patience_ms, extra_tickets, retries) in
        // patience never cuts a retry: 68 ms behaves as 120 ms
        [(30, 120, 4, 4), (1000, 120, 0, 4), (30, 68, 4, 4)]
    {
        room["session_ms"] = json!(session_ms);
        traffic["buyers"]["patience_ms"] = json!(patience_ms);
        let mut design = common::edge_design(&[room.clone()]);
        common::drop_box(&mut design, "pay");
        common::set_box(
            &mut design,
            "pg",
            "/strategy",
            json!({"kind":"conditional_update"}),
        );
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(64));
        common::set_box(&mut design, "checkout", "/pool_size", json!(64));
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant","ns":85_000_000}),
        );
        let mut req = flow_request(design, traffic.clone(), 400);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        for (label, expected) in [
            (r#"admitted_total{box="room"}"#, 4 + extra_tickets),
            (r#"retries_total{box="buyers"}"#, retries),
            (r#"abandoned_total{box="buyers"}"#, 4 - retries),
            (r#"requests_total{box="checkout",outcome="blocked"}"#, 0),
            (CONFIRMED, 4),
        ] {
            assert_eq!(
                exact.counters.get(label).copied().unwrap_or(0),
                expected,
                "TTL {session_ms}, patience {patience_ms}: {label}"
            );
            assert!(
                total(&flow, label).abs_diff(expected) <= u64::from(expected > 0),
                "TTL {session_ms}, patience {patience_ms}: {label} = {}",
                total(&flow, label)
            );
        }
    }
}

#[test]
fn flow_room_only_checkout_honors_session_verification_after_queueing() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["outflow_per_s"] = json!(1000);
    room["session_ms"] = json!(30);
    let mut traffic = scenario(5, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["sale"] = json!({"start_ms":1,"clock_skew_max_ms":0});
    traffic["buyers"]["think_time"] = json!({"kind":"constant","ns":20_000_000});
    let blocked = r#"requests_total{box="checkout",outcome="blocked"}"#;
    for (mode, verify, expected) in [
        ("fifo", false, 0),
        ("fifo", true, 4),
        ("fair_timestamp", true, 4),
        ("shuffled_prequeue", true, 4),
        ("random", true, 4),
    ] {
        room["mode"] = json!(mode);
        room["verify_at_checkout"] = json!(verify);
        let mut design = common::edge_design(&[room.clone()]);
        common::drop_box(&mut design, "pay");
        common::set_box(&mut design, "checkout", "/replicas", json!(1));
        common::set_box(&mut design, "checkout", "/threads_per_replica", json!(1));
        common::set_box(
            &mut design,
            "checkout",
            "/app_time",
            json!({"kind":"constant","ns":240_000_000}),
        );
        let mut req = flow_request(design, traffic.clone(), 4_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert_eq!(exact.counters.get(blocked).copied().unwrap_or(0), expected);
        assert_eq!(exact.counters[CONFIRMED], 5 - expected);
        assert!(
            total(&flow, blocked).abs_diff(expected) <= u64::from(verify),
            "{mode} verify {verify}: {}",
            total(&flow, blocked)
        );
        assert!(
            total(&flow, CONFIRMED).abs_diff(5 - expected) <= 1,
            "{mode} verify {verify}: {} confirmed",
            total(&flow, CONFIRMED)
        );
    }
}

#[test]
fn flow_fifo_room_abandons_waiters_at_the_patience_deadline() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["outflow_per_s"] = json!(20);
    let mut traffic = scenario(100, 100, 1);
    set(&mut traffic, "/skus/0/per_user_limit", json!(1));
    traffic["buyers"]["patience_ms"] = json!(200);
    let mut req = flow_request(common::edge_design(&[room]), traffic, 3000);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    let admitted = r#"admitted_total{box="room"}"#;
    assert!(total(&flow, abandoned) >= 95);
    assert!(total(&flow, abandoned).abs_diff(exact.counters[abandoned]) <= 1);
    assert!(total(&flow, admitted).abs_diff(exact.counters[admitted]) <= 1);
    assert!(*gauges(&flow, r#"queue_depth{box="room"}"#).last().unwrap() < 1e-8);
}

#[test]
fn flow_fair_timestamp_patience_preserves_ticket_order() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fair_timestamp");
    room["outflow_per_s"] = json!(40);
    room["poll_ms"] = json!(100);
    let mut traffic = scenario(20, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    let design = common::edge_design(&[room]);
    let admitted = r#"admitted_total{box="room"}"#;
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    for patience_ms in [100, 200] {
        traffic["buyers"]["patience_ms"] = json!(patience_ms);
        let mut req = flow_request(design.clone(), traffic.clone(), 1_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert_eq!(exact.counters[admitted], 4, "{patience_ms}");
        assert_eq!(exact.counters[abandoned], 16, "{patience_ms}");
        assert!(total(&flow, admitted).abs_diff(exact.counters[admitted]) <= 1);
        assert!(total(&flow, abandoned).abs_diff(exact.counters[abandoned]) <= 1);
    }
    traffic["buyers"]["arrival"] = json!({"kind":"waves", "count":2, "window_ms":1, "gap_ms":225});
    traffic["buyers"]["patience_ms"] = json!(125);
    let mut req = flow_request(design, traffic, 1_000);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    assert_eq!(exact.counters[admitted], 7);
    assert_eq!(exact.counters[abandoned], 13);
    assert!(total(&flow, admitted).abs_diff(exact.counters[admitted]) <= 1);
    assert!(total(&flow, abandoned).abs_diff(exact.counters[abandoned]) <= 1);
    for buckets in [&flow.buckets, &exact.buckets] {
        assert!(
            buckets
                .iter()
                .filter(|b| b.start_ns >= 130_000_000 && b.end_ns <= 320_000_000)
                .all(|b| !b.counters.contains_key(admitted))
        );
    }
}

#[test]
fn flow_random_room_patience_expires_tickets_between_polls() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("random");
    room["outflow_per_s"] = json!(40);
    room["poll_ms"] = json!(100);
    let d = common::edge_design(&[room]);
    let mut traffic = scenario(20, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    let admitted = r#"admitted_total{box="room"}"#;
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    for (patience_ms, admitted_count) in [(50, 0), (100, 4), (200, 4)] {
        traffic["buyers"]["patience_ms"] = json!(patience_ms);
        let mut req = flow_request(d.clone(), traffic.clone(), 1_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        assert_eq!(
            exact.counters.get(admitted).copied().unwrap_or(0),
            admitted_count,
            "{patience_ms}"
        );
        assert_eq!(total(&flow, admitted), admitted_count, "{patience_ms}");
        assert_eq!(exact.counters[abandoned], 20 - admitted_count);
        assert!(total(&flow, abandoned).abs_diff(20 - admitted_count) <= 1);
    }
    traffic["buyers"]["arrival"] = json!({"kind":"waves", "count":2, "window_ms":1, "gap_ms":225});
    traffic["buyers"]["patience_ms"] = json!(125);
    let mut req = flow_request(d, traffic, 1_000);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    // Unlike a ranked ticket, an abandoned random ticket never uses the admission quota.
    assert_eq!(exact.counters[admitted], 13);
    assert!(total(&flow, admitted).abs_diff(13) <= 1);
    assert!(total(&flow, abandoned).abs_diff(7) <= 1);
    for buckets in [&flow.buckets, &exact.buckets] {
        assert!(
            buckets
                .iter()
                .any(|b| (220_000_000..240_000_000).contains(&b.start_ns)
                    && b.counters.get(admitted).is_some_and(|&n| n >= 4))
        );
    }
}

#[test]
fn flow_shuffled_prequeue_patience_expires_old_cohorts_before_open() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("shuffled_prequeue");
    room["outflow_per_s"] = json!(2000);
    let mut traffic = scenario(1_000, 2_000, 100);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["sale"] = json!({"start_ms":500, "clock_skew_max_ms":400});
    traffic["buyers"]["patience_ms"] = json!(200);
    let mut req = flow_request(common::edge_design(&[room]), traffic, 2_000);
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    let admitted = r#"admitted_total{box="room"}"#;
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    let mut pre_sale_abandoned = Vec::new();
    for buckets in [&flow.buckets, &exact.buckets] {
        let pre_sale = buckets.iter().filter(|b| b.end_ns <= 500_000_000);
        assert!(pre_sale.clone().all(|b| !b.counters.contains_key(admitted)));
        pre_sale_abandoned.push(
            pre_sale
                .map(|b| b.counters.get(abandoned).copied().unwrap_or(0))
                .sum::<u64>(),
        );
    }
    assert!(
        pre_sale_abandoned.iter().all(|&n| n > 200),
        "{pre_sale_abandoned:?}"
    );
    assert!(
        pre_sale_abandoned[0].abs_diff(pre_sale_abandoned[1]) <= 30,
        "{pre_sale_abandoned:?}"
    );
    assert!(total(&flow, admitted).abs_diff(exact.counters[admitted]) <= 30);
    assert!(total(&flow, abandoned).abs_diff(exact.counters[abandoned]) <= 30);
    assert!(total(&flow, admitted).saturating_add(total(&flow, abandoned)) >= 999);
}

/// A `Retry-After` wait past patience still retries: the loadgen checks patience only before polls.
#[test]
fn flow_retry_after_ignores_the_buyer_patience() {
    let mut limiter = testdata("flashsale/box-defaults.json")["rate_limiter"].clone();
    limiter["id"] = json!("limiter");
    limiter["kind"] = json!("rate_limiter");
    limiter["rate_per_s"] = json!(5);
    limiter["burst"] = json!(5);
    limiter["retry_after_ms"] = json!(1_000);
    let design = common::edge_design(&[limiter]);
    let mut traffic = scenario(20, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["retry"] = json!({"max_attempts":2, "backoff":{"kind":"fixed", "ms":10}});
    let abandoned = r#"abandoned_total{box="buyers"}"#;
    let retries = r#"retries_total{box="buyers"}"#;
    for (patience_ms, expected) in [(999, [0, 15]), (1_000, [0, 15])] {
        traffic["buyers"]["patience_ms"] = json!(patience_ms);
        let mut req = flow_request(design.clone(), traffic.clone(), 3_000);
        let flow = run_flow(&req);
        req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&req);
        let labels = [abandoned, retries];
        assert_eq!(
            labels.map(|label| exact.counters.get(label).copied().unwrap_or(0)),
            expected
        );
        assert_eq!(labels.map(|label| total(&flow, label)), expected);
    }
}

#[test]
fn flow_fifo_room_retry_patience_uses_age_from_the_original_ticket() {
    let mut room = testdata("flashsale/box-defaults.json")["waiting_room"].clone();
    room["id"] = json!("room");
    room["kind"] = json!("waiting_room");
    room["mode"] = json!("fifo");
    room["outflow_per_s"] = json!(1000);
    room["max_active"] = json!(10);
    room["sync_ms"] = json!(10);
    let mut d = common::edge_design(&[room]);
    common::set_box(&mut d, "checkout", "/idempotency", json!(false));
    common::set_box(
        &mut d,
        "checkout",
        "/app_time",
        json!({"kind":"constant", "ns":200_000_000}),
    );
    let mut traffic = scenario(20, 100, 1);
    traffic["skus"][0]["per_user_limit"] = json!(1);
    traffic["buyers"]["arrival"] = json!({"kind":"waves", "count":2, "window_ms":1, "gap_ms":70});
    traffic["buyers"]["timeout_ms"] = json!(60);
    traffic["buyers"]["patience_ms"] = json!(150);
    traffic["buyers"]["retry"] = json!({"max_attempts":3, "backoff":{"kind":"fixed", "ms":30}});
    let mut req = flow_request(d, traffic, 3_000);
    req.options.bucket_ms = 10;
    let flow = run_flow(&req);
    req.engine = failcraft_schema::EngineKind::Exact;
    let exact = run(&req);
    for (label, expected) in [
        // retries run past patience; only room polls past it abandon
        (r#"admitted_total{box="room"}"#, 10),
        (r#"retries_total{box="buyers"}"#, 20),
        (r#"abandoned_total{box="buyers"}"#, 10),
    ] {
        assert_eq!(exact.counters[label], expected, "Exact {label}");
        assert!(
            total(&flow, label).abs_diff(expected) <= 1,
            "Flow {label}: {}",
            total(&flow, label)
        );
    }
    let retry_count = r#"retries_total{box="buyers"}"#;
    for buckets in [&flow.buckets, &exact.buckets] {
        let retry = buckets
            .iter()
            .find(|b| b.counters.contains_key(retry_count))
            .unwrap();
        assert!(
            (60_000_000..80_000_000).contains(&retry.start_ns),
            "{retry:?}"
        );
    }
    assert!(
        gauges(&flow, r#"active_sessions{box="room"}"#)
            .last()
            .unwrap()
            .abs()
            < 1e-8
    );
}

#[test]
fn flow_checkout_can_reject_fast_clocks_before_sale() {
    let mut traffic = scenario(200, 50, 1000);
    set(&mut traffic, "/skus/0/per_user_limit", json!(1));
    set(
        &mut traffic,
        "/sale",
        json!({"start_ms": 10000, "clock_skew_max_ms": 3000}),
    );
    let mut design = preset("04-conditional-update");
    let trust_clock = run_flow(&flow_request(design.clone(), traffic.clone(), 20_000));
    set(&mut design, "/boxes/2/reject_before_start", json!(true));
    let enforce_start = run_flow(&flow_request(design, traffic, 20_000));
    let confirmed_before_open = |r: &FlowRun| {
        r.buckets
            .iter()
            .filter(|b| b.end_ns <= 10_000_000_000)
            .map(|b| b.counters.get(CONFIRMED).copied().unwrap_or(0))
            .sum::<u64>()
    };
    assert!(confirmed_before_open(&trust_clock) > 0);
    assert_eq!(confirmed_before_open(&enforce_start), 0);
    assert!(
        total(
            &enforce_start,
            r#"requests_total{box="checkout",outcome="not_started"}"#
        ) > 0
    );
}

/// Stock 0, so every try is sold out; one try and no double clicks, so every buyer resolves
/// exactly once. 4 threads answer ~1,200 sold-outs a second, so the run lasts 10 s.
#[test]
fn flow_client_resolves_every_try() {
    let r = run_flow(&flow_request(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        scenario(10_000, 0, 1_000),
        10_000,
    ));
    let outcomes: u64 = r
        .counters
        .iter()
        .filter(|(id, _)| id.starts_with(r#"requests_total{box="buyers","#))
        .map(|(_, n)| n)
        .sum();
    assert_eq!(outcomes, 10_000);
    assert_eq!(
        r.counters[r#"requests_total{box="buyers",outcome="sold_out"}"#],
        10_000
    );
}

const CONFIRMED: &str = r#"orders_confirmed_total{sku="sku-0"}"#;

/// Counter `id` per bucket (0 where it did not move).
fn per_bucket(r: &FlowRun, id: &str) -> Vec<u64> {
    r.buckets
        .iter()
        .map(|b| b.counters.get(id).copied().unwrap_or(0))
        .collect()
}

/// Gauge `id` per bucket.
fn gauges(r: &FlowRun, id: &str) -> Vec<f64> {
    r.buckets.iter().map(|b| b.gauges[id]).collect()
}

fn total(r: &FlowRun, id: &str) -> u64 {
    r.counters.get(id).copied().unwrap_or(0)
}

/// Σ of every counter whose id starts with `prefix`.
fn total_prefix(r: &FlowRun, prefix: &str) -> u64 {
    r.counters
        .iter()
        .filter(|(id, _)| id.starts_with(prefix))
        .map(|(_, n)| n)
        .sum()
}

/// `tiny()` with 64 threads and connections and a 60 s DB timeout.
fn wide(strategy: serde_json::Value) -> serde_json::Value {
    let mut d = tiny(strategy, "read_committed");
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    set(&mut d, "/boxes/1/db_timeout_ms", json!(60_000));
    d
}

/// Select-for-update with 2,000 offers a second against a 3.9 ms hold: the lock saturates.
fn lock_rate_run() -> FlowRun {
    let mut s = scenario(20_000, 1_000_000, 10_000);
    set(&mut s, "/buyers/timeout_ms", json!(60_000));
    run_flow(&flow_request(
        wide(json!({"kind": "select_for_update"})),
        s,
        10_000,
    ))
}

#[test]
fn flow_lock_rate_matches_one_over_hold() {
    let r = lock_rate_run();
    let got: u64 = per_bucket(&r, CONFIRMED)[20..100].iter().sum();
    let want = 8.0 / 0.0039;
    assert!((got as f64 - want).abs() <= 0.03 * want, "{got} vs {want}");
}

#[test]
fn flow_cpu_busy_bounded_by_cores() {
    let r = lock_rate_run();
    let busy = gauges(&r, r#"cpu_busy{box="pg"}"#);
    assert!(busy.iter().any(|&b| b > 0.0));
    for (i, b) in busy.into_iter().enumerate() {
        assert!(b <= 4.0 + 1e-9, "bucket {i}: {b}");
    }
}

#[test]
fn flow_conditional_update_never_oversells() {
    let r = run_flow(&flow_request(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        scenario(10_000, 100, 1_000),
        10_000,
    ));
    assert!(total(&r, CONFIRMED) <= 100, "{}", total(&r, CONFIRMED));
    for (i, t) in gauges(&r, r#"stock_true{sku="sku-0"}"#)
        .into_iter()
        .enumerate()
    {
        assert!(t >= 0.0, "bucket {i}: {t}");
    }
    let sold_out = total(&r, r#"requests_total{box="buyers",outcome="sold_out"}"#);
    assert!(sold_out >= 9_800, "{sold_out}");
    assert!(r.engine.model().facts().confirmed <= 100.0);
}

/// 64 threads, so the lock queue can outgrow the 50 ms DB timeout. With `tiny()`'s 4 threads
/// the lock never queues past 4 holds (≈ 12 ms) and the exact engine has no timeout either.
#[test]
fn flow_db_timeout_reneges_and_retries() {
    let mut d = wide(json!({"kind": "select_for_update"}));
    set(&mut d, "/boxes/1/db_timeout_ms", json!(50));
    set(
        &mut d,
        "/boxes/1/retry",
        json!({"max_attempts": 3, "backoff": {"kind": "fixed", "ms": 10}}),
    );
    let r = run_flow(&flow_request(d, scenario(20_000, 1_000_000, 2_000), 5_000));
    assert!(total(&r, r#"errors_total{box="checkout",code="timeout"}"#) > 0);
    assert!(total(&r, r#"retries_total{box="checkout"}"#) > 0);
}

/// 4 replicas × pool 50 over `max_connections` 20: an effective 5 connections a replica. 8
/// threads a replica (not 4) so requests can outnumber connections; with 4 the exact engine
/// opens at most 16 connections and is never refused.
#[test]
fn flow_too_many_clients_surfaces() {
    let mut d = tiny(json!({"kind": "select_for_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(4));
    set(&mut d, "/boxes/1/pool_size", json!(50));
    set(&mut d, "/boxes/1/threads_per_replica", json!(8));
    set(&mut d, "/boxes/2/max_connections", json!(20));
    let r = run_flow(&flow_request(d, scenario(20_000, 1_000_000, 2_000), 5_000));
    assert!(
        total(
            &r,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
    assert_eq!(r.summary.events_processed, 5_000);
}

/// Offered = 1.05 × the 625/s lock capacity of a 1.6 ms conditional-update hold.
#[test]
fn flow_overload_edge_is_stable() {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d, "/boxes/1/pool_size", json!(64));
    let r = run_flow(&flow_request(d, scenario(6_563, 1_000_000, 10_000), 10_000));
    for (i, q) in gauges(&r, r#"queue_depth{box="checkout"}"#)
        .into_iter()
        .enumerate()
    {
        assert!(q >= 0.0, "bucket {i}: {q}");
    }
    let c = per_bucket(&r, CONFIRMED);
    let window = &c[30..100];
    let (lo, hi) = (window.iter().min().unwrap(), window.iter().max().unwrap());
    assert!(*lo > 0 && *hi as f64 / *lo as f64 <= 1.25, "{window:?}");
    // cumulative confirmed never falls: with no restores yet, the true stock never rises
    let stock = gauges(&r, r#"stock_true{sku="sku-0"}"#);
    for (i, w) in stock.windows(2).enumerate() {
        assert!(w[1] <= w[0], "bucket {}: {} after {}", i + 1, w[1], w[0]);
    }
    assert!(stock[stock.len() - 1] < 1_000_000.0);
}

#[test]
fn flow_lb_shares_round_robin() {
    let d = design(
        vec![
            json!({"id": "buyers", "kind": "buyers"}),
            json!({"id": "lb", "kind": "load_balancer", "algorithm": "round_robin"}),
            checkout_box("a"),
            {
                let mut b = checkout_box("b");
                b["replicas"] = json!(3);
                b
            },
            pg_box(
                "pg",
                json!({"kind": "conditional_update"}),
                "read_committed",
            ),
        ],
        &[
            ("buyers", "lb", "http"),
            ("lb", "a", "http"),
            ("lb", "b", "http"),
            ("a", "pg", "stock_store"),
            ("b", "pg", "stock_store"),
        ],
    );
    let r = run_flow(&flow_request(d, scenario(4_000, 1_000_000, 1_000), 5_000));
    let forwarded = total(&r, r#"requests_total{box="lb",outcome="forwarded"}"#);
    assert!(forwarded.abs_diff(4_000) <= 1, "{forwarded}");
    let a = total_prefix(&r, r#"requests_total{box="a","#);
    let b = total_prefix(&r, r#"requests_total{box="b","#);
    assert!(a > 0);
    assert!(
        (b as f64 - 3.0 * a as f64).abs() <= 0.01 * 3.0 * a as f64,
        "a {a} b {b}"
    );
}

/// The flow walks `program()`, which has the P2a strategies only: anything else is an error,
/// never a panic.
#[test]
fn flow_redis_lock_builds_and_succeeds_without_pauses() {
    let mut b = testdata("flashsale/box-defaults.json")["cache_kv"].clone();
    b["id"] = json!("kv");
    b["kind"] = json!("cache_kv");
    let mut pg = pg_box(
        "pg",
        json!({"kind": "redis_lock", "ttl_ms": 1000, "fencing": true}),
        "read_committed",
    );
    pg["max_connections"] = json!(100);
    let d = design(
        vec![buyers(), checkout_box("checkout"), pg, b],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "pg", "stock_store"),
            ("checkout", "kv", "lock_backend"),
        ],
    );
    let r = run_flow(&flow_request(d, scenario(100, 20, 500), 10_000));
    assert_eq!(
        check(&summary_of(r), failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );
}

/// Preset `name` on `alibaba-2012-mini` for 60 s, `/boxes/3/isolation` set when `iso` is given.
fn preset_run(name: &str, iso: Option<&str>) -> FlowRun {
    let mut d = preset(name);
    if let Some(iso) = iso {
        set(&mut d, "/boxes/3/isolation", json!(iso));
    }
    run_flow(&flow_request(d, scenario_file("alibaba-2012-mini"), 60_000))
}

#[test]
fn flow_p5_group_commit_beats_p4_throughput() {
    let run = |name| {
        let mut d = preset(name);
        // Leave enough checkout and connection capacity for the hot row to limit throughput.
        set(&mut d, "/boxes/2/replicas", json!(128));
        set(&mut d, "/boxes/3/max_connections", json!(1280));
        run_flow(&flow_request(d, scenario_file("alibaba-2012-mini"), 60_000))
    };
    let p5 = run("05-group-commit");
    let p4 = run("04-conditional-update");
    let early = |r: &FlowRun| per_bucket(r, CONFIRMED)[..5].iter().sum::<u64>();
    assert!(
        early(&p5) > early(&p4),
        "p5 {} vs p4 {}",
        early(&p5),
        early(&p4)
    );
    assert!(
        p5.buckets
            .iter()
            .filter_map(|b| b.histograms.get(r#"batch_size{box="pg"}"#))
            .any(|h| h.max_ns > 1 && h.max_ns <= 32)
    );
    assert_eq!(
        check(&summary_of(p5), failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );
}

const STOCK_TRUE: &str = r#"stock_true{sku="sku-0"}"#;

#[test]
fn flow_naive_rc_oversells() {
    let r = preset_run("01-naive-rmw", None);
    assert!(total(&r, CONFIRMED) > 500, "{}", total(&r, CONFIRMED));
    let last = r.buckets.last().unwrap().gauges[STOCK_TRUE];
    assert!(last < 0.0, "{last}");
}

#[test]
fn flow_mysql_rr_naive_loses_updates() {
    let mut d = preset("01-naive-rmw");
    set(
        &mut d,
        "/boxes/3",
        my_box("pg", json!({"kind": "naive_rmw"}), "repeatable_read"),
    );
    let req = flow_request(d, scenario_file("alibaba-2012-mini"), 60_000);
    let estimated = run_flow(&req);
    let exact = run(&failcraft_schema::RunRequest {
        engine: failcraft_schema::EngineKind::Exact,
        ..req
    });
    let aborts = r#"errors_total{box="checkout",code="40001"}"#;
    assert_eq!(total(&estimated, aborts), 0);
    assert_eq!(exact.counters.get(aborts).copied().unwrap_or_default(), 0);
    let actual: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(exact.summary.sim_summary).unwrap();
    for s in [summary_of(estimated), actual] {
        assert_eq!(
            check(&s, failcraft_schema::CheckId::Oversold).status,
            failcraft_schema::CheckStatus::Fail
        );
    }
}

#[test]
fn flow_mysql_deadlock_detection_caps_the_wait_queue() {
    let strategy = json!({"kind": "select_for_update"});
    let mut d = wide(strategy.clone());
    for field in ["pool_size", "threads_per_replica"] {
        set(&mut d, &format!("/boxes/1/{field}"), json!(512));
    }
    let mut store = my_box("pg", strategy, "repeatable_read");
    store["max_connections"] = json!(512);
    store["commit_time"] = json!({"kind": "constant", "ns": 20_000_000});
    set(&mut d, "/boxes/2", store);
    let mut s = scenario(5_000, 100_000, 500);
    set(&mut s, "/buyers/timeout_ms", json!(60_000));
    let detected = run_flow(&flow_request(d.clone(), s.clone(), 4_000));
    set(&mut d, "/boxes/2/deadlock_detect", json!(false));
    let off = run_flow(&flow_request(d, s, 4_000));
    let deadlock = r#"errors_total{box="checkout",code="deadlock"}"#;
    assert!(total(&detected, deadlock) > 0);
    assert_eq!(total(&off, deadlock), 0);
}

#[test]
fn flow_yugabyte_raft_delay_reduces_hot_row_throughput() {
    let mut d = wide(json!({"kind": "select_for_update"}));
    let mut store = testdata("flashsale/box-defaults.json")["distributed_sql"].clone();
    store["id"] = json!("pg");
    store["kind"] = json!("distributed_sql");
    store["isolation"] = json!("read_committed");
    store["flavor"]["read_committed_enabled"] = json!(true);
    store["strategy"] = json!({"kind": "select_for_update"});
    store["raft_rtt"] = json!({"kind": "constant", "ns": 0});
    set(&mut d, "/boxes/2", store);
    let s = scenario(5_000, 100_000, 4_000);
    let fast = run_flow(&flow_request(d.clone(), s.clone(), 4_000));
    set(&mut d, "/boxes/2/raft_rtt/ns", json!(20_000_000));
    let slow = run_flow(&flow_request(d, s, 4_000));
    assert!(total(&slow, CONFIRMED) > 0);
    assert!(total(&fast, CONFIRMED) > 2 * total(&slow, CONFIRMED));
}

#[test]
fn flow_yugabyte_uses_effective_isolation() {
    let mut d = preset("01-naive-rmw");
    let mut store = testdata("flashsale/box-defaults.json")["distributed_sql"].clone();
    store["id"] = json!("pg");
    store["kind"] = json!("distributed_sql");
    store["isolation"] = json!("read_committed");
    store["strategy"] = json!({"kind": "naive_rmw"});
    set(&mut d, "/boxes/3", store);
    let s = scenario_file("alibaba-2012-mini");
    let rr = run_flow(&flow_request(d.clone(), s.clone(), 60_000));
    set(
        &mut d,
        "/boxes/3/flavor/read_committed_enabled",
        json!(true),
    );
    let rc = run_flow(&flow_request(d, s, 60_000));
    let aborts = r#"errors_total{box="checkout",code="40001"}"#;
    assert!(total(&rr, aborts) > 0);
    assert_eq!(total(&rc, aborts), 0);
    assert!(rc.engine.model().facts().truth < 0.0);
}

#[test]
fn flow_naive_rr_aborts_instead() {
    let r = preset_run("01-naive-rmw", Some("repeatable_read"));
    assert!(total(&r, CONFIRMED) <= 500, "{}", total(&r, CONFIRMED));
    let aborts = total(&r, r#"errors_total{box="checkout",code="40001"}"#);
    assert!(aborts > 0, "{aborts}");
}

#[test]
fn flow_optimistic_retries_and_stays_correct() {
    let r = preset_run("03-optimistic-retry", None);
    assert!(total(&r, CONFIRMED) <= 500, "{}", total(&r, CONFIRMED));
    let retries = total(&r, r#"retries_total{box="checkout"}"#);
    assert!(retries > 0, "{retries}");
}

#[test]
fn flow_correct_strategies_keep_row_equal_truth() {
    for name in ["02-select-for-update", "04-conditional-update"] {
        let r = preset_run(name, None);
        let row = gauges(&r, r#"stock_remaining{sku="sku-0"}"#);
        for (i, (s, t)) in row.into_iter().zip(gauges(&r, STOCK_TRUE)).enumerate() {
            assert!((s - t).abs() <= 1e-9, "{name} bucket {i}: {s} vs {t}");
        }
    }
}

const PAY_CAPTURED: &str = r#"requests_total{box="pay",outcome="captured"}"#;
const PAY_FAILED: &str = r#"requests_total{box="pay",outcome="failed"}"#;
const PAY_TIMEOUT: &str = r#"requests_total{box="pay",outcome="timeout"}"#;

/// `tiny(conditional_update)` with a payment box: `latency_ns` constant, `fail_prob`,
/// `timeout_ms`.
fn pay_design(latency_ns: u64, fail_prob: f64, timeout_ms: u32) -> serde_json::Value {
    common::with_pay(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        latency_ns,
        fail_prob,
        timeout_ms,
    )
}

#[test]
fn flow_payment_failures_restore_stock() {
    let r = run_flow(&flow_request(
        pay_design(10_000_000, 0.2, 2_000),
        scenario(5_000, 1_000_000, 5_000),
        20_000,
    ));
    let (failed, captured) = (total(&r, PAY_FAILED), total(&r, PAY_CAPTURED));
    let share = failed as f64 / (failed + captured) as f64;
    assert!((share - 0.2).abs() <= 0.005, "{failed} / {captured}");
    let last = r.buckets.last().unwrap().gauges[STOCK_TRUE];
    let sold = 1_000_000.0 - last;
    let confirmed = total(&r, CONFIRMED) as f64;
    assert!(confirmed > 0.0);
    assert!(
        (sold - confirmed).abs() <= 1.0,
        "sold {sold} confirmed {confirmed}"
    );
    let f = r.engine.model().facts();
    assert!(f.restored > 0.0 && (f.created - f.restored - f.confirmed).abs() <= 1.0);
}

/// The provider answers at 100 ms but the checkout gives up at 50 ms: every order is
/// restored, and every capture lands late.
#[test]
fn flow_late_captures_counted() {
    let r = run_flow(&flow_request(
        pay_design(100_000_000, 0.0, 50),
        scenario(1_000, 1_000_000, 1_000),
        10_000,
    ));
    assert!(total(&r, PAY_TIMEOUT) > 0);
    // late captures count as captures, as in the exact engine
    assert!(total(&r, PAY_CAPTURED) > 0);
    assert!(r.engine.model().facts().late_captures > 0.0);
    assert_eq!(total(&r, CONFIRMED), 0);
}

/// The conformance case `p1-naive-restore-undersell`.
#[test]
fn flow_naive_restore_can_undersell() {
    let mut d = preset("01-naive-rmw");
    set(
        &mut d,
        "/boxes/4/latency",
        json!({"kind": "exponential", "mean_ns": 100_000_000}),
    );
    set(&mut d, "/boxes/4/fail_prob", json!(0.2));
    set(&mut d, "/boxes/4/timeout_ms", json!(5000));
    let r = run_flow(&flow_request(d, scenario_file("undersell-demo"), 60_000));
    let f = r.engine.model().facts();
    assert!(f.false_sold_out > 0.0, "{f:?}");
}

/// `tiny(conditional_update)` with the given idempotency and per-user check; half the buyers
/// double-click 1 ms later (`dc_prob`, `dc_ns` override).
fn resend_run(
    idempotency: bool,
    check: &str,
    limit: Option<u32>,
    dc_prob: f64,
    dc_ns: u64,
) -> FlowRun {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/idempotency", json!(idempotency));
    set(&mut d, "/boxes/1/per_user_limit_check", json!(check));
    let mut s = scenario(5_000, 1_000_000, 5_000);
    set(&mut s, "/buyers/double_click_prob", json!(dc_prob));
    set(
        &mut s,
        "/buyers/double_click_delay",
        json!({"kind": "constant", "ns": dc_ns}),
    );
    set(&mut s, "/skus/0/per_user_limit", json!(limit));
    run_flow(&flow_request(d, s, 20_000))
}

#[test]
fn flow_idempotency_on_has_no_duplicates() {
    let r = resend_run(true, "none", None, 0.5, 1_000_000);
    let f = r.engine.model().facts();
    assert_eq!(f.duplicates, 0.0);
    // a double click replays its original: answered, but no second order
    assert!((f.created - 5_000.0).abs() <= 1.0, "{}", f.created);
    let answered = total_prefix(&r, r#"requests_total{box="buyers","#);
    assert!(answered.abs_diff(7_500) <= 2, "{answered}");
}

#[test]
fn flow_idempotency_off_duplicates() {
    let r = resend_run(false, "none", None, 0.5, 1_000_000);
    let d = r.engine.model().facts().duplicates;
    assert!(d > 0.0, "{d}");
}

#[test]
fn flow_unique_constraint_blocks_duplicates() {
    let r = resend_run(false, "unique_constraint", Some(1), 0.5, 1_000_000);
    assert_eq!(r.engine.model().facts().duplicates, 0.0);
    let limited = total(
        &r,
        r#"requests_total{box="buyers",outcome="limit_exceeded"}"#,
    );
    assert!(limited > 0, "{limited}");
}

#[test]
fn flow_naive_limit_check_needs_overlap() {
    let close = resend_run(false, "naive", Some(1), 1.0, 1_000_000);
    let over = close.engine.model().facts().over_limit;
    assert!(over > 1.0, "{over}");
    let apart = resend_run(false, "naive", Some(1), 1.0, 5_000_000_000);
    let over = apart.engine.model().facts().over_limit;
    assert!(over < 1.0, "{over}");
}

#[test]
fn flow_payment_latency_shows_in_client_latency() {
    let r = p04_run(60_000);
    let s: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(r.summary.sim_summary).unwrap();
    assert!(s.latency.p50_ns >= 120_000_000, "{:?}", s.latency);
}

#[test]
fn flow_idempotency_key_writes_add_latency_only_when_enabled() {
    // tiny(): stmt 300 µs, commit 1 ms constant, so the two key writes add 2.6 ms
    let p50 = |idem: bool| {
        let mut d = common::tiny(json!({"kind":"conditional_update"}), "read_committed");
        common::set(&mut d, "/boxes/1/idempotency", json!(idem));
        let r = common::run_flow(&common::flow_request(
            d,
            common::scenario(50, 100, 5000),
            10_000,
        ));
        summary_of(r).latency.p50_ns as i64
    };
    let (on, off) = (p50(true), p50(false));
    assert!((on - off - 2_600_000).abs() <= 100_000, "on {on} off {off}");
}

fn summary_of(r: FlowRun) -> failcraft_schema::FlashSaleSummary {
    serde_json::from_value(r.summary.sim_summary).unwrap()
}

fn check(
    s: &failcraft_schema::FlashSaleSummary,
    id: failcraft_schema::CheckId,
) -> &failcraft_schema::Check {
    s.checks.iter().find(|c| c.id == id).unwrap()
}

#[test]
fn flow_checks_are_estimates() {
    let s = summary_of(preset_run("01-naive-rmw", None));
    assert_eq!(s.checks.len(), 6);
    for c in &s.checks {
        assert!(c.estimate, "{:?}", c.id);
        assert!(c.uncertainty.is_some(), "{:?}", c.id);
        assert!(c.witnesses.is_empty(), "{:?}", c.id);
    }
    assert!(s.witness_events.is_empty());
    assert_eq!(s.checks[0].status, failcraft_schema::CheckStatus::Fail);
}

#[test]
fn flow_correct_strategies_pass_with_zero_interval() {
    use failcraft_schema::{CheckId, CheckStatus, Uncertainty};
    let s = summary_of(preset_run("04-conditional-update", None));
    for id in [CheckId::Oversold, CheckId::DuplicateOrders] {
        let c = check(&s, id);
        assert_eq!(c.value, 0.0, "{id:?}");
        assert_eq!(
            c.uncertainty,
            Some(Uncertainty { lo: 0.0, hi: 0.0 }),
            "{id:?}"
        );
        assert_eq!(c.status, CheckStatus::Pass, "{id:?}");
    }
}

#[test]
fn flow_fifo_is_fair() {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(10));
    set(&mut d, "/boxes/1/threads_per_replica", json!(1_000));
    set(&mut d, "/boxes/1/pool_size", json!(100));
    set(&mut d, "/boxes/2/max_connections", json!(10_000));
    let s = summary_of(run_flow(&flow_request(
        d,
        scenario(1_000, 100, 10_000),
        20_000,
    )));
    let f = check(&s, failcraft_schema::CheckId::Fairness);
    assert!(f.value >= 0.99, "{}", f.value);
    assert_eq!(f.status, failcraft_schema::CheckStatus::Pass);
}

#[test]
fn flow_summary_matches_schema_types() {
    let r = p04_run(5_000);
    serde_json::from_value::<failcraft_schema::FlashSaleSummary>(r.summary.sim_summary).unwrap();
}

#[test]
fn flow_degenerate_scenarios_are_defined() {
    let t = || tiny(json!({"kind": "conditional_update"}), "read_committed");
    let mut tight = scenario(1_000, 500, 1_000);
    set(&mut tight, "/buyers/timeout_ms", json!(1));
    let runs = [
        (t(), scenario(1_000, 0, 1_000)),
        (t(), scenario(1, 100, 1_000)),
        (t(), scenario(1_000, 100, 1_000)),
        (
            common::with_pay(t(), 50_000_000, 1.0, 5_000),
            scenario(1_000, 100, 1_000),
        ),
        (t(), tight),
    ];
    for (i, (d, s)) in runs.into_iter().enumerate() {
        let r = run_flow(&flow_request(d, s, 5_000));
        for b in &r.buckets {
            for (g, v) in &b.gauges {
                assert!(v.is_finite(), "run {i} {g}");
            }
        }
        let s = summary_of(r);
        for c in &s.checks {
            assert!(c.value.is_finite() && c.value >= 0.0, "run {i} {:?}", c.id);
        }
        let f = check(&s, failcraft_schema::CheckId::Fairness).value;
        assert!((0.0..=1.0).contains(&f), "run {i} fairness {f}");
    }
}

#[test]
fn flow_extreme_inputs_stay_finite() {
    let mut s = scenario_file("alibaba-2012-mini");
    set(&mut s, "/buyers/count", json!(4_294_967_295u64));
    set(&mut s, "/skus/0/stock", json!(9_007_199_254_740_991u64));
    let r = run_flow(&flow_request(preset("04-conditional-update"), s, 60_000));
    let cap = (1u64 << 53) - 1;
    for (id, n) in &r.counters {
        assert!(*n <= cap, "{id}");
    }
    for b in &r.buckets {
        for (g, v) in &b.gauges {
            assert!(v.is_finite(), "{g}");
        }
    }
    let o = check(&summary_of(r), failcraft_schema::CheckId::Oversold).status;
    assert_eq!(o, failcraft_schema::CheckStatus::Pass);
}

#[test]
fn flow_p7_bucketed_can_false_sell_out() {
    let bucketed_run = |probes: u32| {
        let mut d = preset("07-bucketed");
        set(&mut d, "/boxes/3/strategy/probes", json!(probes));
        let mut sc = scenario(400, 40, 200);
        set(&mut sc, "/skus/0/per_user_limit", json!(1));
        run_flow(&flow_request(d, sc, 10_000))
    };
    let s1 = summary_of(bucketed_run(1));
    assert_eq!(
        check(&s1, failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );
    assert!(
        check(&s1, failcraft_schema::CheckId::Undersold).value > 0.0,
        "1-probe bucketed should warn on uneven drain"
    );
    let s8 = summary_of(bucketed_run(8));
    assert_eq!(
        check(&s8, failcraft_schema::CheckId::Undersold).status,
        failcraft_schema::CheckStatus::Pass
    );
}

#[test]
fn flow_rpu_has_no_hot_lock_and_sold_out_tail_undersells() {
    let r_wait = run_flow(&flow_request(
        tiny(
            json!({"kind": "row_per_unit", "on_empty": "wait_locked"}),
            "read_committed",
        ),
        scenario(400, 100, 200),
        10_000,
    ));
    let r_sfu = run_flow(&flow_request(
        tiny(json!({"kind": "select_for_update"}), "read_committed"),
        scenario(400, 100, 200),
        10_000,
    ));
    let waits = |r: &FlowRun| {
        per_bucket(r, r#"lock_waits_total{box="pg"}"#)
            .into_iter()
            .sum::<u64>()
    };
    assert!(
        waits(&r_wait) * 10 < waits(&r_sfu),
        "{} vs {}",
        waits(&r_wait),
        waits(&r_sfu)
    );
    assert_eq!(
        check(&summary_of(r_wait), failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );
    let r_fast = run_flow(&flow_request(
        tiny(
            json!({"kind": "row_per_unit", "on_empty": "sold_out"}),
            "read_committed",
        ),
        scenario(400, 20, 50),
        10_000,
    ));
    assert!(
        check(&summary_of(r_fast), failcraft_schema::CheckId::Undersold).value > 0.0,
        "row_per_unit on_empty=sold_out should undersell when remaining units are locked in-flight"
    );
}

#[test]
fn flow_tidb_tso_slows_throughput() {
    let tidb = |tso_ns: u64| {
        let mut store = pg_box(
            "pg",
            json!({"kind": "conditional_update"}),
            "read_committed",
        );
        store.as_object_mut().unwrap().remove("cpu_cores");
        store["kind"] = json!("distributed_sql");
        store["nodes"] = json!(3);
        store["cores_per_node"] = json!(4);
        store["raft_rtt"] = json!({"kind": "constant", "ns": 1_000_000});
        store["flavor"] = json!({"kind": "tidb", "tso_time": {"kind": "constant", "ns": tso_ns}});
        let r = run_flow(&flow_request(
            design(
                vec![buyers(), checkout_box("checkout"), store],
                &[
                    ("buyers", "checkout", "http"),
                    ("checkout", "pg", "stock_store"),
                ],
            ),
            scenario(400, 200, 1_000),
            5_000,
        ));
        per_bucket(&r, CONFIRMED).into_iter().take(2).sum::<u64>()
    };
    assert!(tidb(100_000) > tidb(20_000_000));
}

#[test]
fn flow_pooler_transaction_multiplexes_and_session_pins() {
    let mut pg = pg_box(
        "db",
        json!({"kind": "conditional_update"}),
        "read_committed",
    );
    pg["max_connections"] = json!(20);
    let run_pooled = |mode: &str, pin: f64| {
        let (mut boxes, links) = pooled("pgbouncer", mode, 10, pin, pg.clone());
        set(&mut boxes[1], "/replicas", json!(1));
        set(&mut boxes[1], "/threads_per_replica", json!(30));
        set(&mut boxes[1], "/pool_size", json!(30));
        set(&mut boxes[1], "/db_timeout_ms", json!(200));
        run_flow(&flow_request(
            design(boxes, &links),
            scenario(2_000, 500, 200),
            60_000,
        ))
    };
    let tx = run_pooled("transaction", 0.0);
    assert_eq!(
        total(
            &tx,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ),
        0
    );
    assert!(
        tx.buckets
            .iter()
            .filter_map(|b| b.gauges.get(r#"server_connections{box="bouncer"}"#))
            .all(|&v| v <= 10.0)
    );
    assert!(
        tx.buckets
            .iter()
            .any(|b| b.histograms.contains_key(r#"pool_wait_ns{box="bouncer"}"#))
    );
    let sess = run_pooled("session", 0.0);
    assert!(total(&sess, r#"errors_total{box="checkout",code="timeout"}"#) > 0);
}

#[test]
fn flow_replica_precheck_undersells_after_restores_while_primary_is_exact() {
    let checked = |check_mode: &str| {
        let mut pg = pg_box(
            "pg",
            json!({"kind": "conditional_update"}),
            "read_committed",
        );
        pg["replication"] = json!({
            "kind": "async",
            "replicas": 1,
            "lag": {"kind": "constant", "ns": 500_000_000}
        });
        let mut d = common::with_pay(
            design(
                vec![buyers(), checkout_box("checkout"), pg],
                &[
                    ("buyers", "checkout", "http"),
                    ("checkout", "pg", "stock_store"),
                ],
            ),
            1_000_000_000,
            0.5,
            2_000,
        );
        set(&mut d, "/boxes/1/threads_per_replica", json!(64));
        set(&mut d, "/boxes/1/pool_size", json!(64));
        set(&mut d, "/boxes/1/stock_check", json!(check_mode));
        run_flow(&flow_request(d, scenario(400, 50, 4_000), 60_000))
    };
    let rep = checked("replica");
    assert!(
        rep.buckets
            .iter()
            .any(|b| b.gauges.get(r#"replica_lag_ns{box="pg"}"#) == Some(&500_000_000.0))
    );
    assert!(
        check(&summary_of(rep), failcraft_schema::CheckId::Undersold).value > 0.0,
        "lagging replica should pre-reject after restores"
    );
    let pri = checked("primary");
    assert_eq!(
        check(&summary_of(pri), failcraft_schema::CheckId::Undersold).status,
        failcraft_schema::CheckStatus::Pass
    );
}

#[test]
fn flow_nosql_dynamodb_throttles_and_cassandra_leaks_cas_timeout() {
    let mut ddb = testdata("flashsale/box-defaults.json")["nosql"].clone();
    ddb["id"] = json!("pg");
    ddb["kind"] = json!("nosql");
    ddb["flavor"] = json!({"kind": "dynamodb", "item_wcu": 50});
    ddb["strategy"] = json!({"kind": "conditional_update"});
    let r_ddb = run_flow(&flow_request(
        design(
            vec![buyers(), checkout_box("checkout"), ddb],
            &[
                ("buyers", "checkout", "http"),
                ("checkout", "pg", "stock_store"),
            ],
        ),
        scenario(400, 200, 200),
        10_000,
    ));
    assert!(total(&r_ddb, r#"errors_total{box="checkout",code="throttled"}"#) > 0);

    let mut cas = testdata("flashsale/box-defaults.json")["nosql"].clone();
    cas["id"] = json!("pg");
    cas["kind"] = json!("nosql");
    cas["flavor"] = json!({
        "kind": "cassandra_lwt",
        "rounds": 4,
        "rtt": {"kind": "constant", "ns": 10_000_000},
        "cas_timeout_ms": 50
    });
    cas["strategy"] = json!({"kind": "conditional_update"});
    let mut d_cas = design(
        vec![buyers(), checkout_box("checkout"), cas],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "pg", "stock_store"),
        ],
    );
    set(&mut d_cas, "/boxes/1/threads_per_replica", json!(64));
    set(&mut d_cas, "/boxes/1/pool_size", json!(64));
    let r_cas = run_flow(&flow_request(d_cas, scenario(400, 200, 50), 10_000));
    assert!(total(&r_cas, r#"errors_total{box="checkout",code="cas_timeout"}"#) > 0);
    let last = r_cas.buckets.last().unwrap();
    assert!(
        last.gauges[r#"stock_remaining{sku="sku-0"}"#] < last.gauges[STOCK_TRUE],
        "Cassandra CAS timeouts leave orphan writes that leak units"
    );
}

#[test]
fn flow_advisory_lock_keeps_row_equal_truth() {
    for scope in ["transaction", "session"] {
        let r = run_flow(&flow_request(
            tiny(
                json!({"kind": "advisory_lock", "scope": scope}),
                "repeatable_read",
            ),
            scenario(400, 100, 500),
            10_000,
        ));
        let last = r.buckets.last().unwrap();
        assert!(
            (last.gauges[r#"stock_remaining{sku="sku-0"}"#] - last.gauges[STOCK_TRUE]).abs() < 1e-6,
            "{scope}"
        );
        assert_eq!(
            check(&summary_of(r), failcraft_schema::CheckId::Oversold).status,
            failcraft_schema::CheckStatus::Pass
        );
    }
}

fn kv_stock_design(
    flavor: &str,
    strategy: serde_json::Value,
    lag_ns: Option<u64>,
    max_conn: Option<u32>,
) -> serde_json::Value {
    let mut kv = json!({
        "id": "kv", "kind": "cache_kv", "flavor": flavor,
        "cmd_time": {"kind": "constant", "ns": 20_000},
        "script_time": {"kind": "constant", "ns": 50_000},
        "strategy": strategy
    });
    if let Some(ns) = lag_ns {
        kv["replication"] =
            json!({"kind": "async", "replicas": 1, "lag": {"kind": "constant", "ns": ns}});
    }
    let mut pg = pg_box(
        "db",
        json!({"kind": "conditional_update"}),
        "read_committed",
    );
    if let Some(m) = max_conn {
        pg["max_connections"] = json!(m);
    }
    let mut co = checkout_box("checkout");
    if max_conn.is_some() {
        co["pool_size"] = json!(4);
    }
    design(
        vec![buyers(), co, kv, pg],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "kv", "stock_store"),
            ("checkout", "db", "order_store"),
        ],
    )
}

#[test]
fn flow_cache_kv_lua_and_slow_script() {
    // 2,000 buyers a second hold a thread for app_time (2 ms) before the reservation: 64 threads
    // keep the checkout out of the way, so only the kv script sets the latency
    let mut fast = kv_stock_design("valkey", json!({"kind": "lua_reservation"}), None, None);
    set(&mut fast, "/boxes/1/threads_per_replica", json!(64));
    let r = run_flow(&flow_request(fast.clone(), scenario(400, 100, 200), 60_000));
    let s = summary_of(r);
    assert_eq!(
        check(&s, failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );
    assert_eq!(
        check(&s, failcraft_schema::CheckId::Undersold).status,
        failcraft_schema::CheckStatus::Pass
    );
    assert_eq!(s.skus[0].cache_value, Some(0));

    let mut slow = fast;
    set(
        &mut slow,
        "/boxes/2/script_time",
        json!({"kind": "constant", "ns": 5_000_000}),
    );
    let slow_r = run_flow(&flow_request(slow, scenario(400, 100, 200), 60_000));
    assert!(summary_of(slow_r).latency.p99_ns > 10 * s.latency.p99_ns);
}

#[test]
fn flow_cache_kv_memcached_decr_oversells_and_valkey_does_not() {
    let mc = summary_of(run_flow(&flow_request(
        kv_stock_design("memcached", json!({"kind": "kv_decr"}), None, None),
        scenario(200, 20, 200),
        60_000,
    )));
    let vk = summary_of(run_flow(&flow_request(
        kv_stock_design("valkey", json!({"kind": "kv_decr"}), None, None),
        scenario(200, 20, 200),
        60_000,
    )));
    assert_eq!(
        (
            check(&mc, failcraft_schema::CheckId::Oversold).status,
            check(&vk, failcraft_schema::CheckId::Oversold).status,
        ),
        (
            failcraft_schema::CheckStatus::Fail,
            failcraft_schema::CheckStatus::Pass,
        )
    );
}

#[test]
fn flow_cache_kv_failover_loses_writes_and_failed_orders_release() {
    let mut sc = scenario(2000, 500, 2000);
    sc["faults"] = json!([{"at_ms": 500, "target": "stock_store", "kind": {"kind": "failover"}}]);
    let r = run_flow(&flow_request(
        kv_stock_design(
            "valkey",
            json!({"kind": "lua_reservation"}),
            Some(100_000_000),
            None,
        ),
        sc,
        60_000,
    ));
    assert!(total(&r, r#"failover_lost_writes_total{box="kv"}"#) > 0);
    assert_ne!(
        r.buckets.last().unwrap().gauges[r#"stock_drift{sku="sku-0"}"#],
        0.0
    );
    assert_eq!(
        check(&summary_of(r), failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Fail
    );

    let rel = run_flow(&flow_request(
        kv_stock_design("valkey", json!({"kind": "lua_reservation"}), None, Some(1)),
        scenario(200, 100, 100),
        60_000,
    ));
    assert!(
        total(
            &rel,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
    assert!(
        r_abs(&rel) < 1e-6,
        "expected no drift after comp incrs land, got {}",
        r_abs(&rel)
    );
}

fn r_abs(r: &FlowRun) -> f64 {
    r.buckets.last().unwrap().gauges[r#"stock_drift{sku="sku-0"}"#].abs()
}

#[test]
fn flow_redis_lock_gc_pause_oversells_unless_fenced() {
    let run_rl = |fencing: bool| {
        let mut kv = testdata("flashsale/box-defaults.json")["cache_kv"].clone();
        kv["id"] = json!("kv");
        kv["kind"] = json!("cache_kv");
        let mut co = checkout_box("checkout");
        co["retry"] = json!({"max_attempts": 10, "backoff": {"kind": "full_jitter", "base_ms": 1, "cap_ms": 20}});
        co["gc_pause"] = json!({"kind": "pauses", "prob": 1.0, "duration": {"kind": "constant", "ns": 200_000_000}});
        let pg = pg_box(
            "db",
            json!({"kind": "redis_lock", "ttl_ms": 50, "fencing": fencing}),
            "read_committed",
        );
        let d = design(
            vec![buyers(), co, pg, kv],
            &[
                ("buyers", "checkout", "http"),
                ("checkout", "db", "stock_store"),
                ("checkout", "kv", "lock_backend"),
            ],
        );
        run_flow(&flow_request(d, scenario(200, 50, 2000), 60_000))
    };
    let unfenced = summary_of(run_rl(false));
    assert_eq!(
        check(&unfenced, failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Fail
    );
    let fenced_r = run_rl(true);
    assert!(total(&fenced_r, r#"errors_total{box="checkout",code="fencing"}"#) > 0);
    assert_eq!(
        check(&summary_of(fenced_r), failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );
}

#[test]
fn flow_p6_expiry_releases_and_refunds() {
    let ttl_d = |with_expiry: bool| {
        let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
        d["boxes"].as_array_mut().unwrap().push(json!({
            "id": "pay", "kind": "payment",
            "latency": {"kind": "constant", "ns": 5_000_000_000u64},
            "fail_prob": 0.0, "timeout_ms": 10_000
        }));
        d["links"]
            .as_array_mut()
            .unwrap()
            .push(json!({"from": "checkout", "to": "pay", "role": "payment_provider"}));
        if with_expiry {
            d["boxes"].as_array_mut().unwrap().push(json!({
                "id": "expiry", "kind": "reservation_expiry",
                "interval_ms": 1000, "batch": 100
            }));
            d["links"]
                .as_array_mut()
                .unwrap()
                .push(json!({"from": "expiry", "to": "pg", "role": "order_store"}));
            d["links"]
                .as_array_mut()
                .unwrap()
                .push(json!({"from": "expiry", "to": "pg", "role": "stock_store"}));
        }
        let mut sc = scenario_file("reservation-ttl-demo");
        sc["buyers"]["count"] = json!(200);
        run_flow(&flow_request(d, sc, 60_000))
    };
    let with = ttl_d(true);
    let exp = total(&with, r#"expired_total{box="expiry"}"#);
    let refd = total(&with, r#"requests_total{box="pay",outcome="refunded"}"#);
    assert!(exp > 0, "expected expired_total > 0");
    assert!(
        (exp as i64 - refd as i64).abs() <= 1,
        "expired={exp} refunded={refd}"
    );
    assert_eq!(
        check(
            &summary_of(with),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Pass
    );
    let without = ttl_d(false);
    assert_eq!(
        check(
            &summary_of(without),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Fail
    );
}

#[test]
fn flow_p8_redis_queue_outbox_and_reconciler_drifts() {
    let p08 = |iv_ms: u32, repair_stock: bool, lag_ns: u64, scen: &str| {
        let mut d = preset("08-redis-queue");
        set(&mut d, "/boxes/3/replication/lag/mean_ns", json!(lag_ns));
        set(&mut d, "/boxes/8/fail_prob", json!(0.0));
        set(&mut d, "/boxes/9/interval_ms", json!(iv_ms));
        set(&mut d, "/boxes/9/repair_stock", json!(repair_stock));
        run_flow(&flow_request(d, scenario_file(scen), 60_000))
    };
    let clean = p08(5000, false, 1_000_000, "alibaba-2012-mini");
    assert_eq!(
        check(&summary_of(clean), failcraft_schema::CheckId::Oversold).status,
        failcraft_schema::CheckStatus::Pass
    );

    let tight = summary_of(p08(10, true, 1_000_000, "alibaba-2012-mini"));
    let tight_ov = check(&tight, failcraft_schema::CheckId::Oversold);
    assert_ne!(tight_ov.status, failcraft_schema::CheckStatus::Pass);
    assert!(tight_ov.value > 0.0);

    let none = check(
        &summary_of(p08(5000, false, 600_000_000, "redis-failover")),
        failcraft_schema::CheckId::Oversold,
    )
    .value;
    let often = check(
        &summary_of(p08(200, true, 600_000_000, "redis-failover")),
        failcraft_schema::CheckId::Oversold,
    )
    .value;
    assert!(
        often < none,
        "frequent reconciler should shrink failover oversell: {often} vs {none}"
    );
}

fn flow_async_design(
    broker: serde_json::Value,
    idempotent: bool,
    poison: f64,
    crash: f64,
) -> serde_json::Value {
    let mut kv = json!({
        "id": "kv", "kind": "cache_kv", "flavor": "valkey",
        "cmd_time": {"kind": "constant", "ns": 20_000},
        "script_time": {"kind": "constant", "ns": 50_000},
        "strategy": {"kind": "lua_reservation"}
    });
    let mut pg = pg_box(
        "pg",
        json!({"kind": "conditional_update"}),
        "read_committed",
    );
    pg["max_connections"] = json!(100);
    let q = json!({
        "id": "q", "kind": "queue_stream", "broker": broker,
        "publish_time": {"kind": "constant", "ns": 1_000_000},
        "deliver_time": {"kind": "constant", "ns": 1_000_000}
    });
    let w = json!({
        "id": "worker", "kind": "worker", "replicas": 2, "concurrency": 4,
        "pool_size": 4, "process_time": {"kind": "constant", "ns": 5_000_000},
        "db_timeout_ms": 5000, "retry": {"max_attempts": 1, "backoff": {"kind": "none"}},
        "idempotent": idempotent, "crash_prob": crash, "restart_ms": 100, "poison_prob": poison
    });
    let _ = &mut kv;
    design(
        vec![buyers(), checkout_box("checkout"), kv, pg, q, w],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "kv", "stock_store"),
            ("checkout", "q", "queue_producer"),
            ("worker", "q", "queue_consumer"),
            ("worker", "pg", "order_store"),
        ],
    )
}

#[test]
fn flow_queue_direct_dlq_memory_alarm_and_kafka_hot_partition() {
    // 1. Buyers hear ok before worker completes + RabbitMQ poison hits DLQ
    let rb = json!({"kind": "rabbitmq", "prefetch": 4, "delivery_limit": 5, "dead_letter": true, "memory_alarm_msgs": 100_000});
    // 64 threads: 2,000 buyers a second each hold one for app_time (2 ms) before the reservation
    let mut direct = flow_async_design(rb.clone(), true, 0.1, 0.0);
    set(&mut direct, "/boxes/1/threads_per_replica", json!(64));
    let r = run_flow(&flow_request(direct, scenario(400, 100, 200), 60_000));
    let dead = total(&r, r#"dead_letters_total{box="q"}"#);
    assert!(dead > 0 && total(&r, r#"redeliveries_total{box="q"}"#) >= 4 * dead);
    assert!(summary_of(r).latency.p50_ns < 5_000_000);

    // 2. RabbitMQ memory alarm blocks publishers
    let rb_alarm = json!({"kind": "rabbitmq", "prefetch": 1, "delivery_limit": 5, "dead_letter": true, "memory_alarm_msgs": 10});
    let mut alarm_d = flow_async_design(rb_alarm, true, 0.0, 0.0);
    set(&mut alarm_d, "/boxes/5/replicas", json!(1));
    set(&mut alarm_d, "/boxes/5/concurrency", json!(1));
    set(&mut alarm_d, "/boxes/5/process_time/ns", json!(50_000_000));
    let ar = run_flow(&flow_request(alarm_d, scenario(200, 100, 50), 60_000));
    assert!(summary_of(ar).latency.p99_ns > 1_000_000_000);

    // 3. Crash after commit duplicates without idempotency, idempotent absorbs
    let dup = |idem: bool| {
        let r = run_flow(&flow_request(
            flow_async_design(rb.clone(), idem, 0.0, 0.3),
            scenario(400, 100, 200),
            60_000,
        ));
        check(&summary_of(r), failcraft_schema::CheckId::DuplicateOrders).status
    };
    assert_eq!(
        (dup(false), dup(true)),
        (
            failcraft_schema::CheckStatus::Fail,
            failcraft_schema::CheckStatus::Pass
        )
    );

    // 4. Kafka SKU key creates hot partition with much higher consumer lag than order key
    let k_lag = |key: &str| {
        let kf = json!({
            "kind": "kafka", "partitions": 6, "key": key,
            "rebalance": "consumer", "rebalance_ms": 1000,
            "commit": "after_process", "consumer": "group"
        });
        let mut pg = pg_box(
            "pg",
            json!({"kind": "conditional_update"}),
            "read_committed",
        );
        pg["max_connections"] = json!(100);
        let q = json!({
            "id": "q", "kind": "queue_stream", "broker": kf,
            "publish_time": {"kind": "constant", "ns": 1_000_000},
            "deliver_time": {"kind": "constant", "ns": 1_000_000}
        });
        let w = json!({
            "id": "worker", "kind": "worker", "replicas": 3, "concurrency": 4,
            "pool_size": 4, "process_time": {"kind": "constant", "ns": 5_000_000},
            "db_timeout_ms": 5000, "retry": {"max_attempts": 1, "backoff": {"kind": "none"}},
            "idempotent": true, "crash_prob": 0.0, "restart_ms": 100, "poison_prob": 0.0
        });
        let kd = design(
            vec![buyers(), checkout_box("checkout"), pg, q, w],
            &[
                ("buyers", "checkout", "http"),
                ("checkout", "pg", "stock_store"),
                ("checkout", "q", "queue_producer"),
                ("worker", "q", "queue_consumer"),
                ("worker", "pg", "order_store"),
            ],
        );
        let kr = run_flow(&flow_request(kd, scenario(2000, 2000, 200), 60_000));
        kr.buckets
            .iter()
            .filter_map(|b| b.gauges.get(r#"consumer_lag{box="q"}"#).copied())
            .fold(0.0_f64, f64::max)
    };
    assert!(k_lag("sku") > 5.0 * k_lag("order"));
}

#[test]
fn flow_outbox_polling_vs_cdc_commits_and_crash_duplicates() {
    let ob = |mode: serde_json::Value, crash: f64, idem: bool| {
        let mut pg = pg_box(
            "db",
            json!({"kind": "conditional_update"}),
            "read_committed",
        );
        pg["max_connections"] = json!(100);
        let relay = json!({"id": "relay", "kind": "outbox_relay", "mode": mode, "crash_prob": crash, "restart_ms": 100});
        let q = json!({
            "id": "q", "kind": "queue_stream",
            "broker": {"kind": "rabbitmq", "prefetch": 4, "delivery_limit": 20, "dead_letter": true, "memory_alarm_msgs": 100_000},
            "publish_time": {"kind": "constant", "ns": 1_000_000},
            "deliver_time": {"kind": "constant", "ns": 1_000_000}
        });
        let w = json!({
            "id": "worker", "kind": "worker", "replicas": 2, "concurrency": 4,
            "pool_size": 4, "process_time": {"kind": "constant", "ns": 5_000_000},
            "db_timeout_ms": 5000, "retry": {"max_attempts": 1, "backoff": {"kind": "none"}},
            "idempotent": idem, "crash_prob": 0.0, "restart_ms": 100, "poison_prob": 0.0
        });
        let d = design(
            vec![buyers(), checkout_box("checkout"), pg, relay, q, w],
            &[
                ("buyers", "checkout", "http"),
                ("checkout", "db", "stock_store"),
                ("relay", "db", "outbox_source"),
                ("relay", "q", "queue_producer"),
                ("worker", "q", "queue_consumer"),
                ("worker", "db", "order_store"),
            ],
        );
        run_flow(&flow_request(d, scenario(400, 100, 200), 60_000))
    };
    let poll = ob(
        json!({"kind": "polling", "interval_ms": 10, "batch": 100}),
        0.0,
        true,
    );
    let cdc = ob(
        json!({"kind": "cdc", "lag": {"kind": "constant", "ns": 50_000_000}}),
        0.0,
        true,
    );
    assert!(
        total(&cdc, r#"requests_total{box="db",outcome="commit"}"#)
            < total(&poll, r#"requests_total{box="db",outcome="commit"}"#)
    );
    assert!(
        cdc.buckets
            .iter()
            .filter_map(|b| b.gauges.get(r#"wal_retained_rows{box="relay"}"#).copied())
            .fold(0.0_f64, f64::max)
            > 0.0
    );

    let crash_r = ob(
        json!({"kind": "polling", "interval_ms": 100, "batch": 100}),
        0.5,
        true,
    );
    assert!(
        total(
            &crash_r,
            r#"requests_total{box="worker",outcome="duplicate"}"#
        ) > 0
    );
    assert_eq!(
        check(
            &summary_of(crash_r),
            failcraft_schema::CheckId::DuplicateOrders
        )
        .status,
        failcraft_schema::CheckStatus::Pass
    );
}

fn d15_pay_flow(
    pay_patch: &[(&str, serde_json::Value)],
    retry: Option<(u32, serde_json::Value)>,
    scen: serde_json::Value,
) -> FlowRun {
    let mut co = checkout_box("checkout");
    co["threads_per_replica"] = json!(64);
    co["pool_size"] = json!(64);
    if let Some((max_attempts, backoff)) = retry {
        co["payment_retry"] = json!({"max_attempts": max_attempts, "backoff": backoff});
    }
    let mut pg = pg_box(
        "db",
        json!({"kind": "conditional_update"}),
        "read_committed",
    );
    pg["max_connections"] = json!(100);
    let mut pay = json!({
        "id": "pay", "kind": "payment",
        "latency": {"kind": "constant", "ns": 100_000_000},
        "fail_prob": 0.0, "timeout_ms": 2000
    });
    for (k, v) in pay_patch {
        pay[k] = v.clone();
    }
    let d = design(
        vec![buyers(), co, pg, pay],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "db", "stock_store"),
            ("checkout", "pay", "payment_provider"),
        ],
    );
    run_flow(&flow_request(d, scen, 60_000))
}

#[test]
fn flow_d15_stored_500_replays_until_retries_exhaust() {
    let r = d15_pay_flow(
        &[("error_prob", json!(1.0))],
        Some((3, json!({"kind": "fixed", "ms": 10}))),
        scenario(20, 10, 100),
    );
    let errs = total(&r, r#"requests_total{box="pay",outcome="error"}"#);
    let replays = total(&r, r#"requests_total{box="pay",outcome="replay"}"#);
    assert!((9..=10).contains(&errs), "errs={errs}");
    assert!((18..=20).contains(&replays), "replays={replays}");
    assert_eq!(
        check(&summary_of(r), failcraft_schema::CheckId::PaymentOrderMatch).status,
        failcraft_schema::CheckStatus::Pass
    );
}

#[test]
fn flow_d15_rate_limit_429_retried_without_replay() {
    let r = d15_pay_flow(
        &[("rate_limit_per_s", json!(10))],
        Some((
            5,
            json!({"kind": "full_jitter", "base_ms": 100, "cap_ms": 1000}),
        )),
        scenario(200, 200, 100),
    );
    assert!(total(&r, r#"requests_total{box="pay",outcome="rate_limited"}"#) > 0);
    assert!(total(&r, r#"orders_confirmed_total{sku="sku-0"}"#) > 10);
    assert_eq!(
        total(&r, r#"requests_total{box="pay",outcome="replay"}"#),
        0
    );
}

#[test]
fn flow_d15_unknown_outcome_retry_vs_unretried_mismatch() {
    let ok = d15_pay_flow(
        &[("unknown_outcome_prob", json!(1.0))],
        Some((2, json!({"kind": "none"}))),
        scenario(20, 10, 100),
    );
    assert!(total(&ok, r#"requests_total{box="pay",outcome="unknown"}"#) > 0);
    let conf = total(&ok, r#"orders_confirmed_total{sku="sku-0"}"#);
    assert!((9..=10).contains(&conf), "conf={conf}");
    assert_eq!(
        check(
            &summary_of(ok),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Pass
    );

    let bad = d15_pay_flow(
        &[("unknown_outcome_prob", json!(1.0))],
        None,
        scenario(20, 10, 100),
    );
    assert_eq!(
        check(
            &summary_of(bad),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Fail
    );
}

#[test]
fn flow_d15_pending_webhooks_and_status_checks() {
    let wh = d15_pay_flow(
        &[
            (
                "pending",
                json!({
                    "kind": "on", "prob": 1.0,
                    "settle": {"kind": "constant", "ns": 1_000_000_000},
                    "settle_fail_prob": 0.5,
                    "status_check": {"first_after_ms": 60000, "interval_ms": 60000, "max_checks": 1}
                }),
            ),
            (
                "webhooks",
                json!({
                    "kind": "on",
                    "delay": {"kind": "exponential", "mean_ns": 500_000_000},
                    "duplicate_prob": 1.0,
                    "late_auth_prob": 0.0,
                    "late_auth_delay": {"kind": "constant", "ns": 0}
                }),
            ),
        ],
        None,
        scenario(40, 20, 100),
    );
    let pend = total(&wh, r#"requests_total{box="buyers",outcome="pending"}"#);
    assert!((19..=20).contains(&pend), "pend={pend}");
    let wh_cnt = total(&wh, r#"webhooks_total{box="pay"}"#);
    assert!((38..=40).contains(&wh_cnt), "wh={wh_cnt}");
    assert_eq!(
        check(
            &summary_of(wh),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Pass
    );

    let poll = d15_pay_flow(
        &[(
            "pending",
            json!({
                "kind": "on", "prob": 1.0,
                "settle": {"kind": "constant", "ns": 2_000_000_000},
                "settle_fail_prob": 0.0,
                "status_check": {"first_after_ms": 1000, "interval_ms": 1000, "max_checks": 3}
            }),
        )],
        None,
        scenario(20, 10, 100),
    );
    let conf = total(&poll, r#"orders_confirmed_total{sku="sku-0"}"#);
    assert!((9..=10).contains(&conf), "conf={conf}");
    assert_eq!(
        check(
            &summary_of(poll),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Pass
    );
}

#[test]
fn flow_d15_late_auth_refund_and_delayed_capture_autovoid() {
    let la = d15_pay_flow(
        &[
            ("fail_prob", json!(1.0)),
            (
                "webhooks",
                json!({
                    "kind": "on",
                    "delay": {"kind": "constant", "ns": 100_000_000},
                    "duplicate_prob": 0.0,
                    "late_auth_prob": 1.0,
                    "late_auth_delay": {"kind": "constant", "ns": 1_000_000_000}
                }),
            ),
        ],
        None,
        scenario(20, 10, 100),
    );
    let ref_cnt = total(&la, r#"requests_total{box="pay",outcome="refunded"}"#);
    assert!((9..=10).contains(&ref_cnt), "refunded={ref_cnt}");
    assert_eq!(
        check(
            &summary_of(la),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Pass
    );

    let dc = d15_pay_flow(
        &[
            ("timeout_ms", json!(50)),
            (
                "capture",
                json!({"kind": "delayed", "after_ms": 500, "auto_void_ms": 1000}),
            ),
        ],
        None,
        scenario(20, 10, 100),
    );
    assert_eq!(
        total(&dc, r#"requests_total{box="pay",outcome="refunded"}"#),
        0
    );
    assert_eq!(
        check(
            &summary_of(dc),
            failcraft_schema::CheckId::PaymentOrderMatch
        )
        .status,
        failcraft_schema::CheckStatus::Pass
    );
}

const K8S_PRESETS: &[&str] = &[
    "11-k8s-hpa-spike",
    "12-k8s-rolling-headroom",
    "13-k8s-sidecar-limit",
    "14-k8s-replica-connections",
    "15-k8s-deploy-smaller",
    "16-k8s-liveness-db",
    "17-k8s-retry-amplification",
];

fn k8s_flow(stem: &str, patch: &[(&str, &str, serde_json::Value)]) -> FlowRun {
    let mut req = common::k8s_preset_request(stem);
    req.engine = failcraft_schema::EngineKind::Flow;
    for (id, ptr, v) in patch {
        common::set_box(&mut req.params["design"], id, ptr, v.clone());
    }
    run_flow(&req)
}

fn bad_window(r: &FlowRun, from_ns: u64, to_ns: u64) -> u64 {
    r.buckets
        .iter()
        .filter(|b| from_ns <= b.start_ns && b.start_ns < to_ns)
        .map(|b| {
            b.counters
                .get(r#"requests_total{box="buyers",outcome="error"}"#)
                .copied()
                .unwrap_or(0)
                + b.counters
                    .get(r#"requests_total{box="buyers",outcome="timeout"}"#)
                    .copied()
                    .unwrap_or(0)
        })
        .sum()
}

fn k8s_summary_of(r: &FlowRun) -> failcraft_schema::K8sSummary {
    let s: failcraft_schema::FlashSaleSummary =
        serde_json::from_value(r.summary.sim_summary.clone()).unwrap();
    s.k8s.expect("k8s summary")
}

#[test]
fn every_p2d_kind_builds_on_flow() {
    for stem in K8S_PRESETS {
        let mut req = common::k8s_preset_request(stem);
        req.engine = failcraft_schema::EngineKind::Flow;
        assert!(try_build_flow(&req).is_ok(), "{stem} failed on flow");
    }
    let mut cl = testdata("flashsale/box-defaults.json")["cluster"].clone();
    cl["id"] = json!("cluster");
    cl["kind"] = json!("cluster");
    let mut req = common::k8s_preset_request("11-k8s-hpa-spike");
    req.engine = failcraft_schema::EngineKind::Flow;
    req.params["design"]["boxes"]
        .as_array_mut()
        .unwrap()
        .push(cl);
    assert!(try_build_flow(&req).is_ok(), "cluster failed on flow");
}

#[test]
fn flow_hpa_scales_up_under_load() {
    let hpa = k8s_flow("11-k8s-hpa-spike", &[]);
    let fixed = k8s_flow(
        "11-k8s-hpa-spike",
        &[
            ("checkout", "/replicas", json!(40)),
            ("hpa", "/min_replicas", json!(40)),
        ],
    );
    let ks = k8s_summary_of(&hpa);
    assert_eq!(ks.scale_events[0].t_ns, 15_000_000_000);
    assert!(
        ks.scale_events[0].to <= (ks.scale_events[0].from * 2).max(ks.scale_events[0].from + 4)
    );
    assert!(
        bad_window(&hpa, 0, 60_000_000_000) > 10 * bad_window(&fixed, 0, 60_000_000_000).max(1)
    );
}

#[test]
fn flow_rollout_waits_for_scheduling_and_cached_startup() {
    use failcraft_schema::{EngineKind, PodEventKind};

    let mut req = common::k8s_preset_request("12-k8s-rolling-headroom");
    req.duration_ms = 70_000;
    set(&mut req.params, "/scenario/buyers/count", json!(1));
    for (phase, seconds) in [("scheduling", 3), ("image_pull", 2), ("app_init", 1)] {
        common::set_box(
            &mut req.params["design"],
            "dep",
            &format!("/startup/{phase}"),
            json!({"kind": "constant", "ns": seconds * 1_000_000_000_u64}),
        );
    }
    let exact = run(&req);
    req.engine = EngineKind::Flow;
    let flow = run_flow(&req);
    let ready_times = |summary: &failcraft_schema::RunSummary| {
        let summary: failcraft_schema::FlashSaleSummary =
            serde_json::from_value(summary.sim_summary.clone()).unwrap();
        summary
            .k8s
            .unwrap()
            .pod_events
            .into_iter()
            .filter(|event| event.t_ns >= 30_000_000_000 && event.kind == PodEventKind::Ready)
            .map(|event| event.t_ns)
            .collect::<Vec<_>>()
    };
    let exact_ready = ready_times(&exact.summary);
    assert_eq!(exact_ready.first(), Some(&36_000_000_000));
    assert_eq!(ready_times(&flow.summary), exact_ready);
}

#[test]
fn flow_rolling_update_dips_capacity() {
    let hot = k8s_flow("12-k8s-rolling-headroom", &[]);
    let cool = k8s_flow(
        "12-k8s-rolling-headroom",
        &[("checkout", "/replicas", json!(8))],
    );
    assert!(bad_window(&hot, 30_000_000_000, 60_000_000_000) > bad_window(&hot, 0, 30_000_000_000));
    assert_eq!(bad_window(&cool, 30_000_000_000, 60_000_000_000), 0);

    let smaller = k8s_flow("15-k8s-deploy-smaller", &[]);
    // Zero pre-stop leaves stale endpoints that reset requests before removal.
    assert!(total(&smaller, r#"errors_total{box="checkout",code="reset"}"#) > 0);
    let ks = k8s_summary_of(&smaller);
    assert_eq!(ks.deployments[0].min_ready_during_rollout, Some(3));
    assert!(
        bad_window(&smaller, 30_000_000_000, 60_000_000_000)
            > bad_window(&smaller, 0, 30_000_000_000)
    );
}

#[test]
fn flow_sidecar_limit_caps_throughput() {
    let tight = k8s_flow("13-k8s-sidecar-limit", &[]);
    let roomy = k8s_flow(
        "13-k8s-sidecar-limit",
        &[("mesh", "/sidecar/max_concurrency", json!(16))],
    );
    assert!(total(&tight, r#"mesh_overflow_total{box="mesh"}"#) > 0);
    // Envoy's overflow 503s never count toward outlier ejection.
    assert_eq!(total(&tight, r#"mesh_ejections_total{box="mesh"}"#), 0);
    assert!(k8s_summary_of(&tight).scale_events.is_empty());
    assert_eq!(total(&roomy, r#"mesh_overflow_total{box="mesh"}"#), 0);
    assert_eq!(total(&roomy, r#"mesh_ejections_total{box="mesh"}"#), 0);
    assert!(total(&tight, r#"retries_total{box="buyers"}"#) > 0);
}

#[test]
fn flow_sixty_replicas_exhaust_db_connections() {
    let many = k8s_flow("14-k8s-replica-connections", &[]);
    let few = k8s_flow(
        "14-k8s-replica-connections",
        &[("hpa", "/min_replicas", json!(6))],
    );
    assert!(
        total(
            &many,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ) > 0
    );
    assert_eq!(
        total(
            &few,
            r#"errors_total{box="checkout",code="too_many_clients"}"#
        ),
        0
    );
}

#[test]
fn flow_liveness_on_db_restarts_pods() {
    let storm = k8s_flow("16-k8s-liveness-db", &[]);
    let calm = k8s_flow(
        "16-k8s-liveness-db",
        &[("probes", "/liveness/check", json!("process"))],
    );
    let exact = run(&common::k8s_preset_request("16-k8s-liveness-db"));
    let first_restart = |summary: failcraft_schema::K8sSummary| {
        summary
            .pod_events
            .iter()
            .find(|event| event.kind == failcraft_schema::PodEventKind::Restarted)
            .expect("database probe restarts a pod")
            .t_ns
    };
    let exact_restart = first_restart(common::k8s(&exact));
    let flow_restart = first_restart(k8s_summary_of(&storm));
    assert!(
        exact_restart.abs_diff(flow_restart) <= 1_000_000_000,
        "Exact {exact_restart} vs Flow {flow_restart}"
    );
    let first_ready_after = |summary: failcraft_schema::K8sSummary, restart| {
        summary
            .pod_events
            .iter()
            .find(|event| {
                event.t_ns > restart && event.kind == failcraft_schema::PodEventKind::Ready
            })
            .expect("a pod recovers after restart")
            .t_ns
    };
    let exact_ready = first_ready_after(common::k8s(&exact), exact_restart);
    let flow_ready = first_ready_after(k8s_summary_of(&storm), flow_restart);
    assert!(
        exact_ready.abs_diff(flow_ready) <= 1_000_000,
        "Exact {exact_ready} vs Flow {flow_ready}"
    );
    assert!(total(&storm, r#"restarts_total{box="dep"}"#) >= 6);
    assert_eq!(total(&calm, r#"restarts_total{box="dep"}"#), 0);
}

#[test]
fn flow_retry_amplification() {
    let on = k8s_flow("17-k8s-retry-amplification", &[]);
    let off = k8s_flow(
        "17-k8s-retry-amplification",
        &[
            ("gw", "/retry/retries", json!(0)),
            ("mesh", "/retry/retries", json!(0)),
        ],
    );
    let co_reqs = |r: &FlowRun| -> u64 {
        r.counters
            .iter()
            .filter(|(k, _)| k.starts_with(r#"requests_total{box="checkout","#))
            .map(|(_, v)| *v)
            .sum()
    };
    assert!(
        co_reqs(&on) > 2 * co_reqs(&off),
        "on={} off={}",
        co_reqs(&on),
        co_reqs(&off)
    );
}

#[test]
fn flow_stock_store_delay_times_out_at_statement_deadline() {
    for (delay_ns, should_timeout) in [
        (1_999_999_999_u64, false),
        (2_000_000_000, true),
        (2_000_000_001, true),
    ] {
        let mut design = tiny(json!({"kind": "conditional_update"}), "read_committed");
        set(&mut design, "/boxes/1/db_timeout_ms", json!(2000));
        let design = common::with_chaos(
            design,
            "stock-link",
            "stock_store",
            1_000,
            json!({
                "kind": "latency",
                "duration_ms": 60_000,
                "add": {"kind": "constant", "ns": delay_ns}
            }),
        );
        let mut buyers = scenario(2, 100, 1);
        set(
            &mut buyers,
            "/buyers/arrival",
            json!({"kind": "waves", "count": 2, "window_ms": 1, "gap_ms": 4999}),
        );
        set(&mut buyers, "/buyers/timeout_ms", json!(60_000));
        let req = flow_request(design, buyers, 60_000);
        let flow = run_flow(&req);
        let mut exact_req = req;
        exact_req.engine = failcraft_schema::EngineKind::Exact;
        let exact = run(&exact_req);
        let counter = r#"errors_total{box="checkout",code="timeout"}"#;
        let expected = u64::from(should_timeout);
        assert_eq!(exact.counters.get(counter).copied().unwrap_or(0), expected);
        assert_eq!(total(&flow, counter), expected, "link delay {delay_ns} ns");
    }
}

#[test]
fn flow_chaos_latency_shifts_p50() {
    let mut s = scenario(200, 100, 1000);
    s["skus"][0]["per_user_limit"] = json!(1);
    let mut d = preset("04-conditional-update");
    set(&mut d, "/boxes/2/replicas", json!(64));
    set(&mut d, "/boxes/3/max_connections", json!(1000));
    let mut base_req = flow_request(d, s, 10_000);
    let base = run_flow(&base_req);
    let chaos_box = json!({
        "id": "chaos", "kind": "chaos",
        "target": "payment_provider", "at_ms": 0,
        "fault": {"kind": "latency", "duration_ms": 10_000, "add": {"kind": "constant", "ns": 100_000_000}}
    });
    let mut overlap = chaos_box.clone();
    overlap["id"] = json!("chaos-overlap");
    base_req.params["design"]["boxes"]
        .as_array_mut()
        .unwrap()
        .extend([chaos_box, overlap]);
    let with_chaos = run_flow(&base_req);
    let p50_base = base.summary.sim_summary["latency"]["p50_ns"]
        .as_f64()
        .unwrap()
        / 1e6;
    let p50_ch = with_chaos.summary.sim_summary["latency"]["p50_ns"]
        .as_f64()
        .unwrap()
        / 1e6;
    assert!(
        (p50_ch - p50_base - 200.0).abs() <= 20.0,
        "base={p50_base} chaos={p50_ch}"
    );
}
