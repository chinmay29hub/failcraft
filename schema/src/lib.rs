//! Wire and file contracts shared by the engine, wasm bindings and web UI.

mod dist;
pub mod flashsale;
mod run;
mod seed;
mod toy;

pub use dist::Dist;
pub use flashsale::{
    AbortReason, Arrival, Backoff, BoxConfig, BoxId, BoxSpec, BuyersSpec, Check, CheckId,
    CheckStatus, CheckoutConfig, Design, DomainEvent, DomainEventKind, FlashSaleParams,
    FlashSaleSummary, Ident, Isolation, LbAlgorithm, Link, PaymentConfig, PerUserLimitCheck,
    PostgresConfig, RejectReason, RetryPolicy, Role, Scenario, Sku, SkuId, SkuOutcome,
    StockStrategy,
};
pub use run::{
    BucketSnapshot, EngineInfo, EngineKind, HistSummary, RunOptions, RunRequest, RunSummary,
    RunUpdate,
};
pub use seed::Seed;
pub use toy::ToyParams;

pub const SCHEMA_VERSION: u32 = 1;

/// Version of the worker message protocol. Mirrors `PROTOCOL_VERSION` in
/// `packages/engine-client/src/protocol.ts`; bump both only for a breaking change.
pub const PROTOCOL_VERSION: u32 = 1;

/// Longest run: its end time in ns must stay <= 2^53 - 1 (JavaScript number precision).
pub const MAX_DURATION_MS: u64 = ((1 << 53) - 1) / 1_000_000;
