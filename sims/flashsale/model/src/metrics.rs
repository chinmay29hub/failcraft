//! Metric handles, registered once in `init`. This is the only place metric IDs are formatted.

use failcraft_engine_core::{CounterId, GaugeId, HistId, Metrics, metric_id};
use failcraft_schema::{Broker, Ident, OutboxMode, Replication};

use crate::entities::Outcome;
use crate::k8s::K8sHandles;
use crate::validate::{StoreCfg, Topology};

/// Client outcomes; checkouts use the first five (ruling P2b-11: `pending` is buyers only).
const OUTCOMES: [&str; 7] = [
    "ok",
    "sold_out",
    "payment_failed",
    "limit_exceeded",
    "error",
    "timeout",
    "pending",
];
/// Index of `timeout` in `OUTCOMES`: a client timeout, buyers only (no `Outcome` variant).
pub(crate) const TIMEOUT: usize = 5;
const ERROR_CODES: [&str; 12] = [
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
];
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
pub(crate) const FENCING: usize = 7;
pub(crate) const NO_ENDPOINTS: usize = 8;
#[allow(dead_code)]
pub(crate) const RESET: usize = 9;
#[allow(dead_code)]
pub(crate) const OVERFLOW: usize = 10;
#[allow(dead_code)]
pub(crate) const GATEWAY_TIMEOUT: usize = 11;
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
    }
}

pub(crate) struct CheckoutHandles {
    pub requests: [CounterId; 5],
    pub errors: [CounterId; 12],
    pub retries: CounterId,
    pub queue_depth: GaugeId,
    pub pool_wait: HistId,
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
}

/// D13/D21 counters of a `cache_kv` store.
pub(crate) struct KvHandles {
    /// `requests_total{box=<kv>,outcome=reserved}`: stock commands that took a unit.
    pub reserved: CounterId,
    /// `requests_total{box=<kv>,outcome=sold_out}`.
    pub sold_out: CounterId,
    /// `failover_lost_writes_total{box}`.
    pub lost_writes: CounterId,
}

/// D10: registered only for poolers, so a design without one has none of these gauges (D1).
pub(crate) struct PoolerHandles {
    pub pool_wait: HistId,
    pub server_connections: GaugeId,
    pub client_connections: GaugeId,
}

pub(crate) struct SkuHandles {
    pub confirmed: CounterId,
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
    pub errors: [CounterId; 12],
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
pub(crate) struct Handles {
    pub buyers: [CounterId; 7],
    pub buyer_retries: CounterId,
    pub buyer_latency: HistId,
    pub lb_forwarded: Vec<CounterId>,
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
    /// D13/D20: `reconciled_total{box=<reconciler>,kind=stock|confirm|cancel|refund}`.
    pub reconcilers: Vec<[CounterId; 4]>,
    pub k8s: Option<K8sHandles>,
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
        let b = id(topo.buyers);
        let buyers = counters(m, b, &OUTCOMES);
        let buyer_retries = m.counter(&metric_id("retries_total", &[("box", b)]));
        let buyer_latency = m.histogram(&metric_id("latency_ns", &[("box", b)]));
        let lb_forwarded = topo
            .lbs
            .iter()
            .map(|lb| counters(m, id(lb.box_ix), &["forwarded"])[0])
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
                    requests: counters(m, b, &OUTCOMES[..5])
                        .try_into()
                        .expect("5 outcomes"),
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
            .map(|s| {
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
                let replica_lag = matches!(s.cfg.replication(), Replication::Async { .. })
                    .then(|| gauge("replica_lag_ns"));
                let kv = matches!(s.cfg, StoreCfg::CacheKv(_)).then(|| {
                    let [reserved, sold_out] = counters(m, b, &["reserved", "sold_out"])[..] else {
                        unreachable!("two outcomes")
                    };
                    KvHandles {
                        reserved,
                        sold_out,
                        lost_writes: m
                            .counter(&metric_id("failover_lost_writes_total", &[("box", b)])),
                    }
                });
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
        let kv_stock = matches!(topo.stores[topo.stock_store].cfg, StoreCfg::CacheKv(_));
        let skus = sku_ids
            .iter()
            .map(|s| {
                let l = [("sku", s.as_str())];
                SkuHandles {
                    confirmed: m.counter(&metric_id("orders_confirmed_total", &l)),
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
            buyers: buyers.try_into().expect("7 outcomes"),
            buyer_retries,
            buyer_latency,
            lb_forwarded,
            checkouts,
            stores,
            payments,
            webhooks,
            poolers,
            queues,
            workers,
            relays,
            expiry,
            reconcilers,
            k8s,
            skus,
        }
    }
}
