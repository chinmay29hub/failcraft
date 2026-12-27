//! Analytic cross-check of the lock model.

mod common;

use common::{request, run, scenario, set, tiny};
use serde_json::{Value, json};

/// Mean of a `Dist` JSON value, in ns.
fn mean_ns(d: &Value) -> f64 {
    let f = |k: &str| d[k].as_f64().unwrap();
    match d["kind"].as_str().unwrap() {
        "constant" => f("ns"),
        "uniform" => (f("min_ns") + f("max_ns")) / 2.0,
        "exponential" => f("mean_ns"),
        "log_normal" => f("median_ns") * libm::exp(f("sigma") * f("sigma") / 2.0),
        k => panic!("unknown dist {k}"),
    }
}

/// select_for_update, one hot row, saturating load: commit rate ≈ 1 / E[lock hold],
/// E[hold] = E[stmt] (SELECT FOR UPDATE) + E[app] + E[stmt] (UPDATE) + E[stmt] (INSERT) + E[commit].
#[test]
fn select_for_update_commit_rate_matches_lock_hold() {
    let (stmt, app, commit) = (
        json!({"kind":"exponential","mean_ns":500_000}),
        json!({"kind":"exponential","mean_ns":2_000_000}),
        json!({"kind":"exponential","mean_ns":1_000_000}),
    );
    let mut d = tiny(json!({"kind":"select_for_update"}), "read_committed");
    set(&mut d, "/boxes/1/replicas", json!(2));
    set(&mut d, "/boxes/1/threads_per_replica", json!(8));
    set(&mut d, "/boxes/1/pool_size", json!(10));
    set(&mut d, "/boxes/1/app_time", app.clone());
    set(&mut d, "/boxes/1/db_timeout_ms", json!(600_000));
    set(&mut d, "/boxes/2/stmt_time", stmt.clone());
    set(&mut d, "/boxes/2/commit_time", commit.clone());
    let mut s = scenario(3000, 1_000_000, 1);
    set(&mut s, "/buyers/timeout_ms", json!(600_000));
    let r = run(&request(d, s, "000000000000002a", 600_000));
    let per_bucket: Vec<u64> = r
        .buckets
        .iter()
        .map(|b| {
            b.counters
                .get(r#"orders_confirmed_total{sku="sku-0"}"#)
                .copied()
                .unwrap_or(0)
        })
        .collect();
    let last = per_bucket.iter().rposition(|&n| n > 0).unwrap();
    let interior = &per_bucket[1..last]; // drop the first and the last (partial) bucket
    let rate = interior.iter().sum::<u64>() as f64 / (interior.len() as f64 * 0.1);
    let hold_ns = 3.0 * mean_ns(&stmt) + mean_ns(&app) + mean_ns(&commit);
    let expected = 1e9 / hold_ns; // 222.2 commits/s
    assert!(
        (rate - expected).abs() / expected <= 0.10,
        "rate {rate:.1}/s vs {expected:.1}/s"
    );
}
