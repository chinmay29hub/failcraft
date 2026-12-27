//! The run file (spec §8.5): one finished run on disk, from the model or a real-mode run.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{BucketSnapshot, EngineKind, HistSummary, ProfileSource, RunRequest, RunSummary};

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct RunFile {
    pub schema_version: u32,
    pub mode: RunMode,
    pub request: RunRequest,
    pub summary: RunSummary,
    pub buckets: Vec<BucketSnapshot>,
    /// Real runs only: what the run ran on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environment: Option<Environment>,
    /// Real runs only: what the traffic generator did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ledger_summary: Option<LedgerSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<ProfileRef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub predictions: Vec<Prediction>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct ProfileRef {
    pub id: String,
    pub name: String,
    pub source: ProfileSource,
    pub created: String,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct Prediction {
    pub engine: EngineKind,
    pub engine_version: String,
    pub result_hash: String,
    pub metrics: Vec<MetricAccuracy>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct MetricAccuracy {
    pub metric: String,
    pub predicted: f64,
    pub measured: f64,
    pub accuracy: f64,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunMode {
    Exact,
    Flow,
    Real,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct Environment {
    pub target: String,
    pub cli_version: String,
    pub docker_version: String,
    pub compose_version: String,
    pub docker_os: String,
    pub docker_arch: String,
    pub docker_cpus: u32,
    pub docker_mem_bytes: u64,
    pub host_os: String,
    pub host_arch: String,
    /// Image name to the digest it ran.
    pub images: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_postgres: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kubernetes: Option<KubeEnvironment>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct KubeEnvironment {
    pub kind_version: String,
    pub node_image: String,
    pub server_version: String,
    pub nodes: u32,
    pub profile: String,
    pub addons: BTreeMap<String, String>,
}

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct LedgerSummary {
    pub planned: u64,
    pub sent: u64,
    pub skipped_after_end: u64,
    pub outcomes: BTreeMap<String, u64>,
    /// Worst gap between a request's intended and actual send time.
    pub max_lag_ns: u64,
    pub latency: HistSummary,
    pub faults: Vec<AppliedFault>,
    #[serde(default)]
    pub unsettled_payments: u64,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct AppliedFault {
    pub at_ns: u64,
    pub role: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn legacy_run() -> serde_json::Value {
        json!({
            "schema_version": 1,
            "mode": "real",
            "request": {
                "schema_version": 1, "sim": "flashsale", "engine": "exact",
                "seed": "000000000000002a", "duration_ms": 1000, "params": {},
                "options": {"bucket_ms": 100, "max_events": 50000000}
            },
            "summary": {
                "engine_version": "test", "sim": "flashsale", "seed": "000000000000002a",
                "end_time_ns": 1000000000, "events_processed": 1, "truncated": false,
                "result_hash": "0000000000000001", "output_hash": "0000000000000002",
                "sim_summary": {}
            },
            "buckets": []
        })
    }

    #[test]
    fn run_file_without_calibration_fields_round_trips() {
        let raw = legacy_run();
        let run: RunFile = serde_json::from_value(raw.clone()).unwrap();
        assert!(run.profile.is_none());
        assert!(run.predictions.is_empty());
        assert_eq!(serde_json::to_value(run).unwrap(), raw);
    }

    #[test]
    fn run_file_carries_predictions() {
        let mut raw = legacy_run();
        raw["profile"] = json!({
            "id": "published", "name": "Published defaults", "source": "published",
            "created": "2026-11-29T00:00:00Z"
        });
        raw["predictions"] = json!([{
            "engine": "exact", "engine_version": "test", "result_hash": "0000000000000003",
            "metrics": [{"metric": "ok", "predicted": 90.0, "measured": 100.0, "accuracy": 0.9}]
        }]);
        let run: RunFile = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(
            run.profile.as_ref().unwrap().source,
            crate::ProfileSource::Published
        );
        assert_eq!(run.predictions[0].engine, crate::EngineKind::Exact);
        assert_eq!(run.predictions[0].metrics[0].accuracy, 0.9);
        assert_eq!(serde_json::to_value(run).unwrap(), raw);
    }

    #[test]
    fn run_file_new_fields_and_environment_kubernetes_are_optional() {
        let env_json = json!({
            "target": "docker",
            "cli_version": "0.1.0",
            "docker_version": "29.8.2",
            "compose_version": "2.0.0",
            "docker_os": "linux",
            "docker_arch": "arm64",
            "docker_cpus": 4,
            "docker_mem_bytes": 1024,
            "host_os": "darwin",
            "host_arch": "arm64",
            "images": {}
        });
        let env: Environment = serde_json::from_value(env_json).unwrap();
        assert_eq!(env.own_postgres, None);
        assert_eq!(env.kubernetes, None);
        let out = serde_json::to_value(&env).unwrap();
        assert!(out.get("own_postgres").is_none());
        assert!(out.get("kubernetes").is_none());

        let ledger_json = json!({
            "planned": 10,
            "sent": 10,
            "skipped_after_end": 0,
            "outcomes": {},
            "max_lag_ns": 0,
            "latency": {"count": 0, "p50_ns": 0, "p95_ns": 0, "p99_ns": 0, "max_ns": 0},
            "faults": []
        });
        let ls: LedgerSummary = serde_json::from_value(ledger_json).unwrap();
        assert_eq!(ls.unsettled_payments, 0);
        assert_eq!(serde_json::to_value(&ls).unwrap()["unsettled_payments"], 0);

        let full_env = Environment {
            own_postgres: Some("17.2".into()),
            kubernetes: Some(KubeEnvironment {
                kind_version: "0.33.0".into(),
                node_image: "kindest/node:v1.32.0".into(),
                server_version: "v1.32.0".into(),
                nodes: 3,
                profile: "standard".into(),
                addons: BTreeMap::from([("ingress-nginx".into(), "4.12.0".into())]),
            }),
            ..env
        };
        let v = serde_json::to_value(&full_env).unwrap();
        assert_eq!(v["own_postgres"], "17.2");
        assert_eq!(v["kubernetes"]["nodes"], 3);
        let rt: Environment = serde_json::from_value(v).unwrap();
        assert_eq!(rt, full_env);
    }
}
