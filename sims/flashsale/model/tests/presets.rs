//! The four presets against the default scenario (seed 0x2a, 60 s), plus the undersell demo.

mod common;

use common::{Run, kind_name, preset, request, run, scenario_file, set, summary};
use failcraft_schema::{CheckStatus, FlashSaleSummary, RunRequest};
use serde_json::{Value, json};

fn go(p: &str, patch: &[(&str, Value)]) -> (Run, FlashSaleSummary) {
    let mut d = preset(p);
    for (ptr, v) in patch {
        set(&mut d, ptr, v.clone());
    }
    let r = run(&request(
        d,
        scenario_file("alibaba-2012-mini"),
        "000000000000002a",
        60_000,
    ));
    let s = summary(&r);
    (r, s)
}

#[test]
fn p1_naive_oversells_with_lost_update_witnesses() {
    let (_, s) = go("01-naive-rmw", &[]);
    let c = &s.checks[0];
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.value > 0.0 && !c.witnesses.is_empty());
    for w in &c.witnesses {
        assert_eq!(
            w.iter()
                .map(|id| kind_name(&s.witness_events, *id))
                .collect::<Vec<_>>(),
            ["read", "read", "write", "write"]
        );
    }
}

#[test]
fn p2_select_for_update_correct_but_slower_than_p4() {
    let (_, s2) = go("02-select-for-update", &[]);
    let (_, s4) = go("04-conditional-update", &[]);
    assert_eq!(s2.checks[0].value, 0.0);
    assert!(
        s2.latency.p99_ns > s4.latency.p99_ns,
        "{} vs {}",
        s2.latency.p99_ns,
        s4.latency.p99_ns
    );
}

#[test]
fn p3_optimistic_correct_with_retries() {
    let (r, s) = go("03-optimistic-retry", &[]);
    assert_eq!(s.checks[0].value, 0.0);
    assert!(r.counters[r#"retries_total{box="checkout"}"#] > 0);
}

#[test]
fn p4_conditional_update_passes_every_check() {
    let (_, s) = go("04-conditional-update", &[]);
    assert!(
        s.checks.iter().all(|c| c.status == CheckStatus::Pass),
        "{:?}",
        s.checks
    );
}

#[test]
fn p1_under_repeatable_read_no_oversell_but_40001() {
    let (r, s) = go(
        "01-naive-rmw",
        &[("/boxes/3/isolation", json!("repeatable_read"))],
    );
    assert_eq!(s.checks[0].value, 0.0);
    assert!(r.counters[r#"errors_total{box="checkout",code="40001"}"#] > 0);
}

/// A2: a refused connect costs >= 1 ms. With 3 connections for 20 pool slots and no checkout
/// backoff, the uncapped confirm/restore retries (ruling P2a-4) used to spin at one instant
/// until `max_events`.
#[test]
fn gate_refusals_with_no_backoff_still_finish() {
    let (r, _) = go(
        "04-conditional-update",
        &[
            ("/boxes/3/max_connections", json!(3)),
            ("/boxes/2/retry/backoff", json!({"kind": "none"})),
        ],
    );
    let (o, p) = (
        r.engine.model().outcome_counts(),
        r.engine.model().payment_view(),
    );
    assert!(!r.summary.truncated);
    assert_eq!(o.unresolved_attempts, 0);
    assert!(o.too_many_clients > 0);
    // every compensation landed, through refusals
    assert_eq!(p.orders_pending, 0);
}

// Pinned by `find_undersell_seed` (first seed in 1..=1000 that undersells).
const UNDERSELL_SEED: &str = "00000000000000bf";
// The golden case keeps the seed it was recorded with, from before the idempotency key writes.
const GOLDEN_UNDERSELL_SEED: &str = "000000000000016b";

fn undersell_request(seed: &str) -> RunRequest {
    let mut d = preset("01-naive-rmw");
    set(
        &mut d,
        "/boxes/4/latency",
        json!({"kind":"exponential","mean_ns":100_000_000}),
    );
    set(&mut d, "/boxes/4/fail_prob", json!(0.2));
    set(&mut d, "/boxes/4/timeout_ms", json!(5000));
    request(d, scenario_file("undersell-demo"), seed, 60_000)
}

#[test]
fn naive_restore_can_undersell() {
    let s = summary(&run(&undersell_request(UNDERSELL_SEED)));
    let c = &s.checks[1];
    assert_eq!(c.status, CheckStatus::Fail);
    assert!(c.value > 0.0);
    assert_eq!(kind_name(&s.witness_events, c.witnesses[0][1]), "rejected");
}

#[test]
#[ignore]
fn find_undersell_seed() {
    for n in 1u64..=1000 {
        let seed = format!("{n:016x}");
        let s = summary(&run(&undersell_request(&seed)));
        if s.checks[1].value > 0.0 {
            println!(
                "UNDERSELL_SEED = {seed} (undersold {}, oversold {})",
                s.checks[1].value, s.checks[0].value
            );
            return;
        }
    }
    panic!("no seed in 1..=1000 undersells");
}

const PRESETS: [&str; 4] = [
    "01-naive-rmw",
    "02-select-for-update",
    "03-optimistic-retry",
    "04-conditional-update",
];
const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../testdata/goldens/flashsale-presets.json"
);

fn golden_request(p: &str) -> RunRequest {
    request(
        preset(p),
        scenario_file("alibaba-2012-mini"),
        "000000000000002a",
        60_000,
    )
}

/// The golden cases in file order: the four presets, preset 01 under REPEATABLE READ (the
/// `p1-naive-rr` conformance case) and the undersell demo.
fn golden_cases() -> Vec<(String, RunRequest)> {
    let mut cases: Vec<(String, RunRequest)> = PRESETS
        .iter()
        .map(|p| (format!("preset-{p}-seed42"), golden_request(p)))
        .collect();
    let mut rr = preset("01-naive-rmw");
    set(&mut rr, "/boxes/3/isolation", json!("repeatable_read"));
    cases.push((
        "preset-01-naive-rmw-repeatable-read-seed42".into(),
        request(
            rr,
            scenario_file("alibaba-2012-mini"),
            "000000000000002a",
            60_000,
        ),
    ));
    let seed = u64::from_str_radix(GOLDEN_UNDERSELL_SEED, 16).unwrap();
    cases.push((
        format!("undersell-demo-seed{seed}"),
        undersell_request(GOLDEN_UNDERSELL_SEED),
    ));
    cases
}

#[test]
fn golden_requests_match_their_sources() {
    let file: Value = serde_json::from_str(&std::fs::read_to_string(GOLDEN).unwrap()).unwrap();
    let cases = file["cases"].as_array().unwrap();
    let want = golden_cases();
    assert_eq!(cases.len(), want.len());
    for (c, (name, req)) in cases.iter().zip(want) {
        assert_eq!(c["name"], name.as_str());
        assert_eq!(
            c["request"],
            serde_json::to_value(req).unwrap(),
            "{name}: golden drifted from its source"
        );
    }
}

/// Writes the golden file with `name` and `request` only; `make goldens` fills in the hashes.
#[test]
#[ignore]
fn write_golden_skeleton() {
    let cases: Vec<Value> = golden_cases()
        .into_iter()
        .map(|(name, req)| json!({"name": name, "request": req}))
        .collect();
    let mut out = serde_json::to_string_pretty(&json!({"cases": cases})).unwrap();
    out.push('\n');
    std::fs::write(GOLDEN, out).unwrap();
}
