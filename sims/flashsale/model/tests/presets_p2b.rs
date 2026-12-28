//! P2b presets 05-08 qualitative proofs, cut-off async settlement check, and golden skeleton.

mod common;

use common::{Run, preset, request, run, scenario_file, set, summary, testdata};
use failcraft_schema::{CheckStatus, FlashSaleSummary, RunRequest};
use serde_json::{Value, json};

const GOLDEN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../testdata/goldens/flashsale-stores-async.json"
);

fn counter(r: &Run, id: &str) -> u64 {
    r.counters.get(id).copied().unwrap_or(0)
}

fn go(p: &str, scenario: &str, patch: &[(&str, Value)]) -> (Run, FlashSaleSummary) {
    let mut d = preset(p);
    for (ptr, v) in patch {
        set(&mut d, ptr, v.clone());
    }
    let r = run(&request(
        d,
        scenario_file(scenario),
        "000000000000002a",
        60_000,
    ));
    let s = summary(&r);
    (r, s)
}

#[test]
fn p05_group_commit_is_correct_and_faster_than_p02() {
    let (_, s5) = go("05-group-commit", "alibaba-2012-mini", &[]);
    let (_, s2) = go("02-select-for-update", "alibaba-2012-mini", &[]);
    assert_eq!(s5.checks[0].status, CheckStatus::Pass);
    assert!(s5.latency.p99_ns < s2.latency.p99_ns);
}

#[test]
fn p06_row_per_unit_passes_every_check_without_a_hot_lock() {
    let (r6, s6) = go("06-row-per-unit", "alibaba-2012-mini", &[]);
    let (r2, _) = go("02-select-for-update", "alibaba-2012-mini", &[]);
    assert!(
        s6.checks.iter().all(|c| c.status == CheckStatus::Pass),
        "{:?}",
        s6.checks
    );
    let w = |r: &Run| counter(r, r#"lock_waits_total{box="pg"}"#);
    assert!(w(&r6) * 10 < w(&r2));
}

#[test]
fn p07_bucketed_false_sold_out_and_its_fix() {
    let (_, s) = go("07-bucketed", "alibaba-2012-mini", &[]);
    assert_eq!(
        (s.checks[0].status, s.checks[1].status),
        (CheckStatus::Pass, CheckStatus::Fail)
    );
    let (_, fixed) = go(
        "07-bucketed",
        "alibaba-2012-mini",
        &[("/boxes/3/strategy/probes", json!(8))],
    );
    assert_eq!(fixed.checks[1].status, CheckStatus::Pass);
}

#[test]
fn p08_redis_queue_answers_fastest_but_false_sold_outs() {
    // The preset as shipped (pay.fail_prob = 0.02): a payment failure returns a unit through the
    // Restore->INCR window, and buyers arriving in that window are told sold out while the unit
    // is in flight. That Undersold FAIL is the preset's documented trade-off (the scenarios page
    // says to expect it); every other check passes. (This test used to patch fail_prob to 0 and
    // assert all-pass, which disagreed with the live preset.)
    let (_, s8) = go("08-redis-queue", "alibaba-2012-mini", &[]);
    let (_, s4) = go("04-conditional-update", "alibaba-2012-mini", &[]);
    assert_eq!(s8.checks[1].status, CheckStatus::Fail, "{:?}", s8.checks);
    assert!(
        s8.checks
            .iter()
            .enumerate()
            .all(|(i, c)| i == 1 || c.status == CheckStatus::Pass),
        "{:?}",
        s8.checks
    );
    assert!(s8.latency.p99_ns < s4.latency.p99_ns);
}

#[test]
fn p08_failover_oversells() {
    let (r, s) = go(
        "08-redis-queue",
        "redis-failover",
        &[(
            "/boxes/3/replication/lag",
            json!({"kind":"exponential","mean_ns":100_000_000}),
        )],
    );
    assert_eq!(s.checks[0].status, CheckStatus::Fail);
    assert!(counter(&r, r#"failover_lost_writes_total{box="kv"}"#) > 0);
}

#[test]
fn cut_off_async_run_judges_only_settled_state() {
    let r = run(&request(
        preset("08-redis-queue"),
        scenario_file("alibaba-2012-mini"),
        "000000000000002a",
        1_500,
    ));
    let s = summary(&r);
    assert_eq!(s.checks[0].status, CheckStatus::Pass);
    assert_eq!(s.checks[2].status, CheckStatus::Pass);
    assert_eq!(s.checks[3].status, CheckStatus::Pass);
    assert_eq!(s.checks[4].status, CheckStatus::Pass);
}

fn replace_store(kind: &str, mut cfg: Value) -> Value {
    cfg["id"] = json!("pg");
    cfg["kind"] = json!(kind);
    cfg
}

fn p2b_golden_cases() -> Vec<(String, RunRequest)> {
    let defaults = testdata("flashsale/box-defaults.json");
    let scen_default = || scenario_file("alibaba-2012-mini");
    let req = |d: Value, s: Value| request(d, s, "000000000000002a", 60_000);

    let mut failover = preset("08-redis-queue");
    set(
        &mut failover,
        "/boxes/3/replication/lag",
        json!({"kind":"exponential","mean_ns":100_000_000}),
    );

    let mut kafka = preset("08-redis-queue");
    set(
        &mut kafka,
        "/boxes/6/broker",
        json!({
            "kind": "kafka",
            "partitions": 6,
            "key": "order",
            "rebalance": "consumer",
            "rebalance_ms": 3000,
            "commit": "after_process",
            "consumer": "group"
        }),
    );

    let mut mysql_rr = preset("01-naive-rmw");
    let mut mysql_cfg = replace_store("mysql", defaults["mysql"].clone());
    mysql_cfg["strategy"] = json!({"kind": "naive_rmw"});
    set(&mut mysql_rr, "/boxes/3", mysql_cfg);

    let mut yugabyte = preset("04-conditional-update");
    set(
        &mut yugabyte,
        "/boxes/3",
        replace_store("distributed_sql", defaults["distributed_sql"].clone()),
    );

    let mut dynamo = preset("04-conditional-update");
    set(
        &mut dynamo,
        "/boxes/3",
        replace_store("nosql", defaults["nosql"].clone()),
    );

    vec![
        (
            "preset-05-group-commit-seed42".into(),
            req(preset("05-group-commit"), scen_default()),
        ),
        (
            "preset-06-row-per-unit-seed42".into(),
            req(preset("06-row-per-unit"), scen_default()),
        ),
        (
            "preset-07-bucketed-seed42".into(),
            req(preset("07-bucketed"), scen_default()),
        ),
        (
            "preset-08-redis-queue-seed42".into(),
            req(preset("08-redis-queue"), scen_default()),
        ),
        (
            "preset-08-redis-failover-seed42".into(),
            req(failover, scenario_file("redis-failover")),
        ),
        ("preset-08-kafka-seed42".into(), req(kafka, scen_default())),
        (
            "preset-01-mysql-rr-seed42".into(),
            req(mysql_rr, scen_default()),
        ),
        (
            "preset-04-yugabyte-seed42".into(),
            req(yugabyte, scen_default()),
        ),
        (
            "preset-04-dynamodb-seed42".into(),
            req(dynamo, scen_default()),
        ),
    ]
}

#[test]
fn golden_requests_match_p2b_sources() {
    let file: Value = serde_json::from_str(&std::fs::read_to_string(GOLDEN).unwrap()).unwrap();
    let cases = file["cases"].as_array().unwrap();
    let want = p2b_golden_cases();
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

#[test]
#[ignore]
fn write_p2b_golden_skeleton() {
    let cases: Vec<Value> = p2b_golden_cases()
        .into_iter()
        .map(|(name, req)| json!({"name": name, "request": req}))
        .collect();
    let mut out = serde_json::to_string_pretty(&json!({"cases": cases})).unwrap();
    out.push('\n');
    std::fs::write(GOLDEN, out).unwrap();
}
