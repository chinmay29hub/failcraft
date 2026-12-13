mod common;

use common::{Run, k8s, k8s_preset_request, pod_events, run, set_box, testdata};
use serde_json::{Value, json};

const K8S_PRESETS: &[&str] = &[
    "11-k8s-hpa-spike",
    "12-k8s-rolling-headroom",
    "13-k8s-sidecar-limit",
    "14-k8s-replica-connections",
    "15-k8s-deploy-smaller",
    "16-k8s-liveness-db",
    "17-k8s-retry-amplification",
];

fn go(stem: &str, patch: &[(&str, &str, Value)]) -> Run {
    let mut req = k8s_preset_request(stem);
    for (id, ptr, v) in patch {
        set_box(&mut req.params["design"], id, ptr, v.clone());
    }
    run(&req)
}

fn bad(r: &Run, from_ns: u64, to_ns: u64) -> u64 {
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

#[test]
fn hpa_lags_a_spike_overprovisioning_does_not() {
    let hpa = go("11-k8s-hpa-spike", &[]);
    let fixed = go(
        "11-k8s-hpa-spike",
        &[
            ("checkout", "/replicas", json!(40)),
            ("hpa", "/min_replicas", json!(40)),
        ],
    );
    assert_eq!(k8s(&hpa).scale_events[0].t_ns, 15_000_000_000);
    assert!(bad(&hpa, 0, 60_000_000_000) > 10 * bad(&fixed, 0, 60_000_000_000).max(1));
}

#[test]
fn rolling_update_at_high_utilisation_hurts() {
    let hot = go("12-k8s-rolling-headroom", &[]);
    let cool = go(
        "12-k8s-rolling-headroom",
        &[("checkout", "/replicas", json!(8))],
    );
    assert!(bad(&hot, 30_000_000_000, 60_000_000_000) > bad(&hot, 0, 30_000_000_000));
    assert_eq!(bad(&cool, 30_000_000_000, 60_000_000_000), 0);
}

#[test]
fn sidecar_limit_starves_while_cpu_hpa_stays_put() {
    let tight = go("13-k8s-sidecar-limit", &[]);
    let roomy = go(
        "13-k8s-sidecar-limit",
        &[("mesh", "/sidecar/max_concurrency", json!(16))],
    );
    assert!(
        tight.counters[r#"mesh_overflow_total{box="mesh"}"#] > 0
            && k8s(&tight).scale_events.is_empty()
    );
    assert_eq!(
        roomy
            .counters
            .get(r#"mesh_overflow_total{box="mesh"}"#)
            .copied()
            .unwrap_or(0),
        0
    );
    assert!(tight.counters[r#"retries_total{box="buyers"}"#] > 0);
}

#[test]
fn sixty_replicas_exhaust_db_connections() {
    let many = go("14-k8s-replica-connections", &[]);
    let few = go(
        "14-k8s-replica-connections",
        &[("hpa", "/min_replicas", json!(6))],
    );
    let tmc = |r: &Run| r.engine.model().outcome_counts().too_many_clients;
    assert!(tmc(&many) > 0);
    assert_eq!(tmc(&few), 0);
}

#[test]
fn deploy_smaller_than_scaled_old_version() {
    assert_eq!(
        k8s(&go("15-k8s-deploy-smaller", &[])).deployments[0].min_ready_during_rollout,
        Some(3)
    );
    let r = go("15-k8s-deploy-smaller", &[]);
    assert!(bad(&r, 30_000_000_000, 60_000_000_000) > bad(&r, 0, 30_000_000_000));
}

#[test]
fn db_liveness_restart_storm_vs_process_check() {
    let storm = go("16-k8s-liveness-db", &[]);
    let calm = go(
        "16-k8s-liveness-db",
        &[("probes", "/liveness/check", json!("process"))],
    );
    let t: Vec<u64> = pod_events(&storm, "restarted")
        .iter()
        .map(|e| e.0)
        .collect();
    assert!(t.len() >= 6 && t[..6].iter().all(|&x| x == t[0]));
    assert_eq!(k8s(&calm).deployments[0].restarts, 0);
}

#[test]
fn retries_amplify_server_load() {
    let on = go("17-k8s-retry-amplification", &[]);
    let off = go(
        "17-k8s-retry-amplification",
        &[
            ("gw", "/retry/retries", json!(0)),
            ("mesh", "/retry/retries", json!(0)),
        ],
    );
    let load = |r: &Run| r.engine.model().replica_requests().iter().sum::<u64>();
    assert!(load(&on) > 2 * load(&off));
}

#[test]
fn golden_requests_match_k8s_preset_files() {
    let golden = testdata("goldens/flashsale-k8s.json");
    let cases = golden["cases"].as_array().unwrap();
    assert_eq!(cases.len(), K8S_PRESETS.len());
    for (case, stem) in cases.iter().zip(K8S_PRESETS) {
        assert_eq!(
            case["name"].as_str(),
            Some(format!("preset-{stem}-seed42").as_str())
        );
        let expected = serde_json::to_value(k8s_preset_request(stem)).unwrap();
        assert_eq!(case["request"], expected, "{stem}");
    }
}

#[test]
#[ignore]
fn write_k8s_golden_skeleton() {
    let cases: Vec<Value> = K8S_PRESETS
        .iter()
        .map(|stem| {
            json!({
                "name": format!("preset-{stem}-seed42"),
                "request": serde_json::to_value(k8s_preset_request(stem)).unwrap(),
            })
        })
        .collect();
    let mut out = serde_json::to_string_pretty(&json!({ "cases": cases })).unwrap();
    out.push('\n');
    let path = format!(
        "{}/../../../testdata/goldens/flashsale-k8s.json",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::write(path, out).unwrap();
}
