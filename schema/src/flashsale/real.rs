//! Real-mode buyer schedule: the CLI <-> WASI contract (ruling P6a-18). Not exported to JSON
//! Schema or TypeScript; strict decoding on both sides guards it.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use crate::{BucketSnapshot, RunRequest};

/// One buyer's first request and behaviour, from the engine's design-independent draws.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BuyerPlan {
    pub buyer: u32,
    /// Human's 0-based position by `(send_ns, buyer)`, or `u32::MAX` for a bot account.
    pub rank: u32,
    /// The SKU bought (the first one).
    pub sku: String,
    pub arrive_ns: u64,
    /// `arrive_ns` + the think-time draw.
    pub send_ns: u64,
    /// Idempotency key, `b{buyer}-i0`.
    pub key: String,
    /// `send_ns` + the delay, when the buyer double-clicks before the run ends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub double_click_ns: Option<u64>,
    /// `max_attempts - 1` waits before client retries.
    pub retry_backoff_ns: Vec<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub bot_score: u8,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patience_ns: Option<u64>,
}

fn is_zero(n: &u8) -> bool {
    *n == 0
}

/// Every buyer the run sends, sorted by `(send_ns, buyer)`.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BuyerSchedule {
    /// `buyers.timeout_ms` in ns: the client request timeout.
    pub timeout_ns: u64,
    pub plans: Vec<BuyerPlan>,
}

/// What the CLI hands the WASI engine after a real run: the request, the traffic ledger and
/// the database and payment records. Internal contract, never exported to JSON Schema.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RealRunInput {
    pub request: RunRequest,
    pub duration_ns: u64,
    pub buckets: Vec<BucketSnapshot>,
    pub ledger: Vec<LedgerEntry>,
    pub db: DbSnapshot,
    pub payments: Vec<PaymentRecord>,
}

/// One request the traffic generator sent.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LedgerEntry {
    pub req: u64,
    pub buyer: u32,
    pub attempt: u32,
    pub kind: RequestKind,
    /// Idempotency key.
    pub key: String,
    pub intended_ns: u64,
    pub sent_ns: u64,
    pub done_ns: u64,
    pub outcome: Outcome,
    pub status: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RequestKind {
    First,
    DoubleClick,
    Retry,
    Poll,
}

/// Declaration order is hashed into `result_hash`: append only.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Ok,
    SoldOut,
    LimitExceeded,
    PaymentFailed,
    Error,
    Timeout,
    Pending,
    Queued,
    Entered,
    NotDrawn,
    Blocked,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DbSnapshot {
    pub skus: Vec<SkuRow>,
    pub orders: Vec<OrderRow>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct SkuRow {
    pub id: String,
    pub stock_initial: u64,
    pub stock: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cache: Option<i64>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OrderRow {
    pub id: u64,
    pub req: u64,
    pub attempt: u32,
    pub buyer: u32,
    pub sku: String,
    pub qty: u32,
    pub key: String,
    pub status: OrderStatus,
    /// Stock the checkout read, when its strategy reads before writing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_stock: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrote_stock: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_ns: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrote_ns: Option<u64>,
    pub created_ns: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirmed_ns: Option<u64>,
    /// Payment id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub payment: Option<String>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OrderStatus {
    Pending,
    Confirmed,
    Cancelled,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaymentRecord {
    pub id: String,
    pub order: u64,
    pub buyer: u32,
    pub key: String,
    pub status: PaymentStatus,
    pub created_ns: u64,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PaymentStatus {
    Captured,
    Declined,
    Failed,
    Pending,
    Authorized,
    Voided,
    Refunded,
}
