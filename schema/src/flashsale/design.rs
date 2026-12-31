use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

use super::BoxId;
use super::edge::{
    BotFilterConfig, CdnConfig, LotteryConfig, RateLimiterConfig, WaitingRoomConfig,
};
use super::k8s::{
    AutoscalerConfig, ChaosConfig, ClusterConfig, DeploymentConfig, GatewayConfig,
    HealthProbesConfig, ServiceMeshConfig,
};
use crate::Dist;

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Design {
    pub boxes: Vec<BoxSpec>,
    pub links: Vec<Link>,
    /// Network round trip of one HTTP hop (client entry, load balancer, gateway, mesh proxy), in ns;
    /// absent is 1 ms. A calibration profile's `http_hop_ns` sets it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[schemars(range(max = 1_000_000_000))]
    pub http_hop_ns: Option<u64>,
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
    LoadBalancer {
        algorithm: LbAlgorithm,
        #[serde(default, skip_serializing_if = "is_default")]
        tech: LbTech,
        /// HAProxy-style `maxconn` per backend: excess requests queue at the LB.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        max_conn_per_backend: Option<u32>,
    },
    Checkout(CheckoutConfig),
    Postgres(PostgresConfig),
    Payment(PaymentConfig),
    Mysql(MysqlConfig),
    DistributedSql(DistributedSqlConfig),
    Nosql(NosqlConfig),
    ConnectionPooler(ConnectionPoolerConfig),
    CacheKv(CacheKvConfig),
    QueueStream(QueueStreamConfig),
    Worker(WorkerConfig),
    OutboxRelay(OutboxRelayConfig),
    Reconciler(ReconcilerConfig),
    ReservationExpiry(ReservationExpiryConfig),
    OrderSaga(OrderSagaConfig),
    Cluster(ClusterConfig),
    Deployment(DeploymentConfig),
    Autoscaler(AutoscalerConfig),
    HealthProbes(HealthProbesConfig),
    Gateway(GatewayConfig),
    ServiceMesh(ServiceMeshConfig),
    Chaos(ChaosConfig),
    Bots {},
    Cdn(CdnConfig),
    BotFilter(BotFilterConfig),
    RateLimiter(RateLimiterConfig),
    WaitingRoom(WaitingRoomConfig),
    Lottery(LotteryConfig),
}

pub(crate) fn is_default<T: Default + PartialEq>(t: &T) -> bool {
    *t == T::default()
}

/// Default payment retry: a single attempt.
pub fn no_retry() -> RetryPolicy {
    RetryPolicy {
        max_attempts: 1,
        backoff: Backoff::None {},
    }
}

fn is_no_retry(r: &RetryPolicy) -> bool {
    *r == no_retry()
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LbAlgorithm {
    RoundRobin,
    LeastConn,
    P2c,
    Ewma,
    PeakEwma,
    RingHash,
}

/// Which real software a load balancer stands for; the model reads only the algorithm.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LbTech {
    #[default]
    Nginx,
    Haproxy,
    Envoy,
    Traefik,
    Apisix,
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
    #[serde(default, skip_serializing_if = "is_default")]
    pub gc_pause: GcPause,
    #[serde(default, skip_serializing_if = "is_default")]
    pub stock_check: StockCheck,
    #[serde(default = "no_retry", skip_serializing_if = "is_no_retry")]
    pub payment_retry: RetryPolicy,
    #[serde(default, skip_serializing_if = "is_default")]
    pub reject_before_start: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum GcPause {
    None {},
    Pauses { prob: f64, duration: Dist },
}

impl Default for GcPause {
    fn default() -> Self {
        GcPause::None {}
    }
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum StockCheck {
    #[default]
    None,
    Primary,
    Replica,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PerUserLimitCheck {
    None,
    Naive,
    UniqueConstraint,
    LockingRead,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Replication {
    None {},
    Async {
        replicas: u32,
        lag: Dist,
    },
    /// Synchronous commit: a commit (or kv write) waits one `lag` sample for the replicas' ack, and
    /// the replicas hold it when it is acked, so a failover loses no acked write.
    Sync {
        replicas: u32,
        lag: Dist,
    },
}

impl Replication {
    /// `(replicas, lag)`, `None` without replication.
    pub fn parts(&self) -> Option<(u32, &Dist)> {
        match self {
            Replication::None {} => None,
            Replication::Async { replicas, lag } | Replication::Sync { replicas, lag } => {
                Some((*replicas, lag))
            }
        }
    }

    pub fn is_sync(&self) -> bool {
        matches!(self, Replication::Sync { .. })
    }
}

impl Default for Replication {
    fn default() -> Self {
        Replication::None {}
    }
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
    #[serde(default, skip_serializing_if = "is_default")]
    pub replication: Replication,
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
    Optimistic {
        max_retries: u32,
    },
    ConditionalUpdate {},
    GroupCommit {
        max_batch: u32,
        max_wait_us: u32,
    },
    RowPerUnit {
        on_empty: OnEmpty,
    },
    Bucketed {
        buckets: u32,
        probes: u32,
    },
    LuaReservation {},
    /// `on_zero` is Memcached's reading of a `decr` that returns 0 (see [`OnZero`]); Valkey and
    /// Redis go negative and ignore it.
    KvDecr {
        #[serde(default, skip_serializing_if = "is_default")]
        on_zero: OnZero,
    },
    RedisLock {
        ttl_ms: u32,
        fencing: bool,
    },
    AdvisoryLock {
        scope: LockScope,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OnEmpty {
    SoldOut,
    WaitLocked,
}

/// Memcached `decr` clamps at 0 and answers 0 both for "took the last unit" and "was empty".
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum OnZero {
    /// 0 is a sale: every buyer after the last unit wins too (oversold).
    #[default]
    Success,
    /// 0 is a refusal: the buyer of the last unit is turned away (undersold).
    SoldOut,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum LockScope {
    Session,
    Transaction,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PaymentConfig {
    pub latency: Dist,
    pub fail_prob: f64,
    pub timeout_ms: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub error_prob: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub unknown_outcome_prob: f64,
    #[serde(default, skip_serializing_if = "is_default")]
    pub rate_limit_per_s: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub capture: Capture,
    #[serde(default, skip_serializing_if = "is_default")]
    pub pending: PendingMode,
    #[serde(default, skip_serializing_if = "is_default")]
    pub webhooks: Webhooks,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Capture {
    Immediate {},
    Delayed { after_ms: u32, auto_void_ms: u32 },
}

impl Default for Capture {
    fn default() -> Self {
        Capture::Immediate {}
    }
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum PendingMode {
    Off {},
    On {
        prob: f64,
        settle: Dist,
        settle_fail_prob: f64,
        status_check: StatusCheck,
    },
}

impl Default for PendingMode {
    fn default() -> Self {
        PendingMode::Off {}
    }
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StatusCheck {
    pub first_after_ms: u32,
    pub interval_ms: u32,
    pub max_checks: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Webhooks {
    Off {},
    On {
        delay: Dist,
        duplicate_prob: f64,
        late_auth_prob: f64,
        late_auth_delay: Dist,
    },
}

impl Default for Webhooks {
    fn default() -> Self {
        Webhooks::Off {}
    }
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
    OrderStore,
    QueueProducer,
    QueueConsumer,
    LockBackend,
    OutboxSource,
    Upstream,
    Manages,
    Scales,
    Probes,
    Sidecar,
    RatelimitBackend,
    Saga,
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
    DecorrelatedJitter { base_ms: u32, cap_ms: u32 },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct MysqlConfig {
    pub isolation: Isolation,
    pub max_connections: u32,
    pub cpu_cores: u32,
    pub stmt_time: Dist,
    pub commit_time: Dist,
    pub strategy: StockStrategy,
    pub deadlock_detect: bool,
    pub deadlock_check_ns: u32,
    pub lock_wait_timeout_ms: u32,
    #[serde(default, skip_serializing_if = "is_default")]
    pub replication: Replication,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DistributedSqlConfig {
    pub flavor: DsqlFlavor,
    pub isolation: Isolation,
    pub max_connections: u32,
    pub nodes: u32,
    pub cores_per_node: u32,
    pub stmt_time: Dist,
    pub commit_time: Dist,
    pub raft_rtt: Dist,
    pub strategy: StockStrategy,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum DsqlFlavor {
    Yugabyte {
        read_committed_enabled: bool,
    },
    Tidb {
        tso_time: Dist,
    },
    /// MySQL semantics behind a tablet hot-row gate (5 running + 20 queued per row).
    Vitess {},
    /// Postgres semantics, SERIALIZABLE only.
    Cockroachdb {},
    /// Postgres semantics (model only).
    Aurora {},
    /// Optimistic concurrency, no row locks: conflicts abort at commit with 40001 (model only).
    AuroraDsql {},
    /// SERIALIZABLE; every read-write commit holds its locks one extra `commit_wait` (model only).
    Spanner {
        commit_wait: Dist,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct NosqlConfig {
    pub flavor: NosqlFlavor,
    pub op_time: Dist,
    pub strategy: StockStrategy,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum NosqlFlavor {
    Dynamodb {
        item_wcu: u32,
    },
    CassandraLwt {
        rounds: u32,
        rtt: Dist,
        cas_timeout_ms: u32,
    },
    /// AP mode: an atomic conditional write per copy (model only).
    AerospikeAp {},
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConnectionPoolerConfig {
    pub flavor: PoolerFlavor,
    pub mode: PoolMode,
    pub pool_size: u32,
    pub max_client_conn: u32,
    pub pin_prob: f64,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PoolerFlavor {
    Pgbouncer,
    Proxysql,
    RdsProxy,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PoolMode {
    Session,
    Transaction,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CacheKvConfig {
    pub flavor: KvFlavor,
    pub cmd_time: Dist,
    pub script_time: Dist,
    pub strategy: StockStrategy,
    #[serde(default, skip_serializing_if = "is_default")]
    pub replication: Replication,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KvFlavor {
    Valkey,
    Redis,
    Memcached,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct QueueStreamConfig {
    pub broker: Broker,
    pub publish_time: Dist,
    pub deliver_time: Dist,
    /// Redpanda speaks Kafka's protocol; the model ignores it. Only valid with a `kafka` broker.
    #[serde(default, skip_serializing_if = "is_default")]
    pub tech: QueueTech,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum QueueTech {
    #[default]
    Default,
    Redpanda,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Broker {
    Kafka {
        partitions: u32,
        key: PartitionKey,
        rebalance: Rebalance,
        rebalance_ms: u32,
        commit: OffsetCommit,
        consumer: KafkaConsumer,
    },
    Rabbitmq {
        prefetch: u32,
        delivery_limit: u32,
        dead_letter: bool,
        memory_alarm_msgs: u32,
    },
    Nats {
        ack_wait_ms: u32,
        max_deliver: u32,
        max_ack_pending: u32,
    },
    RedisStreams {
        autoclaim_idle_ms: u32,
        autoclaim_interval_ms: u32,
    },
    Sqs {
        visibility_timeout_ms: u32,
        max_receive_count: u32,
        dead_letter: bool,
    },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PartitionKey {
    Sku,
    Order,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Rebalance {
    Classic,
    Consumer,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OffsetCommit {
    AfterProcess,
    BeforeProcess,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum KafkaConsumer {
    Group,
    Share,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct WorkerConfig {
    pub replicas: u32,
    pub concurrency: u32,
    pub pool_size: u32,
    pub process_time: Dist,
    pub db_timeout_ms: u32,
    pub retry: RetryPolicy,
    pub idempotent: bool,
    pub crash_prob: f64,
    pub restart_ms: u32,
    pub poison_prob: f64,
    #[serde(default = "no_retry", skip_serializing_if = "is_no_retry")]
    pub payment_retry: RetryPolicy,
    #[serde(default, skip_serializing_if = "is_default")]
    pub reject_before_start: bool,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OutboxRelayConfig {
    pub mode: OutboxMode,
    pub crash_prob: f64,
    pub restart_ms: u32,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum OutboxMode {
    Polling { interval_ms: u32, batch: u32 },
    Cdc { lag: Dist },
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReconcilerConfig {
    pub interval_ms: u32,
    pub repair_stock: bool,
    pub repair_payments: bool,
    pub settle_after_ms: u32,
}

/// A durable order saga (Temporal): the checkout starts it and waits; it pays with `retry`
/// (the checkout's own `payment_retry` must stay at its default), then confirms the order, or
/// cancels it and restores the stock once the retries run out. Backoff is `none`, `fixed` or
/// `exponential`: Temporal's retry policy has no jitter variants.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct OrderSagaConfig {
    pub retry: RetryPolicy,
    /// Temporal `MaxConcurrentActivityExecutionSize`: Pay attempts that run at once. The rest
    /// wait in the task queue (schedule-to-start latency). `None` is unlimited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slots: Option<u32>,
}

#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReservationExpiryConfig {
    pub interval_ms: u32,
    pub batch: u32,
}
