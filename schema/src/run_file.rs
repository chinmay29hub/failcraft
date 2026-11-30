//! The run file (spec §8.5): one finished run on disk, from the model or a real-mode run.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{BucketSnapshot, HistSummary, RunRequest, RunSummary};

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
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq, Eq)]
pub struct AppliedFault {
    pub at_ns: u64,
    pub role: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
