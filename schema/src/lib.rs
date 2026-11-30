//! Wire and file contracts shared by the engine, wasm bindings and web UI.

mod design_file;
mod dist;
pub mod flashsale;
mod run;
mod run_file;
mod seed;
mod toy;

pub use design_file::{DesignFile, LayoutPoint};
pub use dist::Dist;
pub use flashsale::{
    AbortReason, Arrival, Backoff, BoxConfig, BoxId, BoxSpec, Broker, BuyerPlan, BuyerSchedule,
    BuyersSpec, CacheKvConfig, Capture, Check, CheckId, CheckStatus, CheckoutConfig,
    ConnectionPoolerConfig, DbSnapshot, Design, DistributedSqlConfig, DomainEvent, DomainEventKind,
    DsqlFlavor, Fault, FaultKind, FlashSaleParams, FlashSaleSummary, GcPause, Ident, Isolation,
    KafkaConsumer, KvFlavor, LbAlgorithm, LedgerEntry, Link, LockScope, MysqlConfig, NosqlConfig,
    NosqlFlavor, OffsetCommit, OnEmpty, OrderRow, OrderStatus, OutboxMode, OutboxRelayConfig,
    Outcome, PartitionKey, PaymentConfig, PaymentEvent, PaymentRecord, PaymentStatus, PendingMode,
    PerUserLimitCheck, PoolMode, PoolerFlavor, PostgresConfig, QueueStreamConfig, RealRunInput,
    Rebalance, ReconcilerConfig, RejectReason, Replication, RequestKind, ReservationExpiryConfig,
    RetryPolicy, Role, Scenario, Sku, SkuId, SkuOutcome, SkuRow, StatusCheck, StockCheck,
    StockStrategy, Uncertainty, Webhooks, WorkerConfig, no_retry,
};
pub use run::{
    BucketSnapshot, EngineInfo, EngineKind, HistSummary, RunOptions, RunRequest, RunSummary,
    RunUpdate,
};
pub use run_file::{AppliedFault, Environment, LedgerSummary, RunFile, RunMode};
pub use seed::Seed;
pub use toy::ToyParams;

pub const SCHEMA_VERSION: u32 = 1;

/// Version of the worker message protocol. Mirrors `PROTOCOL_VERSION` in
/// `packages/engine-client/src/protocol.ts`; bump both only for a breaking change.
pub const PROTOCOL_VERSION: u32 = 1;

/// Longest run: its end time in ns must stay <= 2^53 - 1 (JavaScript number precision).
pub const MAX_DURATION_MS: u64 = ((1 << 53) - 1) / 1_000_000;
