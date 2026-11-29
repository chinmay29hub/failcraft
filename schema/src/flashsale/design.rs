use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::BoxId;
use crate::Dist;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub boxes: Vec<BoxSpec>,
    pub links: Vec<Link>,
}

// serde cannot combine `deny_unknown_fields` with `flatten`; unknown fields are
// rejected by `BoxConfig` and its structs instead.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct BoxSpec {
    pub id: BoxId,
    #[serde(flatten)]
    pub config: BoxConfig,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum BoxConfig {
    Buyers {},
    LoadBalancer { algorithm: LbAlgorithm },
    Checkout(CheckoutConfig),
    Postgres(PostgresConfig),
    Payment(PaymentConfig),
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LbAlgorithm {
    RoundRobin,
    LeastConn,
    P2c,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CheckoutConfig {
    pub replicas: u32,
    pub threads_per_replica: u32,
    pub pool_size: u32,
    pub app_time: Dist,
    pub idempotency: bool,
    pub per_user_limit_check: PerUserLimitCheck,
    pub db_timeout_ms: u32,
    pub retry: RetryPolicy,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PerUserLimitCheck {
    None,
    Naive,
    UniqueConstraint,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PostgresConfig {
    pub isolation: Isolation,
    pub max_connections: u32,
    pub cpu_cores: u32,
    pub stmt_time: Dist,
    pub commit_time: Dist,
    pub strategy: StockStrategy,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Isolation {
    ReadCommitted,
    RepeatableRead,
    Serializable,
}

// Field-less variants are `{}` structs: serde ignores `deny_unknown_fields` on unit variants
// of internally tagged enums (ruling P2a-26). Wire JSON is unchanged.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum StockStrategy {
    NaiveRmw {},
    SelectForUpdate {},
    Optimistic { max_retries: u32 },
    ConditionalUpdate {},
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaymentConfig {
    pub latency: Dist,
    pub fail_prob: f64,
    pub timeout_ms: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Link {
    pub from: BoxId,
    pub to: BoxId,
    pub role: Role,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Http,
    StockStore,
    PaymentProvider,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RetryPolicy {
    pub max_attempts: u32,
    pub backoff: Backoff,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Backoff {
    None {},
    Fixed { ms: u32 },
    Exponential { base_ms: u32, cap_ms: u32 },
    FullJitter { base_ms: u32, cap_ms: u32 },
}
