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
