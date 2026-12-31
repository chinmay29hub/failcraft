//! Design and scenario validation, the role table and the topology.
//! Rules run in a fixed order, so the first error for a given input is stable.

use std::collections::BTreeMap;

use failcraft_schema::{
    Arrival, BotFilterConfig, BoxConfig, CacheKvConfig, CdnConfig, CheckoutConfig,
    ConnectionPoolerConfig, Dist, DistributedSqlConfig, DsqlFlavor, EngineKind, Fault, FaultKind,
    FlashSaleParams, Ident, Isolation, KvFlavor, LbAlgorithm, LotteryConfig, MysqlConfig,
    NosqlConfig, NosqlFlavor, OnZero, OrderSagaConfig, OutboxRelayConfig, PaymentConfig,
    PerUserLimitCheck, PoolerFlavor, PostgresConfig, QueueStreamConfig, RateLimiterConfig,
    ReconcilerConfig, Replication, ReservationExpiryConfig, RetryPolicy, Role, RoomMode,
    StockCheck, StockStrategy, WaitingRoomConfig, WorkerConfig, no_retry,
};

use crate::capabilities::capability;
use crate::k8s;
pub use crate::k8s::topo::{DepTopo, GwTopo, K8sTopo};
use crate::values::{MAX_JS_INT, check_box, dist, positive, prob, range, retry};

const MAX_BUYERS: u32 = 5_000_000;
/// `buyer_schedule` pre-draws `max_attempts - 1` client backoffs per buyer.
const MAX_CLIENT_ATTEMPTS: u32 = 10;
const MAX_LB_CHAIN: u32 = 4;
/// Also keeps box indexes inside the u16 that domain events and LB paths use.
const MAX_BOXES: usize = 256;
const MAX_LINKS: usize = 1024;
const MAX_REPLICAS_TOTAL: u64 = 100_000;
const MAX_SKUS: usize = 64;
// shortcut: every attempt keeps its slab slot for the whole run; recycled attempts are P2 perf work.
pub(crate) const MAX_ATTEMPTS_TOTAL: u64 = 20_000_000;
const MAX_ROW_PER_UNIT_STOCK: u64 = 1_000_000;
const MAX_EXPIRY_BATCH: u32 = 100_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Buyers,
    LoadBalancer,
    Checkout,
    Postgres,
    Payment,
    Mysql,
    DistributedSql,
    Nosql,
    ConnectionPooler,
    CacheKv,
    QueueStream,
    Worker,
    OutboxRelay,
    Reconciler,
    ReservationExpiry,
    OrderSaga,
    Cluster,
    Deployment,
    Autoscaler,
    HealthProbes,
    Gateway,
    ServiceMesh,
    Chaos,
    Bots,
    Cdn,
    BotFilter,
    RateLimiter,
    WaitingRoom,
    Lottery,
}

impl Kind {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Kind::Buyers => "buyers",
            Kind::LoadBalancer => "load_balancer",
            Kind::Checkout => "checkout",
            Kind::Postgres => "postgres",
            Kind::Payment => "payment",
            Kind::Mysql => "mysql",
            Kind::DistributedSql => "distributed_sql",
            Kind::Nosql => "nosql",
            Kind::ConnectionPooler => "connection_pooler",
            Kind::CacheKv => "cache_kv",
            Kind::QueueStream => "queue_stream",
            Kind::Worker => "worker",
            Kind::OutboxRelay => "outbox_relay",
            Kind::Reconciler => "reconciler",
            Kind::ReservationExpiry => "reservation_expiry",
            Kind::OrderSaga => "order_saga",
            Kind::Cluster => "cluster",
            Kind::Deployment => "deployment",
            Kind::Autoscaler => "autoscaler",
            Kind::HealthProbes => "health_probes",
            Kind::Gateway => "gateway",
            Kind::ServiceMesh => "service_mesh",
            Kind::Chaos => "chaos",
            Kind::Bots => "bots",
            Kind::Cdn => "cdn",
            Kind::BotFilter => "bot_filter",
            Kind::RateLimiter => "rate_limiter",
            Kind::WaitingRoom => "waiting_room",
            Kind::Lottery => "lottery",
        }
    }
    fn of(c: &BoxConfig) -> Kind {
        match c {
            BoxConfig::Buyers {} => Kind::Buyers,
            BoxConfig::LoadBalancer { .. } => Kind::LoadBalancer,
            BoxConfig::Checkout(_) => Kind::Checkout,
            BoxConfig::Postgres(_) => Kind::Postgres,
            BoxConfig::Payment(_) => Kind::Payment,
            BoxConfig::Mysql(_) => Kind::Mysql,
            BoxConfig::DistributedSql(_) => Kind::DistributedSql,
            BoxConfig::Nosql(_) => Kind::Nosql,
            BoxConfig::ConnectionPooler(_) => Kind::ConnectionPooler,
            BoxConfig::CacheKv(_) => Kind::CacheKv,
            BoxConfig::QueueStream(_) => Kind::QueueStream,
            BoxConfig::Worker(_) => Kind::Worker,
            BoxConfig::OutboxRelay(_) => Kind::OutboxRelay,
            BoxConfig::Reconciler(_) => Kind::Reconciler,
            BoxConfig::ReservationExpiry(_) => Kind::ReservationExpiry,
            BoxConfig::OrderSaga(_) => Kind::OrderSaga,
            BoxConfig::Cluster(_) => Kind::Cluster,
            BoxConfig::Deployment(_) => Kind::Deployment,
            BoxConfig::Autoscaler(_) => Kind::Autoscaler,
            BoxConfig::HealthProbes(_) => Kind::HealthProbes,
            BoxConfig::Gateway(_) => Kind::Gateway,
            BoxConfig::ServiceMesh(_) => Kind::ServiceMesh,
            BoxConfig::Chaos(_) => Kind::Chaos,
            BoxConfig::Bots {} => Kind::Bots,
            BoxConfig::Cdn(_) => Kind::Cdn,
            BoxConfig::BotFilter(_) => Kind::BotFilter,
            BoxConfig::RateLimiter(_) => Kind::RateLimiter,
            BoxConfig::WaitingRoom(_) => Kind::WaitingRoom,
            BoxConfig::Lottery(_) => Kind::Lottery,
        }
    }
}

fn role_name(r: Role) -> &'static str {
    match r {
        Role::Http => "http",
        Role::StockStore => "stock_store",
        Role::PaymentProvider => "payment_provider",
        Role::OrderStore => "order_store",
        Role::QueueProducer => "queue_producer",
        Role::QueueConsumer => "queue_consumer",
        Role::LockBackend => "lock_backend",
        Role::OutboxSource => "outbox_source",
        Role::Upstream => "upstream",
        Role::Manages => "manages",
        Role::Scales => "scales",
        Role::Probes => "probes",
        Role::Sidecar => "sidecar",
        Role::RatelimitBackend => "ratelimit_backend",
        Role::Saga => "saga",
    }
}

fn isolation_name(i: Isolation) -> &'static str {
    match i {
        Isolation::ReadCommitted => "read_committed",
        Isolation::RepeatableRead => "repeatable_read",
        Isolation::Serializable => "serializable",
    }
}

fn strategy_tag(s: &StockStrategy) -> &'static str {
    match s {
        StockStrategy::NaiveRmw {} => "naive_rmw",
        StockStrategy::SelectForUpdate {} => "select_for_update",
        StockStrategy::Optimistic { .. } => "optimistic",
        StockStrategy::ConditionalUpdate {} => "conditional_update",
        StockStrategy::GroupCommit { .. } => "group_commit",
        StockStrategy::RowPerUnit { .. } => "row_per_unit",
        StockStrategy::Bucketed { .. } => "bucketed",
        StockStrategy::LuaReservation {} => "lua_reservation",
        StockStrategy::KvDecr { .. } => "kv_decr",
        StockStrategy::RedisLock { .. } => "redis_lock",
        StockStrategy::AdvisoryLock { .. } => "advisory_lock",
    }
}

const SQL: &[Kind] = &[Kind::Postgres, Kind::Mysql, Kind::DistributedSql];
const DB: &[Kind] = &[
    Kind::Postgres,
    Kind::Mysql,
    Kind::DistributedSql,
    Kind::ConnectionPooler,
];
const STOCK: &[Kind] = &[
    Kind::Postgres,
    Kind::Mysql,
    Kind::DistributedSql,
    Kind::Nosql,
    Kind::CacheKv,
    Kind::ConnectionPooler,
];

const EDGE: &[Kind] = &[
    Kind::Cdn,
    Kind::BotFilter,
    Kind::RateLimiter,
    Kind::WaitingRoom,
    Kind::Lottery,
];
const HTTP_FRONT: &[Kind] = &[
    Kind::Cdn,
    Kind::BotFilter,
    Kind::RateLimiter,
    Kind::WaitingRoom,
    Kind::Lottery,
    Kind::LoadBalancer,
    Kind::Checkout,
    Kind::Gateway,
];

fn is_edge(k: Kind) -> bool {
    EDGE.contains(&k)
}

/// Allowed (from kind, role, to kinds) links.
const ROLE_TABLE: &[(Kind, Role, &[Kind])] = &[
    (Kind::Buyers, Role::Http, HTTP_FRONT),
    (Kind::Bots, Role::Http, HTTP_FRONT),
    (Kind::Cdn, Role::Http, HTTP_FRONT),
    (Kind::BotFilter, Role::Http, HTTP_FRONT),
    (Kind::RateLimiter, Role::Http, HTTP_FRONT),
    (Kind::WaitingRoom, Role::Http, HTTP_FRONT),
    (Kind::Lottery, Role::Http, HTTP_FRONT),
    (Kind::RateLimiter, Role::RatelimitBackend, &[Kind::CacheKv]),
    (
        Kind::LoadBalancer,
        Role::Http,
        &[Kind::LoadBalancer, Kind::Checkout, Kind::Gateway],
    ),
    (
        Kind::Gateway,
        Role::Http,
        &[Kind::LoadBalancer, Kind::Checkout],
    ),
    (
        Kind::Deployment,
        Role::Manages,
        &[Kind::Checkout, Kind::Worker],
    ),
    (Kind::Autoscaler, Role::Scales, &[Kind::Deployment]),
    (Kind::HealthProbes, Role::Probes, &[Kind::Deployment]),
    (Kind::ServiceMesh, Role::Sidecar, &[Kind::Deployment]),
    (Kind::Checkout, Role::StockStore, STOCK),
    (Kind::Checkout, Role::PaymentProvider, &[Kind::Payment]),
    (Kind::Checkout, Role::Saga, &[Kind::OrderSaga]),
    (Kind::OrderSaga, Role::PaymentProvider, &[Kind::Payment]),
    (Kind::Checkout, Role::OrderStore, DB),
    (Kind::Checkout, Role::QueueProducer, &[Kind::QueueStream]),
    (Kind::Checkout, Role::LockBackend, &[Kind::CacheKv]),
    (Kind::ConnectionPooler, Role::Upstream, SQL),
    (Kind::Worker, Role::QueueConsumer, &[Kind::QueueStream]),
    (Kind::Worker, Role::OrderStore, DB),
    (Kind::Worker, Role::StockStore, STOCK),
    (Kind::Worker, Role::PaymentProvider, &[Kind::Payment]),
    (Kind::OutboxRelay, Role::OutboxSource, DB),
    (Kind::OutboxRelay, Role::QueueProducer, &[Kind::QueueStream]),
    (Kind::Reconciler, Role::StockStore, &[Kind::CacheKv]),
    (Kind::Reconciler, Role::OrderStore, DB),
    (Kind::Reconciler, Role::PaymentProvider, &[Kind::Payment]),
    (Kind::ReservationExpiry, Role::OrderStore, DB),
    (Kind::ReservationExpiry, Role::StockStore, STOCK),
];

/// A store box's config.
#[derive(Clone, Debug)]
pub enum StoreCfg {
    Postgres(PostgresConfig),
    Mysql(MysqlConfig),
    DistributedSql(DistributedSqlConfig),
    Nosql(NosqlConfig),
    CacheKv(CacheKvConfig),
}

static NO_REPLICATION: Replication = Replication::None {};

/// Aurora's reader lag (research: "replica lag <100ms"); one reader, always on.
static AURORA_READER: Replication = Replication::Async {
    replicas: 1,
    lag: Dist::Uniform {
        min_ns: 0,
        max_ns: AURORA_LAG_MAX_NS,
    },
};
pub(crate) const AURORA_LAG_MAX_NS: u64 = 100_000_000;
/// Aurora failover: the writer is unavailable for a draw from this range (research: 30-60 s).
pub(crate) const AURORA_FAILOVER_MS: (u64, u64) = (30_000, 60_000);
/// Patroni / CloudNativePG failover: the primary is unavailable for a draw from this range
/// (leader-key TTL expiry, election, promotion, connection re-route: roughly 10-30 s).
pub(crate) const PG_FAILOVER_MS: (u64, u64) = (10_000, 30_000);

/// The outage window of a failover on `c`, `None` for a kv (instant promotion).
pub(crate) fn failover_window_ms(c: &BoxConfig) -> Option<(u64, u64)> {
    match c {
        BoxConfig::DistributedSql(_) => Some(AURORA_FAILOVER_MS),
        BoxConfig::Postgres(_) => Some(PG_FAILOVER_MS),
        _ => None,
    }
}

impl StoreCfg {
    fn of(c: &BoxConfig) -> Option<StoreCfg> {
        Some(match c {
            BoxConfig::Postgres(c) => StoreCfg::Postgres(c.clone()),
            BoxConfig::Mysql(c) => StoreCfg::Mysql(c.clone()),
            BoxConfig::DistributedSql(c) => StoreCfg::DistributedSql(c.clone()),
            BoxConfig::Nosql(c) => StoreCfg::Nosql(c.clone()),
            BoxConfig::CacheKv(c) => StoreCfg::CacheKv(c.clone()),
            _ => return None,
        })
    }
    pub fn strategy(&self) -> &StockStrategy {
        match self {
            StoreCfg::Postgres(c) => &c.strategy,
            StoreCfg::Mysql(c) => &c.strategy,
            StoreCfg::DistributedSql(c) => &c.strategy,
            StoreCfg::Nosql(c) => &c.strategy,
            StoreCfg::CacheKv(c) => &c.strategy,
        }
    }
    /// The effective isolation: Yugabyte runs `read_committed` as `repeatable_read` unless
    /// `read_committed_enabled`; nosql and kv operations act as `read_committed`.
    pub fn isolation(&self) -> Isolation {
        match self {
            StoreCfg::Postgres(c) => c.isolation,
            StoreCfg::Mysql(c) => c.isolation,
            StoreCfg::DistributedSql(c) => match (c.isolation, &c.flavor) {
                (
                    Isolation::ReadCommitted,
                    DsqlFlavor::Yugabyte {
                        read_committed_enabled: false,
                    },
                ) => Isolation::RepeatableRead,
                (i, _) => i,
            },
            StoreCfg::Nosql(_) | StoreCfg::CacheKv(_) => Isolation::ReadCommitted,
        }
    }
    pub(crate) fn kind(&self) -> Kind {
        match self {
            StoreCfg::Postgres(_) => Kind::Postgres,
            StoreCfg::Mysql(_) => Kind::Mysql,
            StoreCfg::DistributedSql(_) => Kind::DistributedSql,
            StoreCfg::Nosql(_) => Kind::Nosql,
            StoreCfg::CacheKv(_) => Kind::CacheKv,
        }
    }
    pub fn kind_name(&self) -> &'static str {
        self.kind().name()
    }
    pub(crate) fn flavor_name(&self) -> Option<&'static str> {
        match self {
            StoreCfg::Postgres(_) | StoreCfg::Mysql(_) => None,
            StoreCfg::DistributedSql(c) => Some(match c.flavor {
                DsqlFlavor::Yugabyte { .. } => "yugabyte",
                DsqlFlavor::Tidb { .. } => "tidb",
                DsqlFlavor::Vitess {} => "vitess",
                DsqlFlavor::Cockroachdb {} => "cockroachdb",
                DsqlFlavor::Aurora {} => "aurora",
                DsqlFlavor::AuroraDsql {} => "aurora_dsql",
                DsqlFlavor::Spanner { .. } => "spanner",
            }),
            StoreCfg::Nosql(c) => Some(match c.flavor {
                NosqlFlavor::Dynamodb { .. } => "dynamodb",
                NosqlFlavor::CassandraLwt { .. } => "cassandra_lwt",
                NosqlFlavor::AerospikeAp {} => "aerospike_ap",
            }),
            StoreCfg::CacheKv(c) => Some(match c.flavor {
                KvFlavor::Valkey => "valkey",
                KvFlavor::Redis => "redis",
                KvFlavor::Memcached => "memcached",
            }),
        }
    }
    pub fn is_sql(&self) -> bool {
        SQL.contains(&self.kind())
    }
    pub fn max_connections(&self) -> Option<u32> {
        match self {
            StoreCfg::Postgres(c) => Some(c.max_connections),
            StoreCfg::Mysql(c) => Some(c.max_connections),
            StoreCfg::DistributedSql(c) => Some(c.max_connections),
            StoreCfg::Nosql(_) | StoreCfg::CacheKv(_) => None,
        }
    }
    pub fn replication(&self) -> &Replication {
        match self {
            StoreCfg::Postgres(c) => &c.replication,
            StoreCfg::Mysql(c) => &c.replication,
            StoreCfg::CacheKv(c) => &c.replication,
            StoreCfg::DistributedSql(DistributedSqlConfig {
                flavor: DsqlFlavor::Aurora {},
                ..
            }) => &AURORA_READER,
            StoreCfg::DistributedSql(_) | StoreCfg::Nosql(_) => &NO_REPLICATION,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// Index into `Topology::lbs`.
    Lb(usize),
    Replica {
        /// Index into `Topology::checkouts`.
        checkout: usize,
        replica: u32,
    },
    /// K6: managed checkout routed through its endpoint list.
    Pods { checkout: usize },
    /// K1: index into `Topology::k8s.gateways`.
    Gateway(usize),
}

// Unless noted, `usize` store fields index `Topology::stores`, `pooler` indexes
// `Topology::poolers`, `queue` indexes `Topology::queues` and `payment` indexes
// `Topology::payments`.

#[derive(Clone, Debug)]
pub struct StoreTopo {
    pub box_ix: usize,
    pub cfg: StoreCfg,
}

#[derive(Clone, Debug)]
pub struct CheckoutTopo {
    pub box_ix: usize,
    pub cfg: CheckoutConfig,
    /// The resolved stock store.
    pub store: usize,
    /// The payment box: linked directly, or through the order saga.
    pub payment: Option<usize>,
    /// Index into `Topology::sagas` of the order saga that pays for this checkout.
    pub saga: Option<usize>,
    /// The payment retry policy in force: the saga's, else `cfg.payment_retry`.
    pub payment_retry: RetryPolicy,
    /// The SQL/NoSQL store its pool connects to: the order store, or the stock store when it
    /// is not a kv. `None` for kv stock with only a queue.
    pub db: Option<usize>,
    pub pooler: Option<usize>,
    pub queue: Option<usize>,
    pub lock_backend: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct SagaTopo {
    pub box_ix: usize,
    pub cfg: OrderSagaConfig,
}

#[derive(Clone, Debug)]
pub struct LbTopo {
    pub box_ix: usize,
    pub algorithm: LbAlgorithm,
    /// `max_conn_per_backend`: in-flight cap per target; excess requests queue at the LB.
    pub max_conn: Option<u32>,
    /// Link declaration order; a checkout contributes each replica, a nested LB one target.
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug)]
pub struct PoolerTopo {
    pub box_ix: usize,
    pub cfg: ConnectionPoolerConfig,
    pub upstream: usize,
}

#[derive(Clone, Debug)]
pub struct QueueTopo {
    pub box_ix: usize,
    pub cfg: QueueStreamConfig,
}

#[derive(Clone, Debug)]
pub struct WorkerTopo {
    pub box_ix: usize,
    pub cfg: WorkerConfig,
    pub queue: usize,
    pub db: usize,
    pub pooler: Option<usize>,
    pub stock_store: Option<usize>,
    pub payment: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct RelayTopo {
    pub box_ix: usize,
    pub cfg: OutboxRelayConfig,
    pub source: usize,
    pub queue: usize,
    pub pooler: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct ReconcilerTopo {
    pub box_ix: usize,
    pub cfg: ReconcilerConfig,
    pub stock_store: Option<usize>,
    pub order_store: Option<usize>,
    pub payment: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct ExpiryTopo {
    pub box_ix: usize,
    pub cfg: ReservationExpiryConfig,
    pub order_store: usize,
    pub stock_store: usize,
}

#[derive(Clone, Debug)]
pub enum EdgeCfg {
    Cdn(CdnConfig),
    BotFilter(BotFilterConfig),
    RateLimiter(RateLimiterConfig),
    WaitingRoom(WaitingRoomConfig),
    Lottery(LotteryConfig),
}

#[derive(Clone, Debug)]
pub struct EdgeTopo {
    pub box_ix: usize,
    pub cfg: EdgeCfg,
    /// Box index of the `ratelimit_backend` target (`cache_kv`), if linked.
    pub backend: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Chain {
    /// Indexes into `Topology::edges` in path order.
    pub hops: Vec<usize>,
    pub core: Target,
}

#[derive(Clone, Debug)]
pub struct FaultTopo {
    pub fault: Fault,
    pub targets: Vec<usize>,
    pub at_ns: u64,
    pub stores: Vec<usize>,
    pub kind: FaultKind,
}

#[derive(Clone, Debug)]
pub struct Topology {
    /// Box index of the buyers box.
    pub buyers: usize,
    pub bots: Option<usize>,
    pub edges: Vec<EdgeTopo>,
    /// `chains[0]` is buyers; `chains[1]` is bots (empty hops, core = front, when no bots).
    pub chains: [Chain; 2],
    pub checkouts: Vec<CheckoutTopo>,
    /// The linked stores, in box order.
    pub stores: Vec<StoreTopo>,
    pub stock_store: usize,
    /// Equals `stock_store` unless the stock store is a kv.
    pub order_store: usize,
    pub payments: Vec<(usize, PaymentConfig)>,
    pub sagas: Vec<SagaTopo>,
    pub lbs: Vec<LbTopo>,
    pub poolers: Vec<PoolerTopo>,
    pub queues: Vec<QueueTopo>,
    pub workers: Vec<WorkerTopo>,
    pub relays: Vec<RelayTopo>,
    pub reconcilers: Vec<ReconcilerTopo>,
    pub expiry: Option<ExpiryTopo>,
    pub faults: Vec<FaultTopo>,
    pub k8s: K8sTopo,
    /// Where buyers send requests. A checkout front is `Replica { replica: 0 }` (or `Pods` for
    /// a managed checkout); the model round-robins across its replicas/endpoints.
    pub front: Target,
    /// Indexed by box index.
    pub box_ids: Vec<Ident>,
    /// Network time of one HTTP hop: the design's `http_hop_ns`, else `NET_HOP_NS`.
    pub hop_ns: u64,
}

/// The network round trip of one HTTP hop (client entry, load balancer, gateway, mesh proxy),
/// which no box's service time covers, when the design sets no `http_hop_ns`. Saved real runs:
/// a waypoint 503 behind an LB took 3.3 ms on kind, a waiting-room answer 1.3 ms on compose.
/// shortcut: charged on the recorded latency only (it delays no event); upgrade if a design's
/// hop time ever needs to hold a resource.
pub const NET_HOP_NS: u64 = 1_000_000;
/// Bounds `http_hop_ns` so hops × hop time cannot overflow.
const MAX_HTTP_HOP_NS: u64 = 1_000_000_000;

impl Topology {
    /// HTTP hops a request of `chain` crosses to reach its core checkout: the client's entry
    /// plus each load balancer, gateway and mesh proxy on the way.
    /// shortcut: follows the first target of each balancer; a design mixing path lengths
    /// behind one LB charges the first path's hops.
    pub fn core_net_hops(&self, chain: usize) -> u64 {
        let mut hops = 1;
        let mut target = self.chains[chain].core;
        loop {
            target = match target {
                Target::Lb(l) => self.lbs[l].targets[0],
                Target::Gateway(g) => self.k8s.gateways[g].targets[0],
                Target::Replica { checkout, .. } | Target::Pods { checkout } => {
                    let meshed = self
                        .k8s
                        .managing(checkout)
                        .is_some_and(|d| self.k8s.deployments[d].mesh.is_some());
                    return hops + u64::from(meshed);
                }
            };
            hops += 1;
        }
    }
}

fn check_arrival(prefix: &str, a: &Arrival) -> Result<(), String> {
    match *a {
        Arrival::Spike { window_ms } | Arrival::Uniform { window_ms } => {
            positive("scenario", &format!("{prefix}.window_ms"), window_ms)
        }
        Arrival::Waves {
            count, window_ms, ..
        } => {
            positive("scenario", &format!("{prefix}.count"), count)?;
            positive("scenario", &format!("{prefix}.window_ms"), window_ms)
        }
    }
}

fn check_scenario(
    p: &FlashSaleParams,
    engine: EngineKind,
    has_lottery: bool,
) -> Result<(), String> {
    let s = &p.scenario;
    let b = &s.buyers;
    if s.skus.is_empty() {
        return Err("scenario: skus must not be empty".into());
    }
    if s.skus.len() > MAX_SKUS {
        return Err(format!("scenario: at most {MAX_SKUS} skus"));
    }
    positive("scenario", "payment_window_ms", s.payment_window_ms)?;
    positive("scenario", "buyers.count", b.count)?;
    // the flow engine models buyers as a mass, so neither cap applies to it
    let exact = engine == EngineKind::Exact;
    let bot_accounts = s.bots.as_ref().map_or(0u64, |bt| {
        u64::from(bt.count).saturating_mul(u64::from(bt.accounts_per_bot))
    });
    if exact && s.bots.is_none() && b.count > MAX_BUYERS {
        return Err(format!(
            "scenario: buyers.count must be ≤ {MAX_BUYERS} for the exact engine; use the flow engine for larger runs"
        ));
    }
    if exact
        && s.bots.is_some()
        && u64::from(b.count).saturating_add(bot_accounts) > u64::from(MAX_BUYERS)
    {
        return Err(format!(
            "scenario: buyers.count + bots.count × bots.accounts_per_bot must be ≤ {MAX_BUYERS}"
        ));
    }
    positive("scenario", "buyers.timeout_ms", b.timeout_ms)?;
    check_arrival("buyers.arrival", &b.arrival)?;
    prob("scenario", "buyers.double_click_prob", b.double_click_prob)?;
    dist(
        "scenario",
        "buyers.double_click_delay",
        &b.double_click_delay,
    )?;
    dist("scenario", "buyers.think_time", &b.think_time)?;
    retry("scenario", "buyers.retry", &b.retry)?;
    if b.retry.max_attempts > MAX_CLIENT_ATTEMPTS {
        return Err(format!(
            "scenario: buyers.retry.max_attempts must be ≤ {MAX_CLIENT_ATTEMPTS}"
        ));
    }
    if let Some(ref r) = b.refresh {
        positive("scenario", "buyers.refresh.after_ms", r.after_ms)?;
        if r.max > 10 {
            return Err("scenario: buyers.refresh.max must be ≤ 10".into());
        }
    }
    if let Some(patience_ms) = b.patience_ms {
        positive("scenario", "buyers.patience_ms", patience_ms)?;
    }
    if let Some(ref sale) = s.sale
        && sale.clock_skew_max_ms > 3_600_000
    {
        return Err("scenario: sale.clock_skew_max_ms must be ≤ 3600000".into());
    }
    if let Some(ref bt) = s.bots {
        positive("scenario", "bots.count", bt.count)?;
        range(
            "scenario",
            "bots.accounts_per_bot",
            bt.accounts_per_bot,
            1,
            1000,
        )?;
        check_arrival("bots.arrival", &bt.arrival)?;
        range(
            "scenario",
            "bots.attempts_per_account",
            bt.attempts_per_account,
            1,
            10,
        )?;
        dist("scenario", "bots.gap", &bt.gap)?;
        prob("scenario", "bots.solve_prob", bt.solve_prob)?;
    }
    let refresh_max = b.refresh.as_ref().map_or(0u64, |r| u64::from(r.max));
    let lottery_mult = u64::from(has_lottery);
    let bot_attempts = s.bots.as_ref().map_or(0u64, |_| {
        bot_accounts.saturating_mul(u64::from(s.bots.as_ref().unwrap().attempts_per_account))
    });
    if exact {
        if !has_lottery && refresh_max == 0 && s.bots.is_none() {
            if u64::from(b.count) * (u64::from(b.retry.max_attempts) + 1) > MAX_ATTEMPTS_TOTAL {
                return Err(format!(
                    "scenario: buyers.count × (buyers.retry.max_attempts + 1) must be ≤ {MAX_ATTEMPTS_TOTAL}"
                ));
            }
        } else {
            let total_budget = u64::from(b.count)
                .saturating_mul(
                    u64::from(b.retry.max_attempts)
                        .saturating_mul(1 + lottery_mult)
                        .saturating_add(1 + refresh_max),
                )
                .saturating_add(bot_attempts);
            if total_budget > MAX_ATTEMPTS_TOTAL {
                return Err(format!(
                    "scenario: buyers and bots attempt budget must be ≤ {MAX_ATTEMPTS_TOTAL}"
                ));
            }
        }
    }
    let mut seen = BTreeMap::new();
    for sku in &s.skus {
        if seen.insert(sku.id.as_str(), ()).is_some() {
            return Err(format!("scenario: duplicate sku id {}", sku.id.as_str()));
        }
        if sku.stock > MAX_JS_INT {
            return Err(format!(
                "scenario: sku {} stock must be ≤ {MAX_JS_INT}",
                sku.id.as_str()
            ));
        }
    }
    Ok(())
}

/// Longest chain of LBs below each box, or `Err(box)` for a box on an http cycle.
/// Iterative DFS: children finish before their parents, so a parent's depth is final.
fn lb_depths(kinds: &[Kind], http: &[Vec<usize>]) -> Result<Vec<u32>, usize> {
    let mut state = vec![0u8; kinds.len()]; // 0 new, 1 on the stack, 2 done
    let mut depth = vec![0u32; kinds.len()];
    for root in 0..kinds.len() {
        if state[root] != 0 {
            continue;
        }
        state[root] = 1;
        let mut stack = vec![(root, 0usize)];
        while let Some(top) = stack.last_mut() {
            let (v, i) = *top;
            if let Some(&w) = http[v].get(i) {
                top.1 += 1;
                match state[w] {
                    1 => return Err(w),
                    0 => {
                        state[w] = 1;
                        stack.push((w, 0));
                    }
                    _ => {}
                }
            } else {
                let below = http[v].iter().map(|&w| depth[w]).max().unwrap_or(0);
                depth[v] =
                    below + u32::from(matches!(kinds[v], Kind::LoadBalancer | Kind::Gateway));
                state[v] = 2;
                stack.pop();
            }
        }
    }
    Ok(depth)
}

fn pooler_name(f: PoolerFlavor) -> &'static str {
    match f {
        PoolerFlavor::Pgbouncer => "pgbouncer",
        PoolerFlavor::Proxysql => "proxysql",
        PoolerFlavor::RdsProxy => "rds_proxy",
    }
}

/// D10: which upstreams a pooler flavor may front.
fn fronts(f: PoolerFlavor, up: &BoxConfig) -> bool {
    match (f, up) {
        (PoolerFlavor::Pgbouncer, BoxConfig::Postgres(_))
        | (PoolerFlavor::Proxysql, BoxConfig::Mysql(_))
        | (PoolerFlavor::RdsProxy, BoxConfig::Postgres(_) | BoxConfig::Mysql(_)) => true,
        (PoolerFlavor::Pgbouncer, BoxConfig::DistributedSql(c)) => matches!(
            c.flavor,
            DsqlFlavor::Yugabyte { .. } | DsqlFlavor::Cockroachdb {} | DsqlFlavor::Aurora {}
        ),
        (PoolerFlavor::Proxysql, BoxConfig::DistributedSql(c)) => {
            matches!(c.flavor, DsqlFlavor::Tidb { .. } | DsqlFlavor::Vitess {})
        }
        (PoolerFlavor::RdsProxy, BoxConfig::DistributedSql(c)) => {
            matches!(c.flavor, DsqlFlavor::Aurora {})
        }
        _ => false,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum FaultTag {
    Latency,
    Down,
    Pause,
    Kill,
    Restart,
    Failover,
    Partition,
}

impl FaultTag {
    fn of(k: &FaultKind) -> Self {
        match k {
            FaultKind::Latency { .. } => FaultTag::Latency,
            FaultKind::Down { .. } => FaultTag::Down,
            FaultKind::Pause { .. } => FaultTag::Pause,
            FaultKind::Kill { .. } => FaultTag::Kill,
            FaultKind::Restart { .. } => FaultTag::Restart,
            FaultKind::Failover {} => FaultTag::Failover,
            FaultKind::Partition { .. } => FaultTag::Partition,
        }
    }
    fn name(self) -> &'static str {
        match self {
            FaultTag::Latency => "latency",
            FaultTag::Down => "down",
            FaultTag::Pause => "pause",
            FaultTag::Kill => "kill",
            FaultTag::Restart => "restart",
            FaultTag::Failover => "failover",
            FaultTag::Partition => "partition",
        }
    }
}

use FaultTag::{Down, Failover, Kill, Latency, Partition, Pause, Restart};
const STORE_FAULTS: &[FaultTag] = &[Latency, Down, Pause, Kill, Restart];
const KV_STOCK_FAULTS: &[FaultTag] = &[Latency, Down, Pause, Kill, Restart, Failover];

pub(crate) const FAULT_TABLE: &[(Role, &[Kind], &[FaultTag])] = &[
    (
        Role::StockStore,
        &[
            Kind::Postgres,
            Kind::Mysql,
            Kind::DistributedSql,
            Kind::Nosql,
            Kind::ConnectionPooler,
        ],
        STORE_FAULTS,
    ),
    (Role::StockStore, &[Kind::CacheKv], KV_STOCK_FAULTS),
    // Aurora, and Postgres with replicas (checked in `validate`): the primary fails over
    (
        Role::StockStore,
        &[Kind::DistributedSql, Kind::Postgres],
        &[Failover],
    ),
    // Aerospike only (checked in `validate`): the AP cluster splits
    (Role::StockStore, &[Kind::Nosql], &[Partition]),
    (Role::OrderStore, DB, STORE_FAULTS),
    (Role::PaymentProvider, &[Kind::Payment], STORE_FAULTS),
    (Role::RatelimitBackend, &[Kind::CacheKv], STORE_FAULTS),
    (Role::QueueConsumer, &[Kind::QueueStream], &[Restart]),
];

const MAX_FAULTS: usize = 100;
const MAX_FAULT_MS: u32 = 86_400_000;

pub fn validate(p: &FlashSaleParams, engine: EngineKind) -> Result<Topology, String> {
    let boxes = &p.design.boxes;
    let n = boxes.len();
    // before the O(boxes × links) scans below
    if n > MAX_BOXES {
        return Err(format!("design: at most {MAX_BOXES} boxes"));
    }
    if p.design.links.len() > MAX_LINKS {
        return Err(format!("design: at most {MAX_LINKS} links"));
    }
    let hop_ns = p.design.http_hop_ns.unwrap_or(NET_HOP_NS);
    if hop_ns > MAX_HTTP_HOP_NS {
        return Err(format!(
            "design: http_hop_ns must be at most {MAX_HTTP_HOP_NS}"
        ));
    }
    let id = |i: usize| boxes[i].id.as_str();
    let kinds: Vec<Kind> = boxes.iter().map(|b| Kind::of(&b.config)).collect();

    let mut ix = BTreeMap::new();
    for (i, b) in boxes.iter().enumerate() {
        if ix.insert(b.id.as_str(), i).is_some() {
            return Err(format!("{}: duplicate box id", b.id.as_str()));
        }
    }

    let mut links = Vec::with_capacity(p.design.links.len()); // (from, to, role)
    let mut seen = BTreeMap::new();
    for l in &p.design.links {
        let (from, to) = (l.from.as_str(), l.to.as_str());
        let find = |x: &Ident| {
            ix.get(x.as_str())
                .copied()
                .ok_or_else(|| format!("link {from}->{to}: unknown box {}", x.as_str()))
        };
        let (f, t, role) = (find(&l.from)?, find(&l.to)?, role_name(l.role));
        if seen.insert((f, t, role), ()).is_some() {
            return Err(format!("link {from}->{to}: duplicate {role} link"));
        }
        links.push((f, t, l.role));
    }
    for &(f, t, role) in &links {
        let allowed = ROLE_TABLE
            .iter()
            .any(|&(k, r, to)| k == kinds[f] && r == role && to.contains(&kinds[t]));
        if !allowed {
            return Err(format!(
                "{}: {} link to {} ({}) not allowed",
                id(f),
                role_name(role),
                id(t),
                kinds[t].name()
            ));
        }
    }

    let buyers_boxes: Vec<usize> = (0..n).filter(|&i| kinds[i] == Kind::Buyers).collect();
    let [buyers] = buyers_boxes[..] else {
        return Err(format!(
            "design: expected exactly one buyers box, found {}",
            buyers_boxes.len()
        ));
    };

    let out = |from: usize, role: Role| -> Vec<usize> {
        links
            .iter()
            .filter(|&&(f, _, r)| f == from && r == role)
            .map(|&(_, t, _)| t)
            .collect()
    };
    let has = |from: usize, role: Role| links.iter().any(|&(f, _, r)| f == from && r == role);
    let first = |from: usize, role: Role| {
        links
            .iter()
            .find(|&&(f, _, r)| f == from && r == role)
            .map(|&(_, t, _)| t)
    };
    let kinds = &kinds;
    let of_kind = |k: Kind| (0..n).filter(move |&i| kinds[i] == k);
    let http: Vec<Vec<usize>> = (0..n).map(|i| out(i, Role::Http)).collect();

    let [buyers_http] = http[buyers][..] else {
        return Err(format!("{}: needs exactly one http link", id(buyers)));
    };
    let bots_boxes: Vec<usize> = of_kind(Kind::Bots).collect();
    if bots_boxes.len() > 1 {
        return Err("design: at most one bots box".into());
    }
    let bots = bots_boxes.first().copied();
    if let Some(b) = bots
        && http[b].len() != 1
    {
        return Err(format!("{}: needs exactly one http link", id(b)));
    }
    for i in (0..n).filter(|&i| is_edge(kinds[i])) {
        if http[i].len() != 1 {
            return Err(format!("{}: needs exactly one http link", id(i)));
        }
        if kinds[i] == Kind::RateLimiter && out(i, Role::RatelimitBackend).len() > 1 {
            return Err(format!("{}: at most one ratelimit_backend link", id(i)));
        }
    }
    for &k in EDGE {
        if of_kind(k).count() > 1 {
            return Err(format!("design: at most one {} box", k.name()));
        }
    }
    for i in of_kind(Kind::LoadBalancer).chain(of_kind(Kind::Gateway)) {
        if http[i].is_empty() {
            return Err(format!("{}: needs at least one http target", id(i)));
        }
    }

    // Cycles first: a cycle is a chain of unbounded length, so it must not hit the depth rule.
    let depth =
        lb_depths(kinds, &http).map_err(|v| format!("{}: http links form a cycle", id(v)))?;
    let chain_core_box = |mut cur: usize| {
        while is_edge(kinds[cur]) {
            cur = http[cur][0];
        }
        cur
    };
    let front_box = chain_core_box(buyers_http);
    if depth[front_box] > MAX_LB_CHAIN {
        return Err(format!(
            "{}: more than {MAX_LB_CHAIN} load balancers in a chain",
            id(front_box)
        ));
    }
    if let Some(b) = bots {
        let bots_core = chain_core_box(http[b][0]);
        if depth[bots_core] > MAX_LB_CHAIN {
            return Err(format!(
                "{}: more than {MAX_LB_CHAIN} load balancers in a chain",
                id(bots_core)
            ));
        }
    }

    let mut reached = vec![false; n];
    let mut stack = vec![buyers];
    while let Some(v) = stack.pop() {
        if !std::mem::replace(&mut reached[v], true) {
            stack.extend(&http[v]);
        }
    }
    let mut edge_reached = reached.clone();
    if let Some(b) = bots {
        let mut stack = vec![b];
        while let Some(v) = stack.pop() {
            if !std::mem::replace(&mut edge_reached[v], true) {
                stack.extend(&http[v]);
            }
        }
    }
    for i in (0..n).filter(|&i| is_edge(kinds[i])) {
        if !edge_reached[i] {
            return Err(format!("{}: not reachable from buyers or bots", id(i)));
        }
    }
    for i in of_kind(Kind::Checkout) {
        if !reached[i] {
            return Err(format!("{}: not reachable from buyers", id(i)));
        }
        if out(i, Role::StockStore).len() != 1 {
            return Err(format!("{}: needs exactly one stock_store link", id(i)));
        }
        if out(i, Role::PaymentProvider).len() > 1 {
            return Err(format!("{}: at most one payment_provider link", id(i)));
        }
        if out(i, Role::Saga).len() > 1 {
            return Err(format!("{}: at most one saga link", id(i)));
        }
        if has(i, Role::Saga) && has(i, Role::PaymentProvider) {
            return Err(format!(
                "{}: a saga link and a payment_provider link both pay; pick one",
                id(i)
            ));
        }
    }

    // P2b graph rules, in order; boxes in design order within each rule.
    // 1. Poolers (D10).
    for (i, b) in boxes.iter().enumerate() {
        if let BoxConfig::ConnectionPooler(c) = &b.config {
            let [up] = out(i, Role::Upstream)[..] else {
                return Err(format!("{}: needs exactly one upstream link", id(i)));
            };
            if !fronts(c.flavor, &boxes[up].config) {
                return Err(format!(
                    "{}: {} cannot front {} ({})",
                    id(i),
                    pooler_name(c.flavor),
                    id(up),
                    kinds[up].name()
                ));
            }
        }
    }
    // A link target, seen through its pooler (rule 1 gave every pooler one upstream).
    let resolve = |t: usize| match kinds[t] {
        Kind::ConnectionPooler => first(t, Role::Upstream).unwrap_or(t),
        _ => t,
    };

    // 2. One stock table, one order table (D2).
    let same_store = |role: Role| -> Result<Option<usize>, String> {
        let mut found = None;
        for &(_, t, r) in &links {
            if r != role {
                continue;
            }
            let t = resolve(t);
            match found {
                None => found = Some(t),
                Some(a) if a != t => {
                    return Err(format!(
                        "design: every {} link must reach the same store (found {} and {})",
                        role_name(role),
                        id(a),
                        id(t)
                    ));
                }
                Some(_) => {}
            }
        }
        Ok(found)
    };
    // Every checkout has exactly one stock_store link and the design has a checkout.
    let stock = same_store(Role::StockStore)?.ok_or("design: needs a stock_store link")?;
    let order_target = same_store(Role::OrderStore)?;
    let stock_cfg =
        StoreCfg::of(&boxes[stock].config).ok_or_else(|| format!("{}: not a store", id(stock)))?;
    let kv_stock = kinds[stock] == Kind::CacheKv;

    // 3. Where orders live.
    if kv_stock {
        for i in of_kind(Kind::Checkout) {
            if !has(i, Role::OrderStore) && !has(i, Role::QueueProducer) {
                return Err(format!(
                    "{}: a cache_kv stock store needs an order_store or queue_producer link",
                    id(i)
                ));
            }
        }
    } else {
        for i in 0..n {
            if let Some(t) = first(i, Role::OrderStore)
                && resolve(t) != stock
            {
                return Err(format!(
                    "{}: order_store must reach the stock store {}",
                    id(i),
                    id(stock)
                ));
            }
        }
    }
    // With kv stock, a worker's order_store link exists once rule 5 passes.
    let order = if kv_stock {
        order_target.unwrap_or(stock)
    } else {
        stock
    };
    let checkout_db = |i: usize| {
        if !kv_stock {
            Some(stock)
        } else {
            has(i, Role::OrderStore).then_some(order)
        }
    };

    // 4. Direct publish vs outbox.
    for i in of_kind(Kind::Checkout) {
        let qp = out(i, Role::QueueProducer);
        if qp.len() > 1 {
            return Err(format!("{}: at most one queue_producer link", id(i)));
        }
        if qp.is_empty() || checkout_db(i).is_none() {
            continue;
        }
        let relay = of_kind(Kind::OutboxRelay).find(|&r| {
            out(r, Role::OutboxSource)
                .iter()
                .any(|&s| resolve(s) == order)
        });
        if let Some(r) = relay {
            return Err(format!(
                "{}: publishes directly and through outbox relay {}; pick one",
                id(i),
                id(r)
            ));
        }
    }

    // 5. Workers, then queues (ruling P2b-5).
    for i in of_kind(Kind::Worker) {
        if out(i, Role::QueueConsumer).len() != 1 {
            return Err(format!("{}: needs exactly one queue_consumer link", id(i)));
        }
        if out(i, Role::OrderStore).len() != 1 {
            return Err(format!("{}: needs exactly one order_store link", id(i)));
        }
        if has(i, Role::PaymentProvider) && !has(i, Role::StockStore) {
            return Err(format!(
                "{}: a payment_provider link needs a stock_store link to restore stock",
                id(i)
            ));
        }
    }
    let into = |to: usize, role: Role| links.iter().any(|&(_, t, r)| t == to && r == role);
    for i in of_kind(Kind::QueueStream) {
        if !into(i, Role::QueueProducer) || !into(i, Role::QueueConsumer) {
            return Err(format!(
                "{}: needs a queue_producer and a queue_consumer",
                id(i)
            ));
        }
    }

    // 6. Outbox relays.
    for i in of_kind(Kind::OutboxRelay) {
        let (src, qp) = (out(i, Role::OutboxSource), out(i, Role::QueueProducer));
        let ([s], [_]) = (&src[..], &qp[..]) else {
            return Err(format!(
                "{}: needs exactly one outbox_source and one queue_producer link",
                id(i)
            ));
        };
        if resolve(*s) != order {
            return Err(format!(
                "{}: outbox_source must reach the order store {}",
                id(i),
                id(order)
            ));
        }
    }

    // 7. Lock backend. 8. Replica stock checks.
    let redis_lock = matches!(stock_cfg.strategy(), StockStrategy::RedisLock { .. });
    for i in of_kind(Kind::Checkout) {
        let lock = has(i, Role::LockBackend);
        if redis_lock && !lock {
            return Err(format!(
                "{}: strategy redis_lock needs a lock_backend link",
                id(i)
            ));
        }
        if lock && !redis_lock {
            return Err(format!(
                "{}: lock_backend link needs strategy redis_lock on {}",
                id(i),
                id(stock)
            ));
        }
    }
    for (i, b) in boxes.iter().enumerate() {
        if let BoxConfig::Checkout(c) = &b.config
            && c.stock_check == StockCheck::Replica
            && matches!(stock_cfg.replication(), Replication::None {})
        {
            return Err(format!(
                "{}: stock_check replica needs replication on {}",
                id(i),
                id(stock)
            ));
        }
    }

    // 9. Reconcilers.
    for (i, b) in boxes.iter().enumerate() {
        if let BoxConfig::Reconciler(c) = &b.config {
            if c.repair_stock && !(has(i, Role::StockStore) && has(i, Role::OrderStore)) {
                return Err(format!(
                    "{}: repair_stock needs a cache_kv stock_store link and an order_store link",
                    id(i)
                ));
            }
            if c.repair_payments && !(has(i, Role::OrderStore) && has(i, Role::PaymentProvider)) {
                return Err(format!(
                    "{}: repair_payments needs order_store and payment_provider links",
                    id(i)
                ));
            }
        }
    }

    // 9b. Order sagas (the saga's retry policy replaces the checkout's `payment_retry`).
    for i in of_kind(Kind::OrderSaga) {
        if out(i, Role::PaymentProvider).len() != 1 {
            return Err(format!(
                "{}: needs exactly one payment_provider link",
                id(i)
            ));
        }
        let owners: Vec<usize> = (0..n)
            .filter(|&c| out(c, Role::Saga).contains(&i))
            .collect();
        if owners.is_empty() {
            return Err(format!("{}: needs a checkout saga link", id(i)));
        }
        for c in owners {
            if let BoxConfig::Checkout(co) = &boxes[c].config
                && co.payment_retry != no_retry()
            {
                return Err(format!(
                    "{}: payment_retry must stay at its default; {} sets the retry policy",
                    id(c),
                    id(i)
                ));
            }
        }
    }

    // 10. Reservation expiry.
    for i in of_kind(Kind::ReservationExpiry) {
        if !has(i, Role::OrderStore) || !has(i, Role::StockStore) {
            return Err(format!(
                "{}: needs order_store and stock_store links",
                id(i)
            ));
        }
        if let BoxConfig::ReservationExpiry(c) = &p.design.boxes[i].config
            && c.batch > MAX_EXPIRY_BATCH
        {
            return Err(format!("{}: batch must be ≤ {MAX_EXPIRY_BATCH}", id(i)));
        }
    }
    if of_kind(Kind::ReservationExpiry).count() > 1 {
        return Err("design: at most one reservation_expiry box".into());
    }

    // K8s graph and value rules (K1, K12, K19).
    let has_checkout_db = |co: usize| checkout_db(co).is_some();
    k8s::topo::check(boxes, kinds, &links, &out, &http, &has_checkout_db)?;

    // 11. Capabilities, on every store box.
    for (i, b) in boxes.iter().enumerate() {
        let Some(cfg) = StoreCfg::of(&b.config) else {
            continue;
        };
        let cap = capability(&cfg);
        let tag = strategy_tag(cfg.strategy());
        if !cap.strategies.contains(&tag) {
            return Err(format!(
                "{}: strategy {tag} not supported by {}",
                id(i),
                cap.name()
            ));
        }
        if matches!(
            cfg.strategy(),
            StockStrategy::KvDecr {
                on_zero: OnZero::SoldOut
            }
        ) && cfg.flavor_name() != Some("memcached")
        {
            return Err(format!(
                "{}: on_zero sold_out applies to memcached only (valkey and redis go negative)",
                id(i)
            ));
        }
        let iso = cfg.isolation();
        if !cap.isolations.is_empty() && !cap.isolations.contains(&iso) {
            return Err(format!(
                "{}: isolation {} not supported by {}",
                id(i),
                isolation_name(iso),
                cap.name()
            ));
        }
    }

    // 12. Values.
    for (i, b) in boxes.iter().enumerate() {
        check_box(id(i), &b.config)?;
        if let BoxConfig::WaitingRoom(c) = &b.config
            && c.mode == RoomMode::ShuffledPrequeue
            && p.scenario.sale.is_none()
        {
            return Err(format!("{}: shuffled_prequeue needs scenario.sale", id(i)));
        }
    }
    if let StockStrategy::RowPerUnit { .. } = stock_cfg.strategy() {
        for sku in &p.scenario.skus {
            if sku.stock > MAX_ROW_PER_UNIT_STOCK {
                return Err(format!(
                    "scenario: sku {} stock must be ≤ {MAX_ROW_PER_UNIT_STOCK} for row_per_unit",
                    sku.id.as_str()
                ));
            }
        }
        // The Units layout allocates a row + lock per unit; cap the total, not just each SKU.
        let total: u64 = p.scenario.skus.iter().map(|s| s.stock).sum();
        if total > MAX_ROW_PER_UNIT_STOCK {
            return Err(format!(
                "scenario: total sku stock must be ≤ {MAX_ROW_PER_UNIT_STOCK} for row_per_unit"
            ));
        }
    }
    let replicas: u64 = boxes
        .iter()
        .enumerate()
        .filter_map(|(i, b)| match &b.config {
            BoxConfig::Checkout(c) => {
                let dep = links
                    .iter()
                    .find(|&&(_, t, r)| t == i && r == Role::Manages)
                    .map(|&(f, _, _)| f);
                if let Some(d) = dep
                    && let BoxConfig::Deployment(dep_cfg) = &boxes[d].config
                {
                    let hpa = links
                        .iter()
                        .find(|&&(_, t, r)| t == d && r == Role::Scales)
                        .and_then(|&(f, _, _)| match &boxes[f].config {
                            BoxConfig::Autoscaler(a) => Some(a),
                            _ => None,
                        });
                    Some(u64::from(k8s::topo::max_pods(dep_cfg, c.replicas, hpa)))
                } else {
                    Some(u64::from(c.replicas))
                }
            }
            _ => None,
        })
        .sum();
    if replicas > MAX_REPLICAS_TOTAL {
        return Err(format!(
            "design: total checkout replicas must be ≤ {MAX_REPLICAS_TOTAL}"
        ));
    }
    let has_lottery = of_kind(Kind::Lottery).next().is_some();
    check_scenario(p, engine, has_lottery)?;
    if bots.is_some() && p.scenario.bots.is_none() {
        return Err("design: a bots box needs scenario.bots".into());
    }
    if bots.is_none() && p.scenario.bots.is_some() {
        return Err("scenario: bots needs a bots box".into());
    }
    for (i, b) in boxes.iter().enumerate() {
        if let BoxConfig::Checkout(c) = &b.config
            && c.per_user_limit_check == PerUserLimitCheck::UniqueConstraint
            && p.scenario.skus.iter().any(|s| s.per_user_limit != Some(1))
        {
            return Err(format!(
                "{}: unique_constraint requires per_user_limit 1 on every sku",
                id(i)
            ));
        }
    }

    // 13. Faults (D13, D21).
    if p.scenario.faults.len() > MAX_FAULTS {
        return Err(format!("scenario: at most {MAX_FAULTS} faults"));
    }
    let played = |role: Role| -> Vec<usize> {
        let mut ts: Vec<usize> = (0..n).filter(|&i| into(i, role)).collect();
        ts.sort_unstable();
        ts.dedup();
        ts
    };
    let mut fault_windows: Vec<(Role, Vec<usize>, u64, u64)> =
        Vec::with_capacity(p.scenario.faults.len());
    for (i, f) in p.scenario.faults.iter().enumerate() {
        if f.target == Role::Http {
            return Err(format!("fault {i}: role http cannot be faulted"));
        }
        let targets = played(f.target);
        if targets.is_empty() {
            return Err(format!(
                "fault {i}: role {} has no target in this design",
                role_name(f.target)
            ));
        }
        let tag = FaultTag::of(&f.kind);
        for &t in &targets {
            let ok = FAULT_TABLE
                .iter()
                .any(|&(role, allowed_kinds, allowed_tags)| {
                    role == f.target
                        && allowed_kinds.contains(&kinds[t])
                        && allowed_tags.contains(&tag)
                });
            if !ok {
                return Err(format!(
                    "fault {i}: {} is not supported on role {}",
                    tag.name(),
                    role_name(f.target)
                ));
            }
            if tag == FaultTag::Partition
                && !matches!(
                    &boxes[t].config,
                    BoxConfig::Nosql(NosqlConfig {
                        flavor: NosqlFlavor::AerospikeAp {},
                        ..
                    })
                )
            {
                return Err(format!(
                    "scenario: partition of {} needs an aerospike_ap store",
                    id(t)
                ));
            }
            if tag == FaultTag::Failover
                && !matches!(
                    &boxes[t].config,
                    BoxConfig::CacheKv(c) if c.replication.parts().is_some()
                )
                && !matches!(
                    &boxes[t].config,
                    BoxConfig::Postgres(c) if c.replication.parts().is_some()
                )
                && !matches!(
                    &boxes[t].config,
                    BoxConfig::DistributedSql(DistributedSqlConfig {
                        flavor: DsqlFlavor::Aurora {},
                        ..
                    })
                )
            {
                return Err(format!(
                    "scenario: failover of {} needs a replicated cache_kv, a replicated postgres or an aurora store",
                    id(t)
                ));
            }
        }
        let start = u64::from(f.at_ms);
        let end = match f.kind {
            FaultKind::Latency {
                duration_ms,
                latency_ms,
                ..
            } => {
                if latency_ms == 0 {
                    return Err(format!("fault {i}: latency needs latency_ms > 0"));
                }
                if duration_ms == 0 {
                    return Err(format!("fault {i}: latency needs duration_ms > 0"));
                }
                if f.at_ms > MAX_FAULT_MS || duration_ms > MAX_FAULT_MS {
                    return Err(format!(
                        "fault {i}: at_ms and duration_ms must be ≤ {MAX_FAULT_MS}"
                    ));
                }
                start + u64::from(duration_ms)
            }
            FaultKind::Down { duration_ms }
            | FaultKind::Partition { duration_ms }
            | FaultKind::Pause { duration_ms } => {
                if duration_ms == 0 {
                    return Err(format!("fault {i}: {} needs duration_ms > 0", tag.name()));
                }
                if f.at_ms > MAX_FAULT_MS || duration_ms > MAX_FAULT_MS {
                    return Err(format!(
                        "fault {i}: at_ms and duration_ms must be ≤ {MAX_FAULT_MS}"
                    ));
                }
                start + u64::from(duration_ms)
            }
            FaultKind::Kill { duration_ms } => {
                if f.at_ms > MAX_FAULT_MS || duration_ms.is_some_and(|d| d > MAX_FAULT_MS) {
                    return Err(format!(
                        "fault {i}: at_ms and duration_ms must be ≤ {MAX_FAULT_MS}"
                    ));
                }
                duration_ms.map_or(u64::MAX, |d| start + u64::from(d))
            }
            FaultKind::Restart { duration_ms } => {
                if f.at_ms > MAX_FAULT_MS || duration_ms.is_some_and(|d| d > MAX_FAULT_MS) {
                    return Err(format!(
                        "fault {i}: at_ms and duration_ms must be ≤ {MAX_FAULT_MS}"
                    ));
                }
                start + u64::from(duration_ms.unwrap_or(0))
            }
            FaultKind::Failover {} => {
                if f.at_ms > MAX_FAULT_MS {
                    return Err(format!(
                        "fault {i}: at_ms and duration_ms must be ≤ {MAX_FAULT_MS}"
                    ));
                }
                // an SQL primary's outage lasts up to the window's end
                start + failover_window_ms(&boxes[targets[0]].config).map_or(0, |w| w.1)
            }
        };
        for (prev_ix, (prev_role, prev_targets, prev_s, prev_e)) in fault_windows.iter().enumerate()
        {
            let same_scope =
                *prev_role == f.target || targets.iter().any(|t| prev_targets.contains(t));
            if same_scope && *prev_s < end && start < *prev_e {
                return Err(format!(
                    "fault {i}: overlaps fault {prev_ix} on role {}",
                    role_name(f.target)
                ));
            }
        }
        fault_windows.push((f.target, targets, start, end));
    }

    // Valid: build the topology. `slot[i]` is box i's index within its own kind's list.
    let mut counts = BTreeMap::new();
    let slot: Vec<usize> = kinds
        .iter()
        .map(|&k| {
            let c = counts.entry(k.name()).or_insert(0usize);
            *c += 1;
            *c - 1
        })
        .collect();
    let managed = |co_box: usize| {
        links
            .iter()
            .any(|&(_, t, r)| t == co_box && r == Role::Manages)
    };
    let target = |i: usize| -> Vec<Target> {
        match &boxes[i].config {
            BoxConfig::Checkout(_) if managed(i) => vec![Target::Pods { checkout: slot[i] }],
            BoxConfig::Checkout(c) => (0..c.replicas)
                .map(|replica| Target::Replica {
                    checkout: slot[i],
                    replica,
                })
                .collect(),
            BoxConfig::Gateway(_) => vec![Target::Gateway(slot[i])],
            _ => vec![Target::Lb(slot[i])],
        }
    };
    let mut stores = Vec::new();
    let mut store_ix = vec![None; n];
    for (i, b) in boxes.iter().enumerate() {
        if let Some(cfg) = StoreCfg::of(&b.config)
            && links.iter().any(|&(_, t, _)| t == i)
        {
            store_ix[i] = Some(stores.len());
            stores.push(StoreTopo { box_ix: i, cfg });
        }
    }
    // Every store a link reaches is in `stores`.
    let st = |t: usize| store_ix[resolve(t)].expect("linked store");
    let pooler_of = |t: usize| (kinds[t] == Kind::ConnectionPooler).then(|| slot[t]);
    let slot_of = |t: usize| slot[t];

    let mut edge_slot = vec![None; n];
    let mut edges = Vec::new();
    for (i, b) in boxes.iter().enumerate() {
        let cfg = match &b.config {
            BoxConfig::Cdn(c) => EdgeCfg::Cdn(c.clone()),
            BoxConfig::BotFilter(c) => EdgeCfg::BotFilter(c.clone()),
            BoxConfig::RateLimiter(c) => EdgeCfg::RateLimiter(c.clone()),
            BoxConfig::WaitingRoom(c) => EdgeCfg::WaitingRoom(c.clone()),
            BoxConfig::Lottery(c) => EdgeCfg::Lottery(c.clone()),
            _ => continue,
        };
        edge_slot[i] = Some(edges.len());
        edges.push(EdgeTopo {
            box_ix: i,
            cfg,
            backend: first(i, Role::RatelimitBackend),
        });
    }
    let trace_chain = |start: usize| -> Chain {
        let mut hops = Vec::new();
        let mut cur = start;
        while let Some(e) = edge_slot[cur] {
            hops.push(e);
            cur = http[cur][0];
        }
        Chain {
            hops,
            core: target(cur)[0],
        }
    };
    let buyer_chain = trace_chain(buyers_http);
    let front = buyer_chain.core;
    let bot_chain = match bots {
        Some(b) => trace_chain(http[b][0]),
        None => Chain {
            hops: vec![],
            core: front,
        },
    };

    let mut topo = Topology {
        buyers,
        bots,
        edges,
        chains: [buyer_chain, bot_chain],
        checkouts: vec![],
        stores,
        stock_store: st(stock),
        order_store: st(order),
        payments: vec![],
        sagas: vec![],
        lbs: vec![],
        poolers: vec![],
        queues: vec![],
        workers: vec![],
        relays: vec![],
        reconcilers: vec![],
        expiry: None,
        faults: vec![],
        k8s: k8s::topo::build_topo(boxes, kinds, &links, &slot, &http, &target),
        front,
        box_ids: boxes.iter().map(|b| b.id.clone()).collect(),
        hop_ns,
    };
    for (i, b) in boxes.iter().enumerate() {
        match &b.config {
            BoxConfig::Checkout(cfg) => {
                let saga = first(i, Role::Saga);
                topo.checkouts.push(CheckoutTopo {
                    box_ix: i,
                    cfg: cfg.clone(),
                    store: st(stock),
                    payment: first(i, Role::PaymentProvider)
                        .or_else(|| saga.and_then(|s| first(s, Role::PaymentProvider)))
                        .map(slot_of),
                    saga: saga.map(|s| of_kind(Kind::OrderSaga).position(|x| x == s).unwrap()),
                    payment_retry: match &boxes[saga.unwrap_or(i)].config {
                        BoxConfig::OrderSaga(c) => c.retry.clone(),
                        _ => cfg.payment_retry.clone(),
                    },
                    db: checkout_db(i).map(st),
                    pooler: [
                        first(i, Role::OrderStore),
                        first(i, Role::StockStore).filter(|_| !kv_stock),
                    ]
                    .into_iter()
                    .flatten()
                    .find_map(pooler_of),
                    queue: first(i, Role::QueueProducer).map(slot_of),
                    lock_backend: first(i, Role::LockBackend).map(st),
                });
            }
            BoxConfig::OrderSaga(cfg) => topo.sagas.push(SagaTopo {
                box_ix: i,
                cfg: cfg.clone(),
            }),
            BoxConfig::Payment(c) => topo.payments.push((i, c.clone())),
            BoxConfig::LoadBalancer {
                algorithm,
                max_conn_per_backend,
                ..
            } => topo.lbs.push(LbTopo {
                box_ix: i,
                algorithm: *algorithm,
                max_conn: *max_conn_per_backend,
                targets: http[i].iter().flat_map(|&t| target(t)).collect(),
            }),
            BoxConfig::ConnectionPooler(cfg) => topo.poolers.push(PoolerTopo {
                box_ix: i,
                cfg: cfg.clone(),
                upstream: st(i),
            }),
            BoxConfig::QueueStream(cfg) => topo.queues.push(QueueTopo {
                box_ix: i,
                cfg: cfg.clone(),
            }),
            BoxConfig::Worker(cfg) => {
                let order_link = out(i, Role::OrderStore)[0];
                topo.workers.push(WorkerTopo {
                    box_ix: i,
                    cfg: cfg.clone(),
                    queue: slot[out(i, Role::QueueConsumer)[0]],
                    db: st(order_link),
                    pooler: pooler_of(order_link),
                    stock_store: first(i, Role::StockStore).map(st),
                    payment: first(i, Role::PaymentProvider).map(slot_of),
                });
            }
            BoxConfig::OutboxRelay(cfg) => {
                let source = out(i, Role::OutboxSource)[0];
                topo.relays.push(RelayTopo {
                    box_ix: i,
                    cfg: cfg.clone(),
                    source: st(source),
                    queue: slot[out(i, Role::QueueProducer)[0]],
                    pooler: pooler_of(source),
                });
            }
            BoxConfig::Reconciler(cfg) => topo.reconcilers.push(ReconcilerTopo {
                box_ix: i,
                cfg: cfg.clone(),
                stock_store: first(i, Role::StockStore).map(st),
                order_store: first(i, Role::OrderStore).map(st),
                payment: first(i, Role::PaymentProvider).map(slot_of),
            }),
            BoxConfig::ReservationExpiry(cfg) => {
                topo.expiry = Some(ExpiryTopo {
                    box_ix: i,
                    cfg: cfg.clone(),
                    order_store: st(out(i, Role::OrderStore)[0]),
                    stock_store: st(out(i, Role::StockStore)[0]),
                })
            }
            _ => {}
        }
    }
    topo.faults = p
        .scenario
        .faults
        .iter()
        .map(|f| {
            let targets = played(f.target);
            let stores = targets
                .iter()
                .filter_map(|&i| store_ix[resolve(i)])
                .collect();
            // the flow engine has no failover draw: an SQL failover is an outage of the mean of
            // its window (`AURORA_FAILOVER_MS`, `PG_FAILOVER_MS`)
            let window = targets
                .iter()
                .find_map(|&i| failover_window_ms(&boxes[i].config));
            let kind = match window {
                Some((lo, hi))
                    if engine == EngineKind::Flow && f.kind == FaultKind::Failover {} =>
                {
                    FaultKind::Down {
                        duration_ms: ((lo + hi) / 2) as u32,
                    }
                }
                _ => f.kind.clone(),
            };
            FaultTopo {
                fault: f.clone(),
                targets,
                at_ns: u64::from(f.at_ms) * 1_000_000,
                stores,
                kind,
            }
        })
        .collect();
    Ok(topo)
}
