//! Queueing-theory validation. M/M/1: mean time in system W = 1 / (mu - lambda).
//! M/D/1 (constant service D): W = D + rho * D / (2 * (1 - rho)).

use failcraft_engine_core::{Engine, EngineOptions, StepOutcome};
use failcraft_schema::{RunRequest, RunSummary};
use failcraft_sim_toy::{SingleQueue, build};
use serde_json::{Value, json};

fn request(params: Value, duration_ms: u64, bucket_ms: u64, max_events: u64) -> Value {
    json!({
        "schema_version": 1, "sim": "toy.single-queue", "engine": "exact",
        "seed": "0000000000000001", "duration_ms": duration_ms, "params": params,
        "options": {"bucket_ms": bucket_ms, "max_events": max_events}
    })
}

fn try_build(v: Value) -> Result<Engine<SingleQueue>, String> {
    let req: RunRequest = serde_json::from_value(v).map_err(|e| e.to_string())?;
    build(
        &req,
        EngineOptions::from_request(&req)?,
        env!("CARGO_PKG_VERSION"),
    )
}

fn run(mut e: Engine<SingleQueue>) -> RunSummary {
    while e.step(100_000) == StepOutcome::Running {}
    e.summary()
}

fn mean_w_ns(lambda: u64, mu: u64) -> f64 {
    let p = json!({"arrival_rate_per_s": lambda, "service_rate_per_s": mu});
    let s = run(try_build(request(p, 600_000, 100, 50_000_000)).unwrap());
    s.sim_summary["mean_time_in_system_ns"].as_u64().unwrap() as f64
}

#[test]
fn mm1_rho_half() {
    let w = mean_w_ns(500, 1000);
    assert!((w - 2_000_000.0).abs() / 2_000_000.0 < 0.03, "W={w}");
}

#[test]
fn mm1_rho_point_eight() {
    let w = mean_w_ns(800, 1000);
    assert!((w - 5_000_000.0).abs() / 5_000_000.0 < 0.05, "W={w}");
}

#[test]
fn md1_constant_service_dist() {
    // lambda = 500/s, D = 1 ms: rho = 0.5, W = 1 ms + 0.5 ms.
    let p = json!({"arrival_rate_per_s": 500, "service_rate_per_s": 1,
        "service_dist": {"kind": "constant", "ns": 1_000_000}});
    let s = run(try_build(request(p, 600_000, 100, 50_000_000)).unwrap());
    let w = s.sim_summary["mean_time_in_system_ns"].as_u64().unwrap() as f64;
    assert!((w - 1_500_000.0).abs() / 1_500_000.0 < 0.03, "W={w}");
}

#[test]
fn rejects_bad_requests() {
    let ok = json!({"arrival_rate_per_s": 500, "service_rate_per_s": 1000});
    let mut cases: Vec<(&str, Value, &str)> = Vec::new();
    let mut with = |name, f: &dyn Fn(&mut Value), needle| {
        let mut v = request(ok.clone(), 1000, 100, 1000);
        f(&mut v);
        cases.push((name, v, needle));
    };
    with(
        "schema_version",
        &|v| v["schema_version"] = json!(99),
        "schema_version",
    );
    with("sim", &|v| v["sim"] = json!("nope"), "sim");
    with("engine", &|v| v["engine"] = json!("flow"), "engine");
    with(
        "zero arrival",
        &|v| v["params"]["arrival_rate_per_s"] = json!(0),
        "arrival_rate_per_s",
    );
    with(
        "negative service",
        &|v| v["params"]["service_rate_per_s"] = json!(-5),
        "service_rate_per_s",
    );
    with(
        "non-number",
        &|v| v["params"]["arrival_rate_per_s"] = json!("fast"),
        "params",
    );
    with("missing params", &|v| v["params"] = json!({}), "params");
    with(
        "zero bucket",
        &|v| v["options"]["bucket_ms"] = json!(0),
        "bucket_ms",
    );
    with(
        "too many buckets",
        &|v| v["duration_ms"] = json!(100_000_001u64),
        "buckets",
    );
    with(
        "end time beyond 2^53 ns",
        &|v| v["duration_ms"] = json!(9_007_199_255u64),
        "duration_ms",
    );
    with(
        "unknown param",
        &|v| v["params"]["arrival_rate"] = json!(5),
        "unknown field `arrival_rate`",
    );
    with(
        "unknown dist field",
        &|v| v["params"]["service_dist"] = json!({"kind": "constant", "ns": 1, "sigma": 2}),
        "unknown field `sigma`",
    );
    for (name, v, needle) in cases {
        match try_build(v) {
            Ok(_) => panic!("{name}: expected Err"),
            Err(m) => assert!(
                m.contains(needle),
                "{name}: {m:?} should mention {needle:?}"
            ),
        }
    }
}

#[test]
fn unstable_queue_truncates() {
    let p = json!({"arrival_rate_per_s": 2000, "service_rate_per_s": 1000});
    let s = run(try_build(request(p, 3_600_000, 1000, 100_000)).unwrap());
    assert!(s.truncated);
    assert_eq!(s.events_processed, 100_000);
}
