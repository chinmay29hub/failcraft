//! The capability matrix: which stock strategies and isolation levels each store kind (or
//! flavor) supports. Each row cites the vendor page that justifies it.

use failcraft_schema::{Isolation, LbAlgorithm, LbTech};

use crate::validate::{Kind, StoreCfg};

/// What a store kind, or one of its flavors, supports.
pub struct Capability {
    pub(crate) kind: Kind,
    flavor: Option<&'static str>,
    pub strategies: &'static [&'static str],
    /// Empty for kinds without an isolation setting (nosql, cache_kv).
    pub isolations: &'static [Isolation],
    pub source: &'static str,
}

impl Capability {
    pub fn kind_name(&self) -> &'static str {
        self.kind.name()
    }
    pub fn flavor_name(&self) -> Option<&'static str> {
        self.flavor
    }
    /// The name validation messages use: the flavor when the row has one.
    pub(crate) fn name(&self) -> &'static str {
        self.flavor.unwrap_or(self.kind.name())
    }
}

const ALL_ISOLATIONS: &[Isolation] = &[
    Isolation::ReadCommitted,
    Isolation::RepeatableRead,
    Isolation::Serializable,
];
const SQL_STRATEGIES: &[&str] = &[
    "naive_rmw",
    "select_for_update",
    "optimistic",
    "conditional_update",
    "group_commit",
    "row_per_unit",
    "bucketed",
    "redis_lock",
];
const POSTGRES_STRATEGIES: &[&str] = &[
    "naive_rmw",
    "select_for_update",
    "optimistic",
    "conditional_update",
    "group_commit",
    "row_per_unit",
    "bucketed",
    "redis_lock",
    "advisory_lock",
];
const NOSQL_STRATEGIES: &[&str] = &["naive_rmw", "optimistic", "conditional_update", "bucketed"];
const SCRIPTED_KV_STRATEGIES: &[&str] = &["lua_reservation", "kv_decr"];

const fn row(
    kind: Kind,
    flavor: Option<&'static str>,
    strategies: &'static [&'static str],
    isolations: &'static [Isolation],
    source: &'static str,
) -> Capability {
    Capability {
        kind,
        flavor,
        strategies,
        isolations,
        source,
    }
}

pub const CAPABILITIES: &[Capability] = &[
    row(
        Kind::Postgres,
        None,
        POSTGRES_STRATEGIES,
        ALL_ISOLATIONS,
        "https://www.postgresql.org/docs/current/explicit-locking.html",
    ),
    row(
        Kind::Mysql,
        None,
        SQL_STRATEGIES,
        ALL_ISOLATIONS,
        "https://dev.mysql.com/doc/refman/8.4/en/innodb-transaction-isolation-levels.html",
    ),
    row(
        Kind::DistributedSql,
        Some("yugabyte"),
        SQL_STRATEGIES,
        ALL_ISOLATIONS,
        "https://docs.yugabyte.com/stable/architecture/transactions/concurrency-control/",
    ),
    // TiDB rejects SERIALIZABLE (error 8048) and supports only NOWAIT, not SKIP LOCKED.
    row(
        Kind::DistributedSql,
        Some("tidb"),
        &[
            "naive_rmw",
            "select_for_update",
            "optimistic",
            "conditional_update",
            "group_commit",
            "bucketed",
            "redis_lock",
        ],
        &[Isolation::ReadCommitted, Isolation::RepeatableRead],
        "https://docs.pingcap.com/tidb/stable/transaction-isolation-levels",
    ),
    row(
        Kind::DistributedSql,
        Some("vitess"),
        &[
            "naive_rmw",
            "select_for_update",
            "optimistic",
            "conditional_update",
        ],
        &[Isolation::ReadCommitted, Isolation::RepeatableRead],
        "https://vitess.io/docs/reference/features/",
    ),
    row(
        Kind::DistributedSql,
        Some("cockroachdb"),
        &[
            "naive_rmw",
            "select_for_update",
            "optimistic",
            "conditional_update",
        ],
        &[Isolation::Serializable],
        "https://www.cockroachlabs.com/docs/stable/transactions#isolation-levels",
    ),
    row(
        Kind::DistributedSql,
        Some("aurora"),
        POSTGRES_STRATEGIES,
        ALL_ISOLATIONS,
        "https://docs.aws.amazon.com/AmazonRDS/latest/AuroraUserGuide/Aurora.AuroraPostgreSQL.html",
    ),
    row(
        Kind::DistributedSql,
        Some("aurora_dsql"),
        &["optimistic", "conditional_update", "select_for_update"],
        &[Isolation::RepeatableRead],
        "https://docs.aws.amazon.com/aurora-dsql/latest/userguide/working-with-concurrency-control.html",
    ),
    row(
        Kind::DistributedSql,
        Some("spanner"),
        &[
            "naive_rmw",
            "select_for_update",
            "optimistic",
            "conditional_update",
        ],
        &[Isolation::Serializable],
        "https://cloud.google.com/spanner/docs/transactions",
    ),
    row(
        Kind::Nosql,
        Some("aerospike_ap"),
        &["conditional_update"],
        &[],
        "https://aerospike.com/docs/server/guide/consistency",
    ),
    row(
        Kind::Nosql,
        Some("dynamodb"),
        NOSQL_STRATEGIES,
        &[],
        "https://docs.aws.amazon.com/amazondynamodb/latest/developerguide/Expressions.ConditionExpressions.html",
    ),
    row(
        Kind::Nosql,
        Some("cassandra_lwt"),
        NOSQL_STRATEGIES,
        &[],
        "https://cassandra.apache.org/doc/latest/cassandra/developing/cql/dml.html",
    ),
    row(
        Kind::CacheKv,
        Some("valkey"),
        SCRIPTED_KV_STRATEGIES,
        &[],
        "https://valkey.io/commands/eval/",
    ),
    row(
        Kind::CacheKv,
        Some("redis"),
        SCRIPTED_KV_STRATEGIES,
        &[],
        "https://redis.io/docs/latest/commands/eval/",
    ),
    // No server-side scripting; `decr` clamps at 0.
    row(
        Kind::CacheKv,
        Some("memcached"),
        &["kv_decr"],
        &[],
        "https://docs.memcached.org/protocols/meta/",
    ),
];

/// The flavor row when one exists, else the kind row.
pub fn capability(cfg: &StoreCfg) -> &'static Capability {
    let (kind, flavor) = (cfg.kind(), cfg.flavor_name());
    CAPABILITIES
        .iter()
        .find(|c| c.kind == kind && c.flavor == flavor)
        .or_else(|| {
            CAPABILITIES
                .iter()
                .find(|c| c.kind == kind && c.flavor.is_none())
        })
        .expect("CAPABILITIES has a row for every store kind")
}

use LbAlgorithm::{Ewma, LeastConn, P2c, PeakEwma, RingHash, RoundRobin};

/// Which balancing algorithms each load-balancer software offers, and whether it has a
/// per-backend connection cap (`maxconn`). `peak_ewma` has no real software: it is model only,
/// so every tech accepts it (real mode reports it as simulation only).
pub const LB_CAPABILITIES: &[(LbTech, &[LbAlgorithm], bool, &str)] = &[
    (
        LbTech::Nginx,
        &[RoundRobin, LeastConn, P2c, RingHash],
        false,
        "https://nginx.org/en/docs/http/ngx_http_upstream_module.html",
    ),
    (
        LbTech::Haproxy,
        &[RoundRobin, LeastConn, P2c, RingHash],
        true,
        "https://docs.haproxy.org/3.2/configuration.html#4-balance",
    ),
    (
        LbTech::Envoy,
        &[RoundRobin, P2c, RingHash],
        false,
        "https://www.envoyproxy.io/docs/envoy/latest/intro/arch_overview/upstream/load_balancing/load_balancers",
    ),
    (
        LbTech::Traefik,
        &[RoundRobin, P2c],
        false,
        "https://doc.traefik.io/traefik/routing/services/",
    ),
    (
        LbTech::Apisix,
        &[RoundRobin, LeastConn, RingHash, Ewma],
        false,
        "https://apisix.apache.org/docs/apisix/terminology/upstream/",
    ),
];

/// Whether `tech` offers `alg`, and whether it supports `max_conn_per_backend`.
pub fn lb_supports(tech: LbTech, alg: LbAlgorithm) -> (bool, bool) {
    let (_, algs, cap, _) = LB_CAPABILITIES
        .iter()
        .find(|r| r.0 == tech)
        .expect("a row per LbTech");
    (alg == PeakEwma || algs.contains(&alg), *cap)
}
