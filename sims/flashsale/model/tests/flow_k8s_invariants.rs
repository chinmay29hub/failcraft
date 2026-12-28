//! Flow output on the Kubernetes presets 11-17 must be conserved and finite, and publish pod gauges.

mod common;

use common::{k8s_preset_request, run, run_flow};
use failcraft_schema::EngineKind;

const K8S_PRESETS: [&str; 7] = [
    "11-k8s-hpa-spike",
    "12-k8s-rolling-headroom",
    "13-k8s-sidecar-limit",
    "14-k8s-replica-connections",
    "15-k8s-deploy-smaller",
    "16-k8s-liveness-db",
    "17-k8s-retry-amplification",
];

fn outcome(counters: &std::collections::BTreeMap<String, u64>, o: &str) -> u64 {
    counters
        .get(&format!(r#"requests_total{{box="buyers",outcome="{o}"}}"#))
        .copied()
        .unwrap_or(0)
}

#[test]
fn flow_conserves_and_stays_finite_on_every_k8s_preset() {
    for stem in K8S_PRESETS {
        let mut req = k8s_preset_request(stem);
        let buyers = req.params["scenario"]["buyers"]["count"].as_u64().unwrap();
        let attempts = req.params["scenario"]["buyers"]["retry"]["max_attempts"]
            .as_u64()
            .unwrap_or(1);
        let exact = run(&req);
        req.engine = EngineKind::Flow;
        let flow = run_flow(&req);

        let ok = outcome(&flow.counters, "ok");
        let all: u64 = ["ok", "error", "timeout"]
            .iter()
            .map(|o| outcome(&flow.counters, o))
            .sum();
        assert!(ok <= buyers, "{stem}: {ok} ok > {buyers} buyers");
        assert!(
            all <= buyers * attempts,
            "{stem}: {all} outcomes for {buyers} buyers x {attempts}"
        );
        let exact_ok = outcome(&exact.counters, "ok");
        assert!(
            ok.abs_diff(exact_ok) * 5 <= buyers,
            "{stem}: flow ok {ok} vs exact ok {exact_ok}"
        );

        let mut pods_seen = false;
        for b in &flow.buckets {
            for (id, v) in &b.gauges {
                assert!(v.is_finite() && *v >= 0.0, "{stem}: gauge {id} = {v}");
            }
            for (id, h) in &b.histograms {
                assert!(
                    h.p50_ns <= h.p99_ns && h.p99_ns <= h.max_ns,
                    "{stem}: {id} {h:?}"
                );
            }
            let ready = b.gauges.get(r#"pods{box="dep",state="ready"}"#);
            pods_seen |= ready.is_some_and(|r| *r >= 1.0);
            assert!(
                b.gauges.contains_key(r#"pods_desired{box="dep"}"#),
                "{stem}: pods_desired missing"
            );
        }
        assert!(pods_seen, "{stem}: no ready pods published");
        if stem == "16-k8s-liveness-db" {
            assert!(flow.counters[r#"restarts_total{box="dep"}"#] > 0);
        }
    }
}
