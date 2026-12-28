//! Metric handles, registered once in `init`. This is the only place metric IDs are formatted.

use failcraft_engine_core::{CounterId, GaugeId, HistId, Metrics, metric_id};
use failcraft_schema::{Broker, FaultKind, Ident, OutboxMode, Role, StockStrategy};

use crate::entities::Outcome;
use crate::k8s::K8sHandles;
use crate::validate::{EdgeCfg, StoreCfg, Topology};

/// Client outcomes; checkouts use the first 5 plus `blocked`/`not_started` (ruling P2b-11).
const OUTCOMES: [&str; 12] = [
    "ok",
    "sold_out",
    "payment_failed",
    "limit_exceeded",
    "error",
    "timeout",
    "pending",
    "throttled",
    "blocked",
    "not_selected",
    "not_started",
    "entered",
];
/// Index of `timeout` in `OUTCOMES`: a client timeout, buyers only (no `Outcome` variant).
pub(crate) const TIMEOUT: usize = 5;
const ERROR_CODES: [&str; 14] = [
    "40001",
    "timeout",
    "too_many_clients",
    "unique_violation",
    "deadlock",
    "throttled",
    "cas_timeout",
    "fencing",
    "no_endpoints",
    "reset",
    "overflow",
    "gateway_timeout",
    "unavailable",
    "bad_release",
];
pub(crate) const ERROR_CODE_COUNT: usize = ERROR_CODES.len();
/// Indexes into `ERROR_CODES`.
pub(crate) const SERIALIZATION: usize = 0;
pub(crate) const DB_TIMEOUT: usize = 1;
pub(crate) const TOO_MANY_CLIENTS: usize = 2;
pub(crate) const UNIQUE_VIOLATION: usize = 3;
pub(crate) const DEADLOCK: usize = 4;
/// D9: DynamoDB found no token for the item.
pub(crate) const THROTTLED: usize = 5;
/// D9: a Cassandra CAS did not start within `cas_timeout_ms` (unknown outcome).
pub(crate) const CAS_TIMEOUT: usize = 6;
/// D12: a stock statement carried a fencing token below the row's highest.
/// Stand-in index for the optional `hot_row` counter (Vitess's tablet hot-row gate).
pub(crate) const HOT_ROW: usize = usize::MAX;
pub(crate) const FENCING: usize = 7;
pub(crate) const NO_ENDPOINTS: usize = 8;
pub(crate) const RESET: usize = 9;
pub(crate) const OVERFLOW: usize = 10;
pub(crate) const GATEWAY_TIMEOUT: usize = 11;
pub(crate) const UNAVAILABLE: usize = 12;
/// A request the new version of a canary or blue-green rollout answered with a 5xx.
pub(crate) const BAD_RELEASE: usize = 13;
/// Payment-box outcomes. `captured` and `failed` count every capture and decline the provider
/// makes (settles, late authorizations and delayed captures included); `timeout` counts callers
/// giving up on a reply; D15 adds a stored 500 (`error`), a 429, a dropped reply, a 202, a
/// refund and a replayed call.
const PAYMENT: [&str; 9] = [
    "captured",
    "failed",
    "timeout",
    "error",
    "rate_limited",
    "unknown",
    "pending",
    "refunded",
    "replay",
];
pub(crate) const CAPTURED: usize = 0;
pub(crate) const FAILED: usize = 1;
pub(crate) const PAY_TIMEOUT: usize = 2;
pub(crate) const PAY_ERROR: usize = 3;
pub(crate) const RATE_LIMITED: usize = 4;
pub(crate) const UNKNOWN: usize = 5;
pub(crate) const PENDING: usize = 6;
pub(crate) const REFUNDED: usize = 7;
pub(crate) const REPLAY: usize = 8;

/// Index of `o` in `OUTCOMES`.
pub(crate) fn outcome_ix(o: Outcome) -> usize {
    match o {
        Outcome::Ok => 0,
        Outcome::SoldOut => 1,
        Outcome::PaymentFailed => 2,
        Outcome::LimitExceeded => 3,
        Outcome::Error => 4,
        Outcome::Pending => 6,
        Outcome::Throttled { .. } => 7,
        Outcome::Blocked => 8,
        Outcome::NotSelected => 9,
        Outcome::NotStarted => 10,
        Outcome::Entered => 11,
    }
}

pub(crate) struct CheckoutHandles {
    pub requests: [CounterId; 7],
    pub errors: [CounterId; ERROR_CODE_COUNT],
    /// `errors_total{code="hot_row_protection"}`, registered only with a Vitess store.
    pub hot_row: Option<CounterId>,
    pub retries: CounterId,
    pub queue_depth: GaugeId,
    pub pool_wait: HistId,
}

pub(crate) fn checkout_outcome_ix(o: Outcome) -> Option<usize> {
    match o {
        Outcome::Ok => Some(0),
        Outcome::SoldOut => Some(1),
        Outcome::PaymentFailed => Some(2),
        Outcome::LimitExceeded => Some(3),
        Outcome::Error => Some(4),
        Outcome::Blocked => Some(5),
        Outcome::NotStarted => Some(6),
        _ => None,
    }
}

pub(crate) struct StoreHandles {
    pub commit: CounterId,
    pub abort: CounterId,
    pub lock_waits: CounterId,
    pub queue_depth: GaugeId,
    pub db_connections: GaugeId,
    pub cpu_busy: GaugeId,
    /// `lock_wait_ns`, per SKU.
    pub lock_wait: Vec<HistId>,
    /// D7: `batch_size`, recorded only by group commit.
    pub batch_size: HistId,
    /// D11: `replica_lag_ns`, registered only with replication (D1).
    pub replica_lag: Option<GaugeId>,
    /// D13/D21: `cache_kv` stores only.
    pub kv: Option<KvHandles>,
    /// `failover_lost_writes_total{box}` of a replicated Postgres store a `failover` targets.
    pub lost_writes: Option<CounterId>,
}

/// D13/D21 counters of a `cache_kv` store.
pub(crate) struct KvHandles {
    /// `requests_total{box=<kv>,outcome=reserved}`: stock commands that took a unit.
    pub reserved: CounterId,
    /// `requests_total{box=<kv>,outcome=sold_out}`.
    pub sold_out: CounterId,
    /// `failover_lost_writes_total{box}`.
    pub lost_writes: CounterId,
    /// `kv_ops_total{box,cmd,outcome}`: stock commands the kv server ran, stock store only.
    pub ops: Option<KvOps>,
}

/// `cmd` is `reserve` (`lua_reservation`) or `decr` (`kv_decr`). `incr` and `set_stock` are
/// `outcome=ok`: compensating, restore and reconciler writes.
pub(crate) struct KvOps {
    pub reserved: CounterId,
    pub sold_out: CounterId,
    pub incr: CounterId,
    pub set_stock: CounterId,
}

/// D10: registered only for poolers, so a design without one has none of these gauges (D1).
pub(crate) struct PoolerHandles {
    pub pool_wait: HistId,
    pub server_connections: GaugeId,
    pub client_connections: GaugeId,
}

pub(crate) struct SkuHandles {
    pub confirmed: CounterId,
    pub bot_confirmed: CounterId,
    pub stock_remaining: GaugeId,
    pub stock_true: GaugeId,
    pub oversold: GaugeId,
    /// D13: `stock_drift{sku}` (kv value − truth), registered only for a kv stock store (D1).
    pub drift: Option<GaugeId>,
}

const WORKER_OUTCOMES: [&str; 4] = ["ok", "failed", "duplicate", "poison"];
pub(crate) const WORKER_OK: usize = 0;
pub(crate) const WORKER_FAILED: usize = 1;
pub(crate) const WORKER_DUPLICATE: usize = 2;
pub(crate) const WORKER_POISON: usize = 3;

const RECON_KINDS: [&str; 4] = ["stock", "confirm", "cancel", "refund"];
pub(crate) const RECON_STOCK: usize = 0;
pub(crate) const RECON_CONFIRM: usize = 1;
pub(crate) const RECON_CANCEL: usize = 2;
pub(crate) const RECON_REFUND: usize = 3;

/// D16/D23: queue gauges and counters, registered only for queue boxes.
pub(crate) struct QueueHandles {
    pub queue_depth: GaugeId,
    pub inflight: GaugeId,
    pub consumer_lag: Option<GaugeId>,
    pub published: CounterId,
    pub redeliveries: CounterId,
    pub dead_letters: CounterId,
    pub rebalances: CounterId,
}

/// D18/D23: worker counters and latency histogram, registered only for worker boxes.
pub(crate) struct WorkerHandles {
    pub requests: [CounterId; 4],
    pub errors: [CounterId; ERROR_CODE_COUNT],
    /// `errors_total{code="hot_row_protection"}`, registered only with a Vitess store.
    pub hot_row: Option<CounterId>,
    pub crashes: CounterId,
    pub latency: HistId,
}

/// D19/D23: outbox relay gauges and counter, registered only for relay boxes.
pub(crate) struct RelayHandles {
    pub published: CounterId,
    pub outbox_pending: GaugeId,
    pub wal_retained_rows: Option<GaugeId>,
}

/// Per-box handles, indexed by buyers / LB / checkout / store / payment / queue / worker / relay
/// index in the topology.
#[derive(Clone, Copy)]
pub(crate) struct BotFilterHandles {
    pub requests: [CounterId; 4],
    pub blocked_human: CounterId,
    pub blocked_bot: CounterId,
    pub abandoned: CounterId,
}

#[derive(Clone, Copy)]
pub(crate) struct RateLimiterHandles {
    pub allowed: CounterId,
    pub delayed: CounterId,
    pub throttled: CounterId,
    pub backend_errors: CounterId,
    pub delay_ns: HistId,
}

#[derive(Clone, Copy)]
pub(crate) struct WaitingRoomHandles {
    pub queue_depth: GaugeId,
    pub active_sessions: GaugeId,
    pub overshoot: GaugeId,
    pub admitted: CounterId,
    pub sessions_expired: CounterId,
    pub wait_ns: HistId,
}

#[derive(Clone, Copy)]
pub(crate) struct LotteryHandles {
    pub requests: [CounterId; 4], // entered, pass, not_selected, token_expired
    pub entries: CounterId,
    pub issued_human: CounterId,
    pub issued_bot: CounterId,
    pub losers: CounterId,
}

#[derive(Clone, Copy)]
pub(crate) struct CdnHandles {
    pub requests: [CounterId; 5], // hit, stale, miss, collapsed, pass
    pub origin_fetches: CounterId,
    pub queue_depth: GaugeId,
}

#[derive(Clone, Copy)]
pub(crate) enum EdgeHandles {
    Cdn(CdnHandles),
    BotFilter(BotFilterHandles),
    RateLimiter(RateLimiterHandles),
    WaitingRoom(WaitingRoomHandles),
    Lottery(LotteryHandles),
}

pub(crate) struct Handles {
    pub buyers: [CounterId; 12],
    pub bots: Option<[CounterId; 12]>,
    pub buyer_retries: CounterId,
    pub buyer_abandoned: CounterId,
    pub buyer_refreshes: CounterId,
    pub buyer_latency: HistId,
    pub edges: Vec<EdgeHandles>,
    pub lb_forwarded: Vec<CounterId>,
    /// `queue_depth{box=<lb>}`, only for an LB with `max_conn_per_backend`.
    pub lb_queue: Vec<Option<GaugeId>>,
    pub checkouts: Vec<CheckoutHandles>,
    pub stores: Vec<StoreHandles>,
    pub payments: Vec<[CounterId; 9]>,
    /// D15: `webhooks_total{box=<pay>}`, per payment box.
    pub webhooks: Vec<CounterId>,
    pub poolers: Vec<PoolerHandles>,
    pub queues: Vec<QueueHandles>,
    pub workers: Vec<WorkerHandles>,
    pub relays: Vec<RelayHandles>,
    /// D20: `expired_total{box=<expiry>}`, registered only with a `reservation_expiry` box.
    pub expiry: Option<CounterId>,
    /// `retries_total` and `compensations_total` of each `order_saga` box: payment retries run,
    /// and orders it cancelled (stock restored).
    pub sagas: Vec<[CounterId; 2]>,
    /// `task_queue_backlog` and `activity_slots_busy` of each `order_saga` with `slots`.
    pub saga_queues: Vec<Option<[GaugeId; 2]>>,
    /// D13/D20: `reconciled_total{box=<reconciler>,kind=stock|confirm|cancel|refund}`.
    pub reconcilers: Vec<[CounterId; 4]>,
    pub k8s: Option<K8sHandles>,
    pub faults: Vec<Option<GaugeId>>,
    pub skus: Vec<SkuHandles>,
}

impl Handles {
    /// Registers every metric and sets every gauge to 0 (`init` then sets the stock gauges).
    pub(crate) fn register(m: &mut Metrics, topo: &Topology, sku_ids: &[Ident]) -> Handles {
        let id = |ix: usize| topo.box_ids[ix].as_str();
        let counters = |m: &mut Metrics, b: &str, names: &[&str]| {
            names
                .iter()
                .map(|o| m.counter(&metric_id("requests_total", &[("box", b), ("outcome", o)])))
                .collect::<Vec<_>>()
        };
        let vitess = topo.stores.iter().any(|s| crate::sql::hot_row_gate(&s.cfg));
        let hot_row = |m: &mut Metrics, b: &str| {
            vitess.then(|| {
                m.counter(&metric_id(
                    "errors_total",
                    &[("box", b), ("code", "hot_row_protection")],
                ))
            })
        };
        let b = id(topo.buyers);
        let buyers = counters(m, b, &OUTCOMES);
        let bots = topo.bots.map(|bot_ix| {
            counters(m, id(bot_ix), &OUTCOMES)
                .try_into()
                .expect("12 outcomes")
        });
        let buyer_retries = m.counter(&metric_id("retries_total", &[("box", b)]));
        let buyer_abandoned = m.counter(&metric_id("abandoned_total", &[("box", b)]));
        let buyer_refreshes = m.counter(&metric_id("refreshes_total", &[("box", b)]));
        let buyer_latency = m.histogram(&metric_id("latency_ns", &[("box", b)]));
        let edges = topo
            .edges
            .iter()
            .map(|e| {
                let b = id(e.box_ix);
                match &e.cfg {
                    EdgeCfg::Cdn(_) => {
                        let [hit, stale, miss, collapsed, pass] =
                            counters(m, b, &["hit", "stale", "miss", "collapsed", "pass"])[..]
                        else {
                            unreachable!("five cdn outcomes")
                        };
                        let queue_depth = m.gauge(&metric_id("queue_depth", &[("box", b)]));
                        m.set_gauge(queue_depth, 0.0);
                        EdgeHandles::Cdn(CdnHandles {
                            requests: [hit, stale, miss, collapsed, pass],
                            origin_fetches: m
                                .counter(&metric_id("origin_fetches_total", &[("box", b)])),
                            queue_depth,
                        })
                    }
                    EdgeCfg::BotFilter(_) => {
                        let [pass, deny, challenge, tarpit] =
                            counters(m, b, &["pass", "deny", "challenge", "tarpit"])[..]
                        else {
                            unreachable!("four bot filter outcomes")
                        };
                        EdgeHandles::BotFilter(BotFilterHandles {
                            requests: [pass, deny, challenge, tarpit],
                            blocked_human: m.counter(&metric_id(
                                "blocked_total",
                                &[("box", b), ("who", "human")],
                            )),
                            blocked_bot: m.counter(&metric_id(
                                "blocked_total",
                                &[("box", b), ("who", "bot")],
                            )),
                            abandoned: m.counter(&metric_id("abandoned_total", &[("box", b)])),
                        })
                    }
                    EdgeCfg::RateLimiter(_) => {
                        let [allowed, delayed, throttled] =
                            counters(m, b, &["allowed", "delayed", "throttled"])[..]
                        else {
                            unreachable!("three rate limiter outcomes")
                        };
                        EdgeHandles::RateLimiter(RateLimiterHandles {
                            allowed,
                            delayed,
                            throttled,
                            backend_errors: m
                                .counter(&metric_id("backend_errors_total", &[("box", b)])),
                            delay_ns: m.histogram(&metric_id("delay_ns", &[("box", b)])),
                        })
                    }
                    EdgeCfg::WaitingRoom(_) => {
                        let mut gauge = |name: &str| {
                            let g = m.gauge(&metric_id(name, &[("box", b)]));
                            m.set_gauge(g, 0.0);
                            g
                        };
                        EdgeHandles::WaitingRoom(WaitingRoomHandles {
                            queue_depth: gauge("queue_depth"),
                            active_sessions: gauge("active_sessions"),
                            overshoot: gauge("overshoot"),
                            admitted: m.counter(&metric_id("admitted_total", &[("box", b)])),
                            sessions_expired: m
                                .counter(&metric_id("sessions_expired_total", &[("box", b)])),
                            wait_ns: m.histogram(&metric_id("wait_ns", &[("box", b)])),
                        })
                    }
                    EdgeCfg::Lottery(_) => {
                        let [entered, pass, not_selected, token_expired] = counters(
                            m,
                            b,
                            &["entered", "pass", "not_selected", "token_expired"],
                        )[..] else {
                            unreachable!("four lottery outcomes")
                        };
                        EdgeHandles::Lottery(LotteryHandles {
                            requests: [entered, pass, not_selected, token_expired],
                            entries: m.counter(&metric_id("entries_total", &[("box", b)])),
                            issued_human: m.counter(&metric_id(
                                "tokens_issued_total",
                                &[("box", b), ("who", "human")],
                            )),
                            issued_bot: m.counter(&metric_id(
                                "tokens_issued_total",
                                &[("box", b), ("who", "bot")],
                            )),
                            losers: m.counter(&metric_id("losers_total", &[("box", b)])),
                        })
                    }
                }
            })
            .collect();
        let lb_forwarded = topo
            .lbs
            .iter()
            .map(|lb| counters(m, id(lb.box_ix), &["forwarded"])[0])
            .collect();
        let lb_queue = topo
            .lbs
            .iter()
            .map(|lb| {
                lb.max_conn.map(|_| {
                    let g = m.gauge(&metric_id("queue_depth", &[("box", id(lb.box_ix))]));
                    m.set_gauge(g, 0.0);
                    g
                })
            })
            .collect();
        let checkouts = topo
            .checkouts
            .iter()
            .map(|c| {
                let b = id(c.box_ix);
                let errors = ERROR_CODES.map(|code| {
                    m.counter(&metric_id("errors_total", &[("box", b), ("code", code)]))
                });
                let queue_depth = m.gauge(&metric_id("queue_depth", &[("box", b)]));
                m.set_gauge(queue_depth, 0.0);
                CheckoutHandles {
                    hot_row: hot_row(m, b),
                    requests: counters(
                        m,
                        b,
                        &[
                            "ok",
                            "sold_out",
                            "payment_failed",
                            "limit_exceeded",
                            "error",
                            "blocked",
                            "not_started",
                        ],
                    )
                    .try_into()
                    .expect("7 outcomes"),
                    errors,
                    retries: m.counter(&metric_id("retries_total", &[("box", b)])),
                    queue_depth,
                    pool_wait: m.histogram(&metric_id("pool_wait_ns", &[("box", b)])),
                }
            })
            .collect();
        let stores = topo
            .stores
            .iter()
            .enumerate()
            .map(|(si, s)| {
                let b = id(s.box_ix);
                let mut gauge = |name: &str| {
                    let g = m.gauge(&metric_id(name, &[("box", b)]));
                    m.set_gauge(g, 0.0);
                    g
                };
                let (queue_depth, db_connections, cpu_busy) = (
                    gauge("queue_depth"),
                    gauge("db_connections"),
                    gauge("cpu_busy"),
                );
                let replica_lag = s
                    .cfg
                    .replication()
                    .parts()
                    .is_some()
                    .then(|| gauge("replica_lag_ns"));
                let kv = matches!(s.cfg, StoreCfg::CacheKv(_)).then(|| {
                    let [reserved, sold_out] = counters(m, b, &["reserved", "sold_out"])[..] else {
                        unreachable!("two outcomes")
                    };
                    let mut ops_id = |cmd: &str, outcome: &str| {
                        m.counter(&metric_id(
                            "kv_ops_total",
                            &[("box", b), ("cmd", cmd), ("outcome", outcome)],
                        ))
                    };
                    let ops = (si == topo.stock_store).then(|| {
                        let cmd = match s.cfg.strategy() {
                            StockStrategy::KvDecr { .. } => "decr",
                            _ => "reserve",
                        };
                        KvOps {
                            reserved: ops_id(cmd, "reserved"),
                            sold_out: ops_id(cmd, "sold_out"),
                            incr: ops_id("incr", "ok"),
                            set_stock: ops_id("set_stock", "ok"),
                        }
                    });
                    KvHandles {
                        ops,
                        reserved,
                        sold_out,
                        lost_writes: m
                            .counter(&metric_id("failover_lost_writes_total", &[("box", b)])),
                    }
                });
                let lost_writes = (matches!(s.cfg, StoreCfg::Postgres(_))
                    && s.cfg.replication().parts().is_some()
                    && topo
                        .faults
                        .iter()
                        .any(|f| f.fault.kind == FaultKind::Failover {} && f.stores.contains(&si)))
                .then(|| m.counter(&metric_id("failover_lost_writes_total", &[("box", b)])));
                StoreHandles {
                    commit: m.counter(&metric_id(
                        "requests_total",
                        &[("box", b), ("outcome", "commit")],
                    )),
                    abort: m.counter(&metric_id(
                        "requests_total",
                        &[("box", b), ("outcome", "abort")],
                    )),
                    lock_waits: m.counter(&metric_id("lock_waits_total", &[("box", b)])),
                    queue_depth,
                    db_connections,
                    cpu_busy,
                    lock_wait: sku_ids
                        .iter()
                        .map(|s| {
                            m.histogram(&metric_id(
                                "lock_wait_ns",
                                &[("box", b), ("sku", s.as_str())],
                            ))
                        })
                        .collect(),
                    batch_size: m.histogram(&metric_id("batch_size", &[("box", b)])),
                    replica_lag,
                    kv,
                    lost_writes,
                }
            })
            .collect();
        let payments = topo
            .payments
            .iter()
            .map(|(ix, _)| {
                counters(m, id(*ix), &PAYMENT)
                    .try_into()
                    .expect("9 outcomes")
            })
            .collect();
        let webhooks = topo
            .payments
            .iter()
            .map(|(ix, _)| m.counter(&metric_id("webhooks_total", &[("box", id(*ix))])))
            .collect();
        let poolers = topo
            .poolers
            .iter()
            .map(|p| {
                let b = id(p.box_ix);
                let mut gauge = |name: &str| {
                    let g = m.gauge(&metric_id(name, &[("box", b)]));
                    m.set_gauge(g, 0.0);
                    g
                };
                let (server_connections, client_connections) =
                    (gauge("server_connections"), gauge("client_connections"));
                PoolerHandles {
                    pool_wait: m.histogram(&metric_id("pool_wait_ns", &[("box", b)])),
                    server_connections,
                    client_connections,
                }
            })
            .collect();
        let queues = topo
            .queues
            .iter()
            .map(|q| {
                let b = id(q.box_ix);
                let mut gauge = |name: &str| {
                    let g = m.gauge(&metric_id(name, &[("box", b)]));
                    m.set_gauge(g, 0.0);
                    g
                };
                QueueHandles {
                    queue_depth: gauge("queue_depth"),
                    inflight: gauge("inflight"),
                    consumer_lag: matches!(q.cfg.broker, Broker::Kafka { .. })
                        .then(|| gauge("consumer_lag")),
                    published: m.counter(&metric_id("published_total", &[("box", b)])),
                    redeliveries: m.counter(&metric_id("redeliveries_total", &[("box", b)])),
                    dead_letters: m.counter(&metric_id("dead_letters_total", &[("box", b)])),
                    rebalances: m.counter(&metric_id("rebalances_total", &[("box", b)])),
                }
            })
            .collect();
        let workers = topo
            .workers
            .iter()
            .map(|w| {
                let b = id(w.box_ix);
                let errors = ERROR_CODES.map(|code| {
                    m.counter(&metric_id("errors_total", &[("box", b), ("code", code)]))
                });
                WorkerHandles {
                    hot_row: hot_row(m, b),
                    requests: counters(m, b, &WORKER_OUTCOMES)
                        .try_into()
                        .expect("4 worker outcomes"),
                    errors,
                    crashes: m.counter(&metric_id("crashes_total", &[("box", b)])),
                    latency: m.histogram(&metric_id("latency_ns", &[("box", b)])),
                }
            })
            .collect();
        let relays = topo
            .relays
            .iter()
            .map(|r| {
                let b = id(r.box_ix);
                let published = m.counter(&metric_id("published_total", &[("box", b)]));
                let mut gauge = |name: &str| {
                    let g = m.gauge(&metric_id(name, &[("box", b)]));
                    m.set_gauge(g, 0.0);
                    g
                };
                RelayHandles {
                    published,
                    outbox_pending: gauge("outbox_pending"),
                    wal_retained_rows: matches!(r.cfg.mode, OutboxMode::Cdc { .. })
                        .then(|| gauge("wal_retained_rows")),
                }
            })
            .collect();
        let expiry = topo
            .expiry
            .as_ref()
            .map(|e| m.counter(&metric_id("expired_total", &[("box", id(e.box_ix))])));
        let sagas = topo
            .sagas
            .iter()
            .map(|g| {
                let l = [("box", id(g.box_ix))];
                ["retries_total", "compensations_total"].map(|n| m.counter(&metric_id(n, &l)))
            })
            .collect();
        let saga_queues = topo
            .sagas
            .iter()
            .map(|g| {
                g.cfg.slots.map(|_| {
                    let l = [("box", id(g.box_ix))];
                    ["task_queue_backlog", "activity_slots_busy"].map(|n| {
                        let gauge = m.gauge(&metric_id(n, &l));
                        m.set_gauge(gauge, 0.0);
                        gauge
                    })
                })
            })
            .collect();
        let reconcilers = topo
            .reconcilers
            .iter()
            .map(|r| {
                let b = id(r.box_ix);
                RECON_KINDS.map(|kind| {
                    m.counter(&metric_id(
                        "reconciled_total",
                        &[("box", b), ("kind", kind)],
                    ))
                })
            })
            .collect();
        let k8s = K8sHandles::register(m, topo);
        let faults = topo
            .faults
            .iter()
            .map(|f| {
                let kind = match f.kind {
                    FaultKind::Latency { .. } => "latency",
                    FaultKind::Down { .. } => "down",
                    FaultKind::Pause { .. } => "pause",
                    FaultKind::Kill { .. } => "kill",
                    FaultKind::Restart { .. } => "restart",
                    FaultKind::Partition { .. } => "partition",
                    FaultKind::Failover {} => return None,
                };
                let role = match f.fault.target {
                    Role::StockStore => "stock_store",
                    Role::OrderStore => "order_store",
                    Role::PaymentProvider => "payment_provider",
                    Role::RatelimitBackend => "ratelimit_backend",
                    Role::QueueConsumer => "queue_consumer",
                    _ => "unknown",
                };
                let g = m.gauge(&metric_id(
                    "fault_active",
                    &[("kind", kind), ("role", role)],
                ));
                m.set_gauge(g, 0.0);
                Some(g)
            })
            .collect();
        let kv_stock = matches!(topo.stores[topo.stock_store].cfg, StoreCfg::CacheKv(_));
        let skus = sku_ids
            .iter()
            .map(|s| {
                let l = [("sku", s.as_str())];
                SkuHandles {
                    confirmed: m.counter(&metric_id("orders_confirmed_total", &l)),
                    bot_confirmed: m.counter(&metric_id("bot_orders_confirmed_total", &l)),
                    stock_remaining: m.gauge(&metric_id("stock_remaining", &l)),
                    stock_true: m.gauge(&metric_id("stock_true", &l)),
                    oversold: m.gauge(&metric_id("oversold_units", &l)),
                    drift: kv_stock.then(|| {
                        let g = m.gauge(&metric_id("stock_drift", &l));
                        m.set_gauge(g, 0.0);
                        g
                    }),
                }
            })
            .collect();
        Handles {
            buyers: buyers.try_into().expect("12 outcomes"),
            bots,
            buyer_retries,
            buyer_abandoned,
            buyer_refreshes,
            buyer_latency,
            edges,
            lb_forwarded,
            lb_queue,
            checkouts,
            stores,
            payments,
            webhooks,
            poolers,
            queues,
            workers,
            relays,
            expiry,
            sagas,
            saga_queues,
            reconcilers,
            k8s,
            faults,
            skus,
        }
    }
}
