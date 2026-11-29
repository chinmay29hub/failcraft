#![allow(dead_code)]
//! Helpers shared by the flashsale integration tests.

use std::collections::BTreeMap;
use std::str::FromStr;

use failcraft_engine_core::{Engine, EngineOptions, StepOutcome};
use failcraft_schema::{BucketSnapshot, EngineKind, RunOptions, RunRequest, RunSummary, Seed};
use failcraft_sim_flashsale::{FlashSale, build};
use serde_json::{Value, json};

/// What the registry does (Task 0): validate the options, then build.
pub fn try_build(req: &RunRequest) -> Result<Engine<FlashSale>, String> {
    build(
        req,
        EngineOptions::from_request(req)?,
        env!("CARGO_PKG_VERSION"),
    )
}

pub struct Run {
    pub engine: Engine<FlashSale>,
    pub summary: RunSummary,
    /// Every counter summed over the buckets.
    pub counters: BTreeMap<String, u64>,
    pub buckets: Vec<BucketSnapshot>,
}

/// Builds `req` and steps it until it finishes, collecting every bucket.
pub fn run(req: &RunRequest) -> Run {
    let mut engine = try_build(req).unwrap();
    let mut buckets = Vec::new();
    loop {
        let outcome = engine.step(100_000);
        buckets.extend(engine.take_buckets());
        if matches!(outcome, StepOutcome::Finished { .. }) {
            break;
        }
    }
    let mut counters = BTreeMap::new();
    for b in &buckets {
        for (id, n) in &b.counters {
            *counters.entry(id.clone()).or_insert(0) += n;
        }
    }
    let summary = engine.summary();
    Run {
        engine,
        summary,
        counters,
        buckets,
    }
}

/// buyers → checkout (no LB, no payment): replicas 1, threads 4, pool 4, app constant 2 ms,
/// idempotency false, per_user_limit_check "none", db_timeout_ms 5000, retry {1, none}; pg:
/// cpu 4, max_connections 100, stmt constant 300 µs, commit constant 1 ms, the given
/// strategy/isolation. Box order: [buyers, checkout, pg].
pub fn tiny(strategy: Value, isolation: &str) -> Value {
    json!({
        "boxes": [
            {"id": "buyers", "kind": "buyers"},
            {"id": "checkout", "kind": "checkout", "replicas": 1, "threads_per_replica": 4,
             "pool_size": 4, "app_time": {"kind": "constant", "ns": 2_000_000},
             "idempotency": false, "per_user_limit_check": "none", "db_timeout_ms": 5000,
             "retry": {"max_attempts": 1, "backoff": {"kind": "none"}}},
            {"id": "pg", "kind": "postgres", "isolation": isolation, "max_connections": 100,
             "cpu_cores": 4, "stmt_time": {"kind": "constant", "ns": 300_000},
             "commit_time": {"kind": "constant", "ns": 1_000_000}, "strategy": strategy}
        ],
        "links": [
            {"from": "buyers", "to": "checkout", "role": "http"},
            {"from": "checkout", "to": "pg", "role": "stock_store"}
        ]
    })
}

/// skus [{id "sku-0", stock, per_user_limit null}], buyers {count, uniform{window_ms}, dc 0,
/// dc_delay constant 0, think constant 0, retry {1, none}, timeout_ms 10000},
/// payment_window_ms 900000.
pub fn scenario(count: u32, stock: u64, window_ms: u32) -> Value {
    json!({
        "skus": [{"id": "sku-0", "stock": stock, "per_user_limit": null}],
        "buyers": {
            "count": count,
            "arrival": {"kind": "uniform", "window_ms": window_ms},
            "double_click_prob": 0.0,
            "double_click_delay": {"kind": "constant", "ns": 0},
            "think_time": {"kind": "constant", "ns": 0},
            "retry": {"max_attempts": 1, "backoff": {"kind": "none"}},
            "timeout_ms": 10000
        },
        "payment_window_ms": 900000
    })
}

pub fn request(design: Value, scenario: Value, seed: &str, duration_ms: u64) -> RunRequest {
    RunRequest {
        schema_version: 1,
        sim: "flashsale".into(),
        engine: EngineKind::Exact,
        seed: Seed::from_str(seed).unwrap(),
        duration_ms,
        params: json!({"design": design, "scenario": scenario}),
        options: RunOptions {
            bucket_ms: 100,
            max_events: 50_000_000,
        },
    }
}

pub fn base_design() -> Value {
    json!({
        "boxes": [
            {"id": "buyers", "kind": "buyers"},
            {"id": "lb", "kind": "load_balancer", "algorithm": "round_robin"},
            {"id": "checkout", "kind": "checkout", "replicas": 2, "threads_per_replica": 8,
             "pool_size": 10, "app_time": {"kind": "constant", "ns": 2000000},
             "idempotency": true, "per_user_limit_check": "unique_constraint",
             "db_timeout_ms": 5000,
             "retry": {"max_attempts": 3,
                       "backoff": {"kind": "exponential", "base_ms": 50, "cap_ms": 500}}},
            {"id": "pg", "kind": "postgres", "isolation": "read_committed",
             "max_connections": 100, "cpu_cores": 4,
             "stmt_time": {"kind": "constant", "ns": 300000},
             "commit_time": {"kind": "constant", "ns": 1000000},
             "strategy": {"kind": "optimistic", "max_retries": 5}},
            {"id": "pay", "kind": "payment", "latency": {"kind": "constant", "ns": 1000000},
             "fail_prob": 0.02, "timeout_ms": 2000}
        ],
        "links": [
            {"from": "buyers", "to": "lb", "role": "http"},
            {"from": "lb", "to": "checkout", "role": "http"},
            {"from": "checkout", "to": "pg", "role": "stock_store"},
            {"from": "checkout", "to": "pay", "role": "payment_provider"}
        ]
    })
}

pub fn base_scenario() -> Value {
    json!({
        "skus": [{"id": "sku-0", "stock": 500, "per_user_limit": 1}],
        "buyers": {
            "count": 2000,
            "arrival": {"kind": "spike", "window_ms": 2000},
            "double_click_prob": 0.05,
            "double_click_delay": {"kind": "uniform", "min_ns": 50000000, "max_ns": 300000000},
            "think_time": {"kind": "constant", "ns": 0},
            "retry": {"max_attempts": 3,
                      "backoff": {"kind": "full_jitter", "base_ms": 200, "cap_ms": 2000}},
            "timeout_ms": 10000
        },
        "payment_window_ms": 900000
    })
}

/// JSON-pointer set: replaces the value, or inserts the last key when its parent object
/// exists. Panics when the parent is missing.
pub fn set(v: &mut Value, ptr: &str, x: Value) {
    if let Some(t) = v.pointer_mut(ptr) {
        *t = x;
        return;
    }
    let (parent, key) = ptr.rsplit_once('/').expect("pointer needs a parent");
    v.pointer_mut(parent)
        .unwrap_or_else(|| panic!("missing parent of {ptr}"))
        .as_object_mut()
        .unwrap_or_else(|| panic!("parent of {ptr} is not an object"))
        .insert(key.into(), x);
}
