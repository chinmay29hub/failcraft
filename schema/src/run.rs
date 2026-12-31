use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{MAX_DURATION_MS, Prediction, ProfileRef, Seed};

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EngineKind {
    Exact,
    Flow,
}

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
pub struct RunOptions {
    pub bucket_ms: u32,
    pub max_events: u64,
    /// Exact engine only: the model keeps handling in-flight work this long after `duration_ms`,
    /// while no client sends start, as a real run drains. 0 (the default) means none.
    #[serde(skip_serializing_if = "is_zero")]
    pub drain_ms: u64,
}

impl Default for RunOptions {
    fn default() -> Self {
        Self {
            bucket_ms: 100,
            max_events: 50_000_000,
            drain_ms: 0,
        }
    }
}

#[allow(clippy::trivially_copy_pass_by_ref)] // serde passes a reference
fn is_zero(v: &u64) -> bool {
    *v == 0
}

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RunRequest {
    pub schema_version: u32,
    pub sim: String,
    pub engine: EngineKind,
    pub seed: Seed,
    #[schemars(range(max = MAX_DURATION_MS))]
    pub duration_ms: u64,
    pub params: serde_json::Value,
    #[serde(default)]
    pub options: RunOptions,
}

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct HistSummary {
    pub count: u64,
    pub p50_ns: u64,
    pub p95_ns: u64,
    pub p99_ns: u64,
    pub max_ns: u64,
}

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct BucketSnapshot {
    pub start_ns: u64,
    pub end_ns: u64,
    pub counters: BTreeMap<String, u64>,
    pub gauges: BTreeMap<String, f64>,
    pub histograms: BTreeMap<String, HistSummary>,
}

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct RunSummary {
    pub engine_version: String,
    pub sim: String,
    pub seed: Seed,
    pub end_time_ns: u64,
    pub events_processed: u64,
    pub truncated: bool,
    /// 16-char lowercase hex fingerprint of the event trace (time and trace key of every event).
    pub result_hash: String,
    /// 16-char lowercase hex fingerprint of the output: FNV-1a over the JSON of every emitted
    /// `BucketSnapshot` in order, then over the other summary fields (sorted keys, no hashes).
    pub output_hash: String,
    pub sim_summary: serde_json::Value,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct EngineInfo {
    pub engine_version: String,
    pub schema_version: u32,
    /// Worker message protocol version (`PROTOCOL_VERSION`).
    pub protocol_version: u32,
    pub sims: Vec<String>,
}

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunUpdate {
    Progress {
        now_ns: u64,
        events_processed: u64,
    },
    Metrics {
        buckets: Vec<BucketSnapshot>,
    },
    Done {
        summary: RunSummary,
    },
    Error {
        message: String,
    },
    Prediction {
        profile: ProfileRef,
        predictions: Vec<Prediction>,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_update_is_tagged() {
        let u = RunUpdate::Progress {
            now_ns: 5,
            events_processed: 2,
        };
        assert_eq!(
            serde_json::to_value(&u).unwrap(),
            serde_json::json!({"type":"progress","now_ns":5,"events_processed":2})
        );
    }

    #[test]
    fn prediction_update_round_trips() {
        let u = RunUpdate::Prediction {
            profile: crate::ProfileRef {
                id: "sample".into(),
                name: "Local sample".into(),
                source: crate::ProfileSource::Calibrated,
                created: "2026-12-01T00:00:00Z".into(),
            },
            predictions: vec![crate::Prediction {
                engine: EngineKind::Flow,
                engine_version: "test".into(),
                result_hash: "0000000000000003".into(),
                metrics: vec![crate::MetricAccuracy {
                    metric: "ok".into(),
                    predicted: 90.0,
                    measured: 100.0,
                    accuracy: 0.9,
                }],
            }],
        };
        let raw = serde_json::to_value(&u).unwrap();
        assert_eq!(raw["type"], "prediction");
        assert_eq!(raw["profile"]["source"], "calibrated");
        assert_eq!(serde_json::from_value::<RunUpdate>(raw).unwrap(), u);
    }

    #[test]
    fn run_options_default_when_missing() {
        let r: RunRequest = serde_json::from_value(serde_json::json!({
            "schema_version":1,"sim":"toy.single-queue","engine":"exact",
            "seed":"000000000000002a","duration_ms":1000,"params":{}}))
        .unwrap();
        assert_eq!(
            r.options,
            RunOptions {
                bucket_ms: 100,
                max_events: 50_000_000,
                drain_ms: 0,
            }
        );
    }

    /// A zero drain is left out, so requests (and their hashes) without one are unchanged.
    #[test]
    fn zero_drain_is_not_serialized() {
        let json = serde_json::to_value(RunOptions::default()).unwrap();
        assert!(json.get("drain_ms").is_none());
        let with = RunOptions {
            drain_ms: 5,
            ..RunOptions::default()
        };
        assert_eq!(serde_json::to_value(with).unwrap()["drain_ms"], 5);
    }
    #[test]
    fn inputs_reject_unknown_fields() {
        let err = |v: serde_json::Value| serde_json::from_value::<RunRequest>(v).unwrap_err();
        let base = serde_json::json!({
            "schema_version":1,"sim":"toy.single-queue","engine":"exact",
            "seed":"000000000000002a","duration_ms":1000,"params":{}});
        let mut v = base.clone();
        v["durationMs"] = 5.into();
        assert!(err(v).to_string().contains("unknown field `durationMs`"));
        let mut v = base;
        v["options"] = serde_json::json!({"bucket_ms": 10, "max_event": 5});
        assert!(err(v).to_string().contains("unknown field `max_event`"));
    }
    #[test]
    fn duration_schema_has_js_safe_maximum() {
        let v = serde_json::to_value(schemars::schema_for!(RunRequest)).unwrap();
        assert_eq!(v["properties"]["duration_ms"]["maximum"], MAX_DURATION_MS);
        assert_eq!(MAX_DURATION_MS, 9_007_199_254);
    }
}
