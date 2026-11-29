use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::{BoxId, SkuId};
use crate::HistSummary;

/// Output types are lenient (no `deny_unknown_fields`).
/// u64 JSON fields must stay <= 2^53-1 (JavaScript number precision).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct FlashSaleSummary {
    pub checks: Vec<Check>,
    pub witness_events: Vec<DomainEvent>,
    pub skus: Vec<SkuOutcome>,
    pub latency: HistSummary,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct Check {
    pub id: CheckId,
    pub status: CheckStatus,
    pub value: f64,
    pub witnesses: Vec<Vec<u64>>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckId {
    Oversold,
    Undersold,
    DuplicateOrders,
    PerUserLimit,
    PaymentOrderMatch,
    Fairness,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CheckStatus {
    Pass,
    Fail,
    Warn,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct SkuOutcome {
    pub id: SkuId,
    pub initial: u64,
    pub confirmed: u64,
    pub true_remaining: i64,
    pub row_value: i64,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct DomainEvent {
    pub id: u64,
    pub t_ns: u64,
    #[serde(rename = "box")]
    pub box_id: BoxId,
    pub buyer: u32,
    pub attempt: u32,
    pub kind: DomainEventKind,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DomainEventKind {
    Arrive,
    Read { sku: SkuId, value: i64 },
    Write { sku: SkuId, value: i64 },
    LockWait { sku: SkuId },
    LockAcquire { sku: SkuId },
    Commit,
    Abort { reason: AbortReason },
    OrderCreated { order: u32 },
    PaymentCaptured,
    PaymentFailed,
    Rejected { reason: RejectReason },
    Restored { sku: SkuId, value: i64 },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AbortReason {
    SerializationFailure,
    Timeout,
    TooManyClients,
    UniqueViolation,
    OptimisticConflict,
    PaymentTimeout,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    SoldOut,
    LimitExceeded,
    Error,
    ClientTimeout,
}
