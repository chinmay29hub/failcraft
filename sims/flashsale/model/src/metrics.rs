//! Metric handles, registered once in `init`. This is the only place metric IDs are formatted.

use failcraft_engine_core::{CounterId, GaugeId, HistId, Metrics, metric_id};
use failcraft_schema::{Ident, Replication};

use crate::entities::Outcome;
use crate::validate::Topology;

/// Client outcomes; checkouts use the first five.
const OUTCOMES: [&str; 6] = [
    "ok",
    "sold_out",
    "payment_failed",
    "limit_exceeded",
    "error",
    "timeout",
];
/// Index of `timeout` in `OUTCOMES`: a client timeout, buyers only (no `Outcome` variant).
pub(crate) const TIMEOUT: usize = 5;
const ERROR_CODES: [&str; 8] = [
    "40001",
    "timeout",
    "too_many_clients",
    "unique_violation",
    "deadlock",
    "throttled",
    "cas_timeout",
    "fencing",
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
const PAYMENT: [&str; 3] = ["captured", "failed", "timeout"];
pub(crate) const CAPTURED: usize = 0;
pub(crate) const FAILED: usize = 1;
pub(crate) const PAY_TIMEOUT: usize = 2;

/// Index of `o` in `OUTCOMES`.
pub(crate) fn outcome_ix(o: Outcome) -> usize {
    match o {
        Outcome::Ok => 0,
        Outcome::SoldOut => 1,
        Outcome::PaymentFailed => 2,
        Outcome::LimitExceeded => 3,
        Outcome::Error => 4,
    }
}

pub(crate) struct CheckoutHandles {
    pub requests: [CounterId; 5],
    pub errors: [CounterId; 8],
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
}

/// Per-box handles, indexed by buyers / LB / checkout / store / payment index in the topology.
pub(crate) struct Handles {
    pub buyers: [CounterId; 6],
    pub buyer_retries: CounterId,
    pub buyer_latency: HistId,
    pub lb_forwarded: Vec<CounterId>,
    pub checkouts: Vec<CheckoutHandles>,
    pub stores: Vec<StoreHandles>,
    pub payments: Vec<[CounterId; 3]>,
    pub poolers: Vec<PoolerHandles>,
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
                }
            })
            .collect();
        let payments = topo
            .payments
            .iter()
            .map(|(ix, _)| {
                counters(m, id(*ix), &PAYMENT)
                    .try_into()
                    .expect("3 outcomes")
            })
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
        let skus = sku_ids
            .iter()
            .map(|s| {
                let l = [("sku", s.as_str())];
                SkuHandles {
                    confirmed: m.counter(&metric_id("orders_confirmed_total", &l)),
                    stock_remaining: m.gauge(&metric_id("stock_remaining", &l)),
                    stock_true: m.gauge(&metric_id("stock_true", &l)),
                    oversold: m.gauge(&metric_id("oversold_units", &l)),
                }
            })
            .collect();
        Handles {
            buyers: buyers.try_into().expect("6 outcomes"),
            buyer_retries,
            buyer_latency,
            lb_forwarded,
            checkouts,
            stores,
            payments,
            poolers,
            skus,
        }
    }
}
