//! Calibration profiles shared by the CLI and workspace.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{Dist, Environment, HistSummary};

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Profile {
    pub schema_version: u32,
    pub sim: String,
    pub id: String,
    pub name: String,
    pub source: ProfileSource,
    /// RFC 3339 timestamp.
    pub created: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<Environment>,
    pub components: Vec<ComponentProfile>,
    /// Network round trip of one HTTP hop, in ns; absent (profiles saved before it) is 1 ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 1_000_000_000))]
    pub http_hop_ns: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub measurements: Vec<Measurement>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProfileSource {
    Published,
    Calibrated,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ComponentProfile {
    Postgres(PostgresProfile),
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PostgresProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stmt_time: Option<Dist>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit_time: Option<Dist>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cpu_cores_cap: Option<u32>,
    pub method: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<Source>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub title: String,
    pub url: String,
}

/// One component benchmark result, matching the CLI's calibration output.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Measurement {
    pub component: String,
    pub metric: String,
    pub concurrency: u32,
    pub latency: HistSummary,
    pub ops_per_sec: f64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const PUBLISHED: &str = include_str!("../../testdata/flashsale/profiles/published.json");
    const APPLY_VECTORS: &str = include_str!("../../testdata/calibration/apply-profile.json");

    #[test]
    fn published_profile_fixture_parses() {
        let raw: Value = serde_json::from_str(PUBLISHED).unwrap();
        let p: Profile = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(p.id, "published");
        assert_eq!(p.sim, "flashsale");
        assert_eq!(p.source, ProfileSource::Published);
        let [ComponentProfile::Postgres(pg)] = p.components.as_slice() else {
            panic!("expected one Postgres component")
        };
        assert_eq!(pg.stmt_time, Some(Dist::Exponential { mean_ns: 300_000 }));
        assert_eq!(
            pg.commit_time,
            Some(Dist::Exponential { mean_ns: 1_000_000 })
        );
        assert_eq!(pg.cpu_cores_cap, None);
        assert_eq!(pg.sources.len(), 5);
        assert_eq!(p.http_hop_ns, Some(1_000_000));
        assert_eq!(serde_json::to_value(&p).unwrap(), raw);
    }

    #[test]
    fn profile_rejects_unknown_fields() {
        let base: Value = serde_json::from_str(PUBLISHED).unwrap();
        let mut extra = base.clone();
        extra["extra"] = 1.into();
        let err = serde_json::from_value::<Profile>(extra).unwrap_err();
        assert!(err.to_string().contains("unknown field `extra`"), "{err}");

        let mut misspelled = base;
        misspelled["components"][0]["stmt_tme"] = json!({"kind":"constant","ns":1});
        let err = serde_json::from_value::<Profile>(misspelled).unwrap_err();
        assert!(
            err.to_string().contains("unknown field `stmt_tme`"),
            "{err}"
        );
    }

    #[test]
    fn measurement_matches_p6b_json() {
        let raw = json!({
            "component": "postgres", "metric": "lock_hold_ns", "concurrency": 1,
            "latency": {"count":2,"p50_ns":100,"p95_ns":150,"p99_ns":200,"max_ns":200},
            "ops_per_sec": 812.5
        });
        let measured: Measurement = serde_json::from_value(raw.clone()).unwrap();
        assert_eq!(measured.latency.p99_ns, 200);
        assert_eq!(serde_json::to_value(measured).unwrap(), raw);
    }

    #[test]
    fn inline_go_profiles_match_the_rust_contract() {
        let vectors: Value = serde_json::from_str(APPLY_VECTORS).unwrap();
        let mut inline = 0;
        for case in vectors["cases"].as_array().unwrap() {
            let raw = &case["profile"];
            if raw.is_object() {
                inline += 1;
                let p: Profile = serde_json::from_value(raw.clone())
                    .unwrap_or_else(|err| panic!("{}: {err}", case["name"]));
                assert_eq!(serde_json::to_value(p).unwrap(), *raw);
            }
        }
        assert!(inline > 0);
    }
}
