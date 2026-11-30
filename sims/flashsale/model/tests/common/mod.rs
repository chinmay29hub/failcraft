#![allow(dead_code)]
//! Helpers shared by the flashsale integration tests.

use std::collections::BTreeMap;
use std::str::FromStr;

use failcraft_engine_core::{Engine, EngineOptions, Model, StepOutcome};
use failcraft_schema::{
    BucketSnapshot, DomainEvent, DomainEventKind, EngineKind, FlashSaleSummary, RunOptions,
    RunRequest, RunSummary, Seed,
};
use failcraft_sim_flashsale::flow::FlashSaleFlow;
use failcraft_sim_flashsale::{FlashSale, build, build_flow};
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

/// Steps `engine` until it finishes, collecting every bucket and the counters summed over them.
fn drive<M: Model>(
    mut engine: Engine<M>,
) -> (
    Engine<M>,
    RunSummary,
    BTreeMap<String, u64>,
    Vec<BucketSnapshot>,
) {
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
    (engine, summary, counters, buckets)
}

/// Builds `req` and steps it until it finishes, collecting every bucket.
pub fn run(req: &RunRequest) -> Run {
    let (engine, summary, counters, buckets) = drive(try_build(req).unwrap());
    Run {
        engine,
        summary,
        counters,
        buckets,
    }
}

pub struct FlowRun {
    pub engine: Engine<FlashSaleFlow>,
    pub summary: RunSummary,
    pub counters: BTreeMap<String, u64>,
    pub buckets: Vec<BucketSnapshot>,
}

/// `build_flow` through the registry's option check, as `try_build` does for exact.
pub fn try_build_flow(req: &RunRequest) -> Result<Engine<FlashSaleFlow>, String> {
    build_flow(
        req,
        EngineOptions::from_request(req)?,
        env!("CARGO_PKG_VERSION"),
    )
}

/// `run` for the flow engine.
pub fn run_flow(req: &RunRequest) -> FlowRun {
    let (engine, summary, counters, buckets) = drive(try_build_flow(req).unwrap());
    FlowRun {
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
    design(
        vec![
            json!({"id": "buyers", "kind": "buyers"}),
            checkout_box("checkout"),
            pg_box("pg", strategy, isolation),
        ],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", "pg", "stock_store"),
        ],
    )
}

/// The buyers box.
pub fn buyers() -> Value {
    json!({"id": "buyers", "kind": "buyers"})
}

/// A design from boxes and `(from, to, role)` links.
pub fn design(boxes: Vec<Value>, links: &[(&str, &str, &str)]) -> Value {
    let links: Vec<Value> = links
        .iter()
        .map(|(from, to, role)| json!({"from": from, "to": to, "role": role}))
        .collect();
    json!({"boxes": boxes, "links": links})
}

/// `tiny()`'s checkout box.
pub fn checkout_box(id: &str) -> Value {
    json!({"id": id, "kind": "checkout", "replicas": 1, "threads_per_replica": 4,
           "pool_size": 4, "app_time": {"kind": "constant", "ns": 2_000_000},
           "idempotency": false, "per_user_limit_check": "none", "db_timeout_ms": 5000,
           "retry": {"max_attempts": 1, "backoff": {"kind": "none"}}})
}

/// `tiny()`'s postgres box with the given strategy and isolation.
pub fn pg_box(id: &str, strategy: Value, isolation: &str) -> Value {
    json!({"id": id, "kind": "postgres", "isolation": isolation, "max_connections": 100,
           "cpu_cores": 4, "stmt_time": {"kind": "constant", "ns": 300_000},
           "commit_time": {"kind": "constant", "ns": 1_000_000}, "strategy": strategy})
}

/// `box-defaults.json`'s mysql with `tiny()`'s constant times (stmt 300 µs, commit 1 ms),
/// `max_connections` 100 and the given strategy/isolation.
pub fn my_box(id: &str, strategy: Value, isolation: &str) -> Value {
    let mut b = testdata("flashsale/box-defaults.json")["mysql"].clone();
    b["id"] = json!(id);
    b["kind"] = json!("mysql");
    b["isolation"] = json!(isolation);
    b["strategy"] = strategy;
    b["max_connections"] = json!(100);
    b["stmt_time"] = json!({"kind": "constant", "ns": 300_000});
    b["commit_time"] = json!({"kind": "constant", "ns": 1_000_000});
    b
}

/// `[buyers, checkout, store]` with `buyers → checkout` (http) and `checkout → store`
/// (stock_store).
pub fn store_design(store: Value) -> Value {
    let id = store["id"]
        .as_str()
        .expect("the store box has an id")
        .to_owned();
    design(
        vec![
            json!({"id": "buyers", "kind": "buyers"}),
            checkout_box("checkout"),
            store,
        ],
        &[
            ("buyers", "checkout", "http"),
            ("checkout", &id, "stock_store"),
        ],
    )
}

/// `store_design(store)` run 60 s on `scenario(count, stock, window_ms)` with seed `…2a`.
pub fn store_run(store: Value, count: u32, stock: u64, window_ms: u32) -> Run {
    store_run_with(store, count, stock, window_ms, &[])
}

/// `store_run` with JSON-pointer `set` patches applied to the design first.
pub fn store_run_with(
    store: Value,
    count: u32,
    stock: u64,
    window_ms: u32,
    patches: &[(&str, Value)],
) -> Run {
    let mut d = store_design(store);
    for (ptr, x) in patches {
        set(&mut d, ptr, x.clone());
    }
    run(&request(
        d,
        scenario(count, stock, window_ms),
        "000000000000002a",
        60_000,
    ))
}

/// `store_run_with` patches: the checkout gets 64 threads and 64 pool connections.
pub fn wide() -> Vec<(&'static str, Value)> {
    vec![
        ("/boxes/1/threads_per_replica", json!(64)),
        ("/boxes/1/pool_size", json!(64)),
    ]
}

/// `checkout_box("checkout")` with replicas 4, threads 32 and pool 32 (128 client connections).
pub fn wide_checkout() -> Value {
    let mut c = checkout_box("checkout");
    c["replicas"] = json!(4);
    c["threads_per_replica"] = json!(32);
    c["pool_size"] = json!(32);
    c
}

/// `[buyers, checkout (replicas 4, threads 32, pool 32), bouncer, upstream]` with links
/// `buyers→checkout http`, `checkout→bouncer stock_store` and `bouncer→<upstream> upstream`.
pub fn pooled(
    flavor: &str,
    mode: &str,
    pool_size: u32,
    pin_prob: f64,
    upstream: Value,
) -> (Vec<Value>, Vec<(&'static str, &'static str, &'static str)>) {
    let mut bouncer = testdata("flashsale/box-defaults.json")["connection_pooler"].clone();
    bouncer["id"] = json!("bouncer");
    bouncer["kind"] = json!("connection_pooler");
    bouncer["flavor"] = json!(flavor);
    bouncer["mode"] = json!(mode);
    bouncer["pool_size"] = json!(pool_size);
    bouncer["pin_prob"] = json!(pin_prob);
    let up: &'static str = match upstream["id"].as_str() {
        Some("db") => "db",
        other => panic!("pooled() expects upstream id \"db\", got {other:?}"),
    };
    (
        vec![buyers(), wide_checkout(), bouncer, upstream],
        vec![
            ("buyers", "checkout", "http"),
            ("checkout", "bouncer", "stock_store"),
            ("bouncer", up, "upstream"),
        ],
    )
}

/// Counter `id` summed over the run (0 if it never moved).
pub fn counter(r: &Run, id: &str) -> u64 {
    r.counters.get(id).copied().unwrap_or(0)
}

/// `orders_confirmed_total{sku="sku-0"}` over the first ten buckets (the first second at
/// `bucket_ms` 100).
pub fn first_second_confirmed(r: &Run) -> u64 {
    r.buckets
        .iter()
        .take(10)
        .map(|b| {
            b.counters
                .get(r#"orders_confirmed_total{sku="sku-0"}"#)
                .copied()
                .unwrap_or(0)
        })
        .sum()
}

/// Gauge `id` in the newest bucket that has it.
pub fn gauge_last(r: &Run, id: &str) -> Option<f64> {
    r.buckets
        .iter()
        .rev()
        .find_map(|b| b.gauges.get(id).copied())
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

/// `request` for the flow engine, seed 0x2a.
pub fn flow_request(design: Value, scenario: Value, duration_ms: u64) -> RunRequest {
    RunRequest {
        engine: EngineKind::Flow,
        ..request(design, scenario, "000000000000002a", duration_ms)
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

/// Adds a `payment` box `pay` (constant latency, the given failure rate and timeout) and a
/// `checkout -> pay` link to a `tiny()` design.
pub fn with_pay(mut d: Value, latency_ns: u64, fail_prob: f64, timeout_ms: u32) -> Value {
    d["boxes"].as_array_mut().unwrap().push(json!({
        "id": "pay", "kind": "payment", "latency": {"kind": "constant", "ns": latency_ns},
        "fail_prob": fail_prob, "timeout_ms": timeout_ms
    }));
    d["links"].as_array_mut().unwrap().push(json!(
        {"from": "checkout", "to": "pay", "role": "payment_provider"}
    ));
    d
}

/// The payment answers after 100 ms but the checkout gives up at 50 ms, so the capture lands
/// on an order that is already being cancelled.
pub fn late_capture_run() -> Run {
    let d = with_pay(
        tiny(json!({"kind": "conditional_update"}), "read_committed"),
        100_000_000,
        0.0,
        50,
    );
    run(&request(d, scenario(1, 5, 1), "000000000000002a", 60_000))
}

/// One buyer double-clicks (second request +1 ms) on a conditional-update checkout (app 2 ms,
/// no per-user check), so both requests overlap; only idempotency keeps one order.
pub fn double_click_run(idempotency: bool) -> Run {
    let mut d = tiny(json!({"kind": "conditional_update"}), "read_committed");
    set(
        &mut d,
        "/boxes/1/app_time",
        json!({"kind": "constant", "ns": 2_000_000}),
    );
    set(&mut d, "/boxes/1/idempotency", json!(idempotency));
    set(&mut d, "/boxes/1/per_user_limit_check", json!("none"));
    run(&request(
        d,
        double_click_scenario(),
        "000000000000002a",
        60_000,
    ))
}

/// `double_click_run(false)` with `store` as the stock store and the given
/// `per_user_limit_check`.
pub fn double_click_with(store: Value, check: &str) -> Run {
    let mut d = store_design(store);
    set(&mut d, "/boxes/1/idempotency", json!(false));
    set(&mut d, "/boxes/1/per_user_limit_check", json!(check));
    run(&request(
        d,
        double_click_scenario(),
        "000000000000002a",
        60_000,
    ))
}

/// One buyer, stock 10, per_user_limit 1, a double click 1 ms after the first request.
fn double_click_scenario() -> Value {
    let mut s = scenario(1, 10, 1);
    set(
        &mut s,
        "/buyers/retry",
        json!({"max_attempts": 1, "backoff": {"kind": "none"}}),
    );
    set(&mut s, "/buyers/timeout_ms", json!(10000));
    set(&mut s, "/buyers/double_click_prob", json!(1.0));
    set(
        &mut s,
        "/buyers/double_click_delay",
        json!({"kind": "constant", "ns": 1_000_000}),
    );
    set(&mut s, "/skus/0/per_user_limit", json!(1));
    s
}

/// A JSON file under the repo's `testdata/` (path relative to it).
pub fn testdata(rel: &str) -> Value {
    let path = format!("{}/../../../testdata/{rel}", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("{path}: {e}"))
}

/// A preset `Design` from `testdata/flashsale/presets/<name>.json`.
pub fn preset(name: &str) -> Value {
    testdata(&format!("flashsale/presets/{name}.json"))
}

/// A `Scenario` from `testdata/flashsale/scenarios/<name>.json`.
pub fn scenario_file(name: &str) -> Value {
    testdata(&format!("flashsale/scenarios/{name}.json"))
}

/// The run's `sim_summary`, parsed.
pub fn summary(r: &Run) -> FlashSaleSummary {
    serde_json::from_value(r.summary.sim_summary.clone())
        .expect("sim_summary is a FlashSaleSummary")
}

/// The serde `type` tag of witness event `id`.
pub fn kind_name(events: &[DomainEvent], id: u64) -> &'static str {
    let e = events
        .iter()
        .find(|e| e.id == id)
        .unwrap_or_else(|| panic!("no witness event {id}"));
    match e.kind {
        DomainEventKind::Arrive => "arrive",
        DomainEventKind::Read { .. } => "read",
        DomainEventKind::Write { .. } => "write",
        DomainEventKind::LockWait { .. } => "lock_wait",
        DomainEventKind::LockAcquire { .. } => "lock_acquire",
        DomainEventKind::Commit => "commit",
        DomainEventKind::Abort { .. } => "abort",
        DomainEventKind::OrderCreated { .. } => "order_created",
        DomainEventKind::PaymentCaptured => "payment_captured",
        DomainEventKind::PaymentFailed => "payment_failed",
        DomainEventKind::Rejected { .. } => "rejected",
        DomainEventKind::Restored { .. } => "restored",
        DomainEventKind::Reserved { .. } => "reserved",
        DomainEventKind::Published { .. } => "published",
        DomainEventKind::Delivered { .. } => "delivered",
        DomainEventKind::Acked { .. } => "acked",
        DomainEventKind::DeadLettered { .. } => "dead_lettered",
        DomainEventKind::WorkerCrashed => "worker_crashed",
        DomainEventKind::PaymentPending => "payment_pending",
        DomainEventKind::PaymentRefunded => "payment_refunded",
        DomainEventKind::Webhook { .. } => "webhook",
        DomainEventKind::Expired { .. } => "expired",
        DomainEventKind::Reconciled { .. } => "reconciled",
        DomainEventKind::Failover { .. } => "failover",
        DomainEventKind::LockExpired { .. } => "lock_expired",
    }
}
