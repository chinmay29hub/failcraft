//! The capability matrix: which stock strategies and isolation levels each store kind (or
//! flavor) supports. Each row cites the vendor page that justifies it.

use failcraft_schema::Isolation;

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
        &[
            "naive_rmw",
            "select_for_update",
            "optimistic",
            "conditional_update",
            "group_commit",
            "row_per_unit",
            "bucketed",
            "redis_lock",
            "advisory_lock",
        ],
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
