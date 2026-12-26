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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub k8s: Option<K8sSummary>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct K8sSummary {
    pub deployments: Vec<DeploymentOutcome>,
    pub scale_events: Vec<ScaleEvent>,
    pub pod_events: Vec<PodEvent>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct DeploymentOutcome {
    pub id: BoxId,
    pub pods_created: u64,
    pub restarts: u64,
    pub min_ready: u32,
    pub max_ready: u32,
    pub final_ready: u32,
    pub rollout_done_ns: Option<u64>,
    pub min_ready_during_rollout: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct ScaleEvent {
    pub t_ns: u64,
    #[serde(rename = "box")]
    pub box_id: BoxId,
    pub from: u32,
    pub to: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct PodEvent {
    pub t_ns: u64,
    #[serde(rename = "box")]
    pub box_id: BoxId,
    pub pod: u32,
    pub kind: PodEventKind,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PodEventKind {
    Created,
    Ready,
    NotReady,
    Restarted,
    Killed,
    Terminating,
    Deleted,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
pub struct Check {
    pub id: CheckId,
    pub status: CheckStatus,
    pub value: f64,
    pub witnesses: Vec<Vec<u64>>,
    /// Set on real-mode and flow-engine estimates; exact model output never carries it.
    #[serde(default, skip_serializing_if = "is_false")]
    pub estimate: bool,
    /// Set on flow-engine estimates only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncertainty: Option<Uncertainty>,
}

/// 90% interval of an estimated check value (flow engine).
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
pub struct Uncertainty {
    pub lo: f64,
    pub hi: f64,
}

fn is_false(b: &bool) -> bool {
    !*b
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache_value: Option<i64>,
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
    Reserved { sku: SkuId, value: i64 },
    Published { message: u32 },
    Delivered { message: u32 },
    Acked { message: u32 },
    DeadLettered { message: u32 },
    WorkerCrashed,
    PaymentPending,
    PaymentRefunded,
    Webhook { status: PaymentEvent },
    Expired { order: u32 },
    Reconciled { sku: SkuId, value: i64 },
    Failover { lost: u32 },
    LockExpired { sku: SkuId },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PaymentEvent {
    Captured,
    Declined,
    Refunded,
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
    Deadlock,
    Throttled,
    CasTimeout,
    HotRowProtection,
    Fencing,
    ConnectionReset,
    Unavailable,
    ConnectionLost,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RejectReason {
    SoldOut,
    LimitExceeded,
    Error,
    ClientTimeout,
    Throttled,
    Blocked,
    NotSelected,
    NotStarted,
    Abandoned,
}
