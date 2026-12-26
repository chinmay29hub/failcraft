use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{RetryPolicy, Role, SkuId};
use crate::Dist;

/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Scenario {
    pub skus: Vec<Sku>,
    pub buyers: BuyersSpec,
    pub payment_window_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sale: Option<SaleSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bots: Option<BotsSpec>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub faults: Vec<Fault>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Fault {
    pub at_ms: u32,
    pub target: Role,
    pub kind: FaultKind,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FaultKind {
    Failover {},
    Latency {
        duration_ms: u32,
        latency_ms: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        jitter_ms: Option<u32>,
    },
    Down {
        duration_ms: u32,
    },
    /// Aerospike AP only: two sides accept writes against their own copy, merged by
    /// last-write-wins on heal.
    Partition {
        duration_ms: u32,
    },
    Pause {
        duration_ms: u32,
    },
    Kill {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
    },
    Restart {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u32>,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SaleSpec {
    pub start_ms: u32,
    pub clock_skew_max_ms: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Refresh {
    pub after_ms: u32,
    pub max: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BotsSpec {
    pub count: u32,
    pub accounts_per_bot: u32,
    pub arrival: Arrival,
    pub attempts_per_account: u32,
    pub gap: Dist,
    pub solve_prob: f64,
    pub adapt: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Sku {
    pub id: SkuId,
    pub stock: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub per_user_limit: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BuyersSpec {
    pub count: u32,
    pub arrival: Arrival,
    pub double_click_prob: f64,
    pub double_click_delay: Dist,
    pub think_time: Dist,
    pub retry: RetryPolicy,
    pub timeout_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refresh: Option<Refresh>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patience_ms: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Arrival {
    Spike {
        window_ms: u32,
    },
    Uniform {
        window_ms: u32,
    },
    Waves {
        count: u32,
        window_ms: u32,
        gap_ms: u32,
    },
}
