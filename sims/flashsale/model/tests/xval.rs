//! Cross-validation (F14): the flow engine against the exact engine on the cases in
//! `testdata/xval/flashsale.json`. The two tier runs are `#[ignore]`d; `make xval` runs them.

mod common;

use std::collections::BTreeMap;
use std::time::Instant;

use common::{preset, request, run, run_flow, scenario_file, set, testdata, try_build_flow};
use failcraft_schema::{
    BucketSnapshot, CheckStatus, EngineKind, FlashSaleSummary, RunRequest, RunSummary,
};
use failcraft_sim_flashsale::flow::{CHECK_REL, FAIRNESS_ABS};
use serde_json::Value;

/// F14 agreement: `|flow − exact| ≤ max(abs, rel·|exact|)`.
fn within(exact: f64, flow: f64, rel: f64, abs: f64) -> bool {
    (flow - exact).abs() <= abs.max(rel * exact.abs())
}

fn spec() -> Value {
    testdata("xval/flashsale.json")
}

/// Every pointer of a `{"/ptr": value}` patch, applied in key order.
fn patch(d: &mut Value, p: &Value) {
    for (ptr, v) in p.as_object().expect("a patch is an object") {
        set(d, ptr, v.clone());
    }
}

fn patch_tier(d: &mut Value, p: &Value) {
    for (ptr, v) in p.as_object().expect("a patch is an object") {
        if let Some((_, field)) = ptr.strip_prefix("/boxes/").and_then(|p| p.split_once('/'))
            && d.pointer(ptr).is_none()
            && let Some(ix) = d["boxes"]
                .as_array()
                .and_then(|bs| bs.iter().position(|b| b.get(field).is_some()))
        {
            set(d, &format!("/boxes/{ix}/{field}"), v.clone());
        } else {
            set(d, ptr, v.clone());
        }
    }
}

/// The exact request of `case`: preset + tier patch + case patch, tier scenario and duration,
/// the file's seed.
fn case_request(spec: &Value, case: &Value) -> RunRequest {
    let tier = &spec["tiers"][case["tier"].as_str().unwrap()];
    let mut d = preset(case["preset"].as_str().unwrap());
    patch_tier(&mut d, &tier["design_patch"]);
    patch(&mut d, &case["patch"]);
    request(
        d,
        scenario_file(
            case["scenario"]
                .as_str()
                .unwrap_or_else(|| tier["scenario"].as_str().unwrap()),
        ),
        spec["seed"].as_str().unwrap(),
        tier["duration_ms"].as_u64().unwrap(),
    )
}

fn sim_summary(s: &RunSummary) -> FlashSaleSummary {
    serde_json::from_value(s.sim_summary.clone()).expect("sim_summary is a FlashSaleSummary")
}

/// The check id as the schema spells it (`oversold`, …).
fn check_name<T: serde::Serialize>(id: T) -> String {
    serde_json::to_value(id)
        .unwrap()
        .as_str()
        .unwrap()
        .to_owned()
}

/// Every F14 metric of one run, from its summary and buckets; the same function for both
/// engines.
fn metrics(summary: &RunSummary, buckets: &[BucketSnapshot]) -> BTreeMap<String, f64> {
    let total = |id: &str| -> f64 {
        buckets
            .iter()
            .map(|b| b.counters.get(id).copied().unwrap_or(0) as f64)
            .sum()
    };
    let buyers = |o: &str| total(&format!(r#"requests_total{{box="buyers",outcome="{o}"}}"#));
    let sell_out_ns = buckets
        .iter()
        .find(|b| {
            b.gauges
                .get(r#"stock_true{sku="sku-0"}"#)
                .is_some_and(|v| *v <= 0.5)
        })
        .map_or(summary.end_time_ns, |b| b.end_ns);
    let cpu: Vec<f64> = buckets
        .iter()
        .filter_map(|b| b.gauges.get(r#"cpu_busy{box="pg"}"#).copied())
        .collect();
    let pods_ready: Vec<f64> = buckets
        .iter()
        .filter_map(|b| b.gauges.get(r#"pods{box="dep",state="ready"}"#).copied())
        .collect();
    // Buckets carry quantiles rather than raw samples. Weight their medians by batch count.
    let (size_sum, batches) = buckets
        .iter()
        .filter_map(|b| b.histograms.get(r#"batch_size{box="pg"}"#))
        .fold((0.0, 0.0), |(size, n), h| {
            (size + h.p50_ns as f64 * h.count as f64, n + h.count as f64)
        });
    let s = sim_summary(summary);
    let mut m = BTreeMap::from([
        (
            "orders_confirmed".into(),
            total(r#"orders_confirmed_total{sku="sku-0"}"#),
        ),
        ("sell_out_s".into(), sell_out_ns as f64 / 1e9),
        (
            "batch_size_bucket_p50_mean".into(),
            size_sum / batches.max(1.0),
        ),
        ("ok".into(), buyers("ok")),
        ("sold_out".into(), buyers("sold_out")),
        (
            "client_failures".into(),
            buyers("error") + buyers("timeout"),
        ),
        ("latency_p50_ms".into(), s.latency.p50_ns as f64 / 1e6),
        ("latency_p99_ms".into(), s.latency.p99_ns as f64 / 1e6),
        (
            "cpu_busy_mean".into(),
            cpu.iter().sum::<f64>() / cpu.len().max(1) as f64,
        ),
        (
            "pods_ready_mean".into(),
            pods_ready.iter().sum::<f64>() / pods_ready.len().max(1) as f64,
        ),
        (
            "payment_captured".into(),
            total(r#"requests_total{box="pay",outcome="captured"}"#),
        ),
        (
            "retries_checkout".into(),
            total(r#"retries_total{box="checkout"}"#),
        ),
        ("saga_retries".into(), total(r#"retries_total{box="saga"}"#)),
        (
            "saga_compensations".into(),
            total(r#"compensations_total{box="saga"}"#),
        ),
        (
            "errors_hot_row".into(),
            total(r#"errors_total{box="checkout",code="hot_row_protection"}"#),
        ),
        (
            "errors_40001".into(),
            total(r#"errors_total{box="checkout",code="40001"}"#),
        ),
    ]);
    for c in &s.checks {
        m.insert(format!("check:{}", check_name(c.id)), c.value);
    }
    m
}

/// Each check's status, keyed like `metrics`.
fn statuses(summary: &RunSummary) -> BTreeMap<String, CheckStatus> {
    sim_summary(summary)
        .checks
        .iter()
        .map(|c| (format!("check:{}", check_name(c.id)), c.status))
        .collect()
}

/// An exact `fail` needs a flow `fail` or `warn`; an exact `pass` needs `pass` or `warn`.
fn statuses_agree(exact: CheckStatus, flow: CheckStatus) -> bool {
    use CheckStatus::{Fail, Pass, Warn};
    matches!(
        (exact, flow),
        (Fail, Fail | Warn) | (Pass, Pass | Warn) | (Warn, _)
    )
}

fn gaps_set(spec: &Value) -> std::collections::BTreeSet<(&str, &str, &str)> {
    spec["known_gaps"]
        .as_array()
        .map(|arr| {
            arr.iter()
                .map(|g| {
                    (
                        g["tier"].as_str().unwrap(),
                        g["case"].as_str().unwrap(),
                        g["metric"].as_str().unwrap(),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// Runs every case of `tier` on both engines, prints the table and fails on any disagreement.
fn xval_tier(tier: &str) {
    let spec = spec();
    let tol = &spec["tolerances"];
    let gaps = gaps_set(&spec);
    let mut rows = Vec::new();
    let mut failures = Vec::new();
    let t0 = Instant::now();
    for case in spec["cases"].as_array().unwrap() {
        if case["tier"] != tier {
            continue;
        }
        let name = case["name"].as_str().unwrap();
        // dev aid: XVAL_CASE=p2-vitess runs a single case
        if std::env::var("XVAL_CASE").is_ok_and(|c| c != name) {
            continue;
        }
        let req = case_request(&spec, case);
        let t = Instant::now();
        let exact = run(&req);
        let exact_s = t.elapsed().as_secs_f64();
        let flow = run_flow(&RunRequest {
            engine: EngineKind::Flow,
            ..req
        });
        println!(
            "{tier}/{name}: exact {exact_s:.1} s, events {}, truncated {}; flow {:.1} s",
            exact.summary.events_processed,
            exact.summary.truncated,
            t.elapsed().as_secs_f64() - exact_s,
        );
        if exact.summary.truncated {
            failures.push(format!("{name}: exact run truncated"));
        }
        let (me, mf) = (
            metrics(&exact.summary, &exact.buckets),
            metrics(&flow.summary, &flow.buckets),
        );
        let (se, sf) = (statuses(&exact.summary), statuses(&flow.summary));
        for metric in case["metrics"].as_array().unwrap() {
            let metric = metric.as_str().unwrap();
            let (rel, abs) = (
                tol[metric]["rel"].as_f64().unwrap(),
                tol[metric]["abs"].as_f64().unwrap(),
            );
            let (e, f) = (me[metric], mf[metric]);
            let allowed = abs.max(rel * e.abs());
            let mut ok = within(e, f, rel, abs);
            let mut note = String::new();
            if let (Some(&a), Some(&b)) = (se.get(metric), sf.get(metric))
                && !statuses_agree(a, b)
            {
                ok = false;
                note = format!(" status {a:?} vs {b:?}");
            }
            let is_gap = gaps.contains(&(tier, name, metric));
            let row = format!("{name} | {metric} | {e:.3} | {f:.3} | {allowed:.3}{note}");
            if !ok && !is_gap {
                failures.push(row.clone());
            }
            let prefix = if ok {
                "  "
            } else if is_gap {
                "~ "
            } else {
                "x "
            };
            rows.push(format!("{prefix}{row}"));
        }
    }
    println!("  case | metric | exact | flow | allowed");
    for r in &rows {
        println!("{r}");
    }
    println!("tier {tier}: {:.1} s total", t0.elapsed().as_secs_f64());
    if !failures.is_empty() {
        println!("FAILURES:\n{}", failures.join("\n"));
    }
    assert!(failures.is_empty(), "{} disagreements", failures.len());
}

#[test]
fn within_rule() {
    assert!(within(100.0, 104.0, 0.05, 0.0));
    assert!(!within(100.0, 106.0, 0.05, 0.0));
    assert!(within(0.0, 40.0, 0.3, 50.0));
}

#[test]
fn xval_spec_is_consistent() {
    let spec = spec();
    assert_eq!(spec["version"], 1);
    let tol = spec["tolerances"].as_object().unwrap();
    let tiers = spec["tiers"].as_object().unwrap();
    let cases = spec["cases"].as_array().unwrap();
    for case in cases {
        let name = case["name"].as_str().unwrap();
        let tier = case["tier"].as_str().unwrap();
        let t = tiers
            .get(tier)
            .unwrap_or_else(|| panic!("{name}: no tier {tier}"));
        scenario_file(t["scenario"].as_str().unwrap());
        preset(case["preset"].as_str().unwrap());
        for m in case["metrics"].as_array().unwrap() {
            let m = m.as_str().unwrap();
            assert!(tol.contains_key(m), "{name}: no tolerance for {m}");
        }
        // every case builds on both engines
        let req = case_request(&spec, case);
        common::try_build(&req).unwrap_or_else(|e| panic!("{name}: {e}"));
        try_build_flow(&RunRequest {
            engine: EngineKind::Flow,
            ..req
        })
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    for (id, rel) in CHECK_REL {
        let key = format!("check:{}", check_name(id));
        assert_eq!(tol[&key]["rel"].as_f64(), Some(rel), "{key}");
    }
    assert_eq!(tol["check:fairness"]["abs"].as_f64(), Some(FAIRNESS_ABS));
    for tier in tiers.keys() {
        assert!(
            cases.iter().any(|c| c["tier"] == *tier),
            "tier {tier} unused"
        );
    }
    for gap in spec["known_gaps"].as_array().unwrap() {
        let tier = gap["tier"].as_str().expect("gap tier");
        let name = gap["case"].as_str().expect("gap case");
        let metric = gap["metric"].as_str().expect("gap metric");
        let reason = gap["reason"].as_str().expect("gap reason");
        assert!(!reason.trim().is_empty(), "empty gap reason");
        let c = cases
            .iter()
            .find(|c| c["tier"] == tier && c["name"] == name)
            .unwrap_or_else(|| panic!("gap references missing {tier}/{name}"));
        assert!(
            c["metrics"]
                .as_array()
                .unwrap()
                .iter()
                .any(|m| m.as_str() == Some(metric)),
            "gap {tier}/{name}/{metric} not in case metrics"
        );
    }
    // ruling P5-10: a preset the flow engine builds has a case; the others are unmodelled kinds
    let dir = format!(
        "{}/../../../testdata/flashsale/presets",
        env!("CARGO_MANIFEST_DIR")
    );
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .filter_map(|f| f.strip_suffix(".json").map(str::to_owned))
        .collect();
    names.sort();
    assert!(names.len() >= 4);
    let t = &tiers["100k"];
    for name in names {
        // Cases above already validated their preset with the matching scenario.
        if cases.iter().any(|c| c["preset"] == name.as_str()) {
            continue;
        }
        let mut req = request(
            preset(&name),
            scenario_file(t["scenario"].as_str().unwrap()),
            spec["seed"].as_str().unwrap(),
            t["duration_ms"].as_u64().unwrap(),
        );
        req.engine = EngineKind::Flow;
        match try_build_flow(&req) {
            Ok(_) => panic!("preset {name} has no xval case"),
            Err(e) => assert!(e.contains(": no flow model for "), "preset {name}: {e}"),
        }
    }
}

#[test]
#[ignore = "slow: make xval"]
fn xval_100k() {
    xval_tier("100k");
}

#[test]
#[ignore = "slow: make xval"]
fn xval_1m() {
    xval_tier("1m");
}
