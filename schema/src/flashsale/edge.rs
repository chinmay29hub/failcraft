use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::Dist;

use super::design::is_default;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CdnConfig {
    pub edge_time: Dist,
    pub ttl_ms: u32,
    pub stale_ms: u32,
    pub swr: Swr,
    pub collapsing: bool,
    pub cacheable: bool,
    pub hit_for_miss: bool,
    pub origin_time: Dist,
    pub origin_concurrency: u32,
    /// Real software only; the model ignores it.
    #[serde(default, skip_serializing_if = "is_default")]
    pub tech: CdnTech,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CdnTech {
    #[default]
    Varnish,
    NginxCache,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Swr {
    None,
    Naive,
    Async,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BotFilterConfig {
    pub inspect_time: Dist,
    pub detect_prob: f64,
    pub false_positive_prob: f64,
    pub action: FilterAction,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tech: BotFilterTech,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BotFilterTech {
    #[default]
    Crowdsec,
    Modsecurity,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum FilterAction {
    Deny {},
    Challenge { abandon_prob: f64, solve_time: Dist },
    Tarpit { delay_ms: u32 },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RateLimiterConfig {
    pub algorithm: RateAlgorithm,
    pub rate_per_s: u32,
    pub burst: u32,
    pub window_ms: u32,
    pub scope: RateScope,
    pub on_backend_down: BackendDown,
    pub backend_rtt: Dist,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_after_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "is_default")]
    pub tech: RateLimiterTech,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RateLimiterTech {
    #[default]
    NginxEnvoy,
    Apisix,
    Haproxy,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RateAlgorithm {
    TokenBucket,
    LeakyBucket,
    FixedWindow,
    SlidingWindow,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum RateScope {
    Global {},
    PerInstance { instances: u32 },
    PerClient {},
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackendDown {
    FailOpen,
    FailClosed,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WaitingRoomConfig {
    pub mode: RoomMode,
    pub outflow_per_s: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_active: Option<u32>,
    pub session_ms: u32,
    pub poll_ms: u32,
    pub datacenters: u32,
    pub sync_ms: u32,
    pub verify_at_checkout: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RoomMode {
    Fifo,
    Random,
    FairTimestamp,
    ShuffledPrequeue,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LotteryConfig {
    pub entry_window_ms: u32,
    pub tokens: u32,
    pub dedupe: bool,
    pub token_ttl_ms: u32,
    pub notify: Dist,
    pub verify_at_checkout: bool,
}
