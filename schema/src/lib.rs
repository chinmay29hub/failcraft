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
    AbortReason, Arrival, AutoscalerConfig, Backoff, BoxConfig, BoxId, BoxSpec, Broker, BuyerPlan,
    BuyerSchedule, BuyersSpec, CacheKvConfig, Capture, ChaosConfig, ChaosFault, ChaosTarget, Check,
    CheckId, CheckStatus, CheckoutConfig, ClusterConfig, ConnectionPoolerConfig, CpuSource,
    DbSnapshot, DeploymentConfig, DeploymentOutcome, Design, DistributedSqlConfig, DomainEvent,
    DomainEventKind, DsqlFlavor, Fault, FaultKind, FlashSaleParams, FlashSaleSummary,
    GatewayConfig, GcPause, HealthProbesConfig, HopRetry, Ident, Isolation, K8sSummary,
    KafkaConsumer, KvFlavor, LbAlgorithm, LedgerEntry, Link, LockScope, MysqlConfig,
    NodeAutoscaler, NosqlConfig, NosqlFlavor, OffsetCommit, OnEmpty, OrderRow, OrderStatus,
    OutboxMode, OutboxRelayConfig, Outcome, OutlierEjection, PartitionKey, PaymentConfig,
    PaymentEvent, PaymentRecord, PaymentStatus, PendingMode, PerUserLimitCheck, PodEvent,
    PodEventKind, PodStartup, PoolMode, PoolerFlavor, PostgresConfig, Probe, ProbeCheck,
    QueueStreamConfig, RealRunInput, Rebalance, ReconcilerConfig, RejectReason, Replication,
    RequestKind, ReservationExpiryConfig, RetryPolicy, Role, Rollout, ScaleEvent, ScaleMetric,
    Scenario, ServiceMeshConfig, Sidecar, Sku, SkuId, SkuOutcome, SkuRow, StatusCheck, StockCheck,
    StockStrategy, Termination, Uncertainty, Webhooks, WorkerConfig, no_retry,
};
pub use run::{
    BucketSnapshot, EngineInfo, EngineKind, HistSummary, RunOptions, RunRequest, RunSummary,
    RunUpdate,
};
pub use run_file::{AppliedFault, Environment, KubeEnvironment, LedgerSummary, RunFile, RunMode};
pub use seed::Seed;
pub use toy::ToyParams;

pub const SCHEMA_VERSION: u32 = 1;

/// Version of the worker message protocol. Mirrors `PROTOCOL_VERSION` in
/// `packages/engine-client/src/protocol.ts`; bump both only for a breaking change.
pub const PROTOCOL_VERSION: u32 = 1;

/// Longest run: its end time in ns must stay <= 2^53 - 1 (JavaScript number precision).
pub const MAX_DURATION_MS: u64 = ((1 << 53) - 1) / 1_000_000;
