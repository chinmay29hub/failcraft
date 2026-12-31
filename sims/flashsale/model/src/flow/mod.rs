//! The flow engine's FlashSale model (F1): a fixed-step, time-stepped fluid model. Every tick
//! is one event, so `events_processed` is the tick count and cancelling works like any run.
//! The virtual clock stays integer ns; `f64` is for the state inside a tick. The seed is not
//! read, so buckets and `sim_summary` never depend on it.

use failcraft_engine_core::{Ctx, Metrics, Model, SimTime, Traceable, fnv1a64, splitmix64};
use failcraft_schema::{BoxConfig, FaultKind, FlashSaleParams, Ident, SkuOutcome, StockStrategy};

mod async_sql;
mod client;
mod edge;
mod estimates;
mod faults;
mod k8s;
mod kv;
mod payment;
mod payment_expiry;
mod queue;
mod race;
mod server;
mod sql;
mod worker_sql;

use crate::metrics::Handles;
use crate::validate::Topology;
use client::Client;
use edge::Edge;
pub use estimates::{CHECK_REL, FAIRNESS_ABS};
use faults::Timeline;
pub use server::FlowFacts;
use server::Server;

/// Ticks a run may have; with the ladder below it is 200,000 ticks of at most 100 ms.
pub const MAX_FLOW_TICKS: u64 = 200_000;
pub const MAX_FLOW_DURATION_MS: u64 = 20_000_000;
pub const DT_LADDER_MS: [u64; 7] = [1, 2, 5, 10, 20, 50, 100];

/// The smallest ladder step that keeps the run within `MAX_FLOW_TICKS` ticks.
pub fn dt_ms(duration_ms: u64) -> u64 {
    DT_LADDER_MS
        .into_iter()
        .find(|dt| duration_ms.div_ceil(*dt) <= MAX_FLOW_TICKS)
        .unwrap_or(DT_LADDER_MS[DT_LADDER_MS.len() - 1])
}

#[derive(Clone, Copy, Debug)]
pub enum FlowEvent {
    /// Tick `k` covers `[k·dt, (k+1)·dt)`; `digest` hashes the state it started from.
    Tick { k: u32, digest: u64 },
}

impl Traceable for FlowEvent {
    fn trace_key(&self) -> u64 {
        let FlowEvent::Tick { k, digest } = *self;
        splitmix64(u64::from(k)) ^ digest
    }
}

/// The single place that lists which box kinds the flow engine models. No `_` arm: a new kind
/// in the schema fails to compile here until someone decides (ruling P5-9).
fn check_modeled_box(c: &BoxConfig) {
    let sql_strategy = |strategy: &StockStrategy| match strategy {
        StockStrategy::NaiveRmw {}
        | StockStrategy::SelectForUpdate {}
        | StockStrategy::Optimistic { .. }
        | StockStrategy::ConditionalUpdate {}
        | StockStrategy::GroupCommit { .. }
        | StockStrategy::RowPerUnit { .. }
        | StockStrategy::Bucketed { .. }
        | StockStrategy::LuaReservation {}
        | StockStrategy::KvDecr { .. }
        | StockStrategy::RedisLock { .. }
        | StockStrategy::AdvisoryLock { .. } => (),
    };
    match c {
        BoxConfig::Postgres(p) => sql_strategy(&p.strategy),
        BoxConfig::Mysql(p) => sql_strategy(&p.strategy),
        BoxConfig::DistributedSql(p) => sql_strategy(&p.strategy),
        BoxConfig::Nosql(p) => sql_strategy(&p.strategy),
        BoxConfig::Buyers {}
        | BoxConfig::LoadBalancer { .. }
        | BoxConfig::Payment(_)
        | BoxConfig::Checkout(_)
        | BoxConfig::ConnectionPooler(_)
        | BoxConfig::CacheKv(_)
        | BoxConfig::QueueStream(_)
        | BoxConfig::Worker(_)
        | BoxConfig::OutboxRelay(_)
        | BoxConfig::Reconciler(_)
        | BoxConfig::ReservationExpiry(_)
        | BoxConfig::OrderSaga(_)
        | BoxConfig::Cluster(_)
        | BoxConfig::Deployment(_)
        | BoxConfig::Autoscaler(_)
        | BoxConfig::HealthProbes(_)
        | BoxConfig::Gateway(_)
        | BoxConfig::ServiceMesh(_)
        | BoxConfig::Chaos(_)
        | BoxConfig::Bots {}
        | BoxConfig::BotFilter(_)
        | BoxConfig::Cdn(_)
        | BoxConfig::RateLimiter(_)
        | BoxConfig::WaitingRoom(_)
        | BoxConfig::Lottery(_) => (),
    }
}

/// Check the box models and fault kinds before building the Flow topology.
pub(crate) fn check_kinds(p: &FlashSaleParams) -> Result<(), String> {
    p.design
        .boxes
        .iter()
        .for_each(|b| check_modeled_box(&b.config));
    if p.scenario.faults.iter().any(|f| match f.target {
        failcraft_schema::Role::RatelimitBackend => false,
        failcraft_schema::Role::PaymentProvider => matches!(f.kind, FaultKind::Failover {}),
        failcraft_schema::Role::StockStore | failcraft_schema::Role::OrderStore => false,
        failcraft_schema::Role::QueueConsumer => !matches!(f.kind, FaultKind::Restart { .. }),
        _ => !matches!(f.kind, FaultKind::Failover {}),
    }) {
        return Err("scenario: no flow model for faults yet".into());
    }
    Ok(())
}

pub(crate) fn check_edge_routes(p: &FlashSaleParams, topo: &Topology) -> Result<(), String> {
    use crate::validate::EdgeCfg;

    let chain = &topo.chains[0];
    let bots = p.scenario.bots.as_ref().map(|_| &topo.chains[1]);
    let [draw, _] = draw_positions(topo);
    let routes = std::iter::once(chain).chain(bots);
    if bots.is_some_and(|route| route.core != chain.core) {
        return Err("design: Flow buyer and bot routes must share a checkout route".into());
    }
    let refresh = p.scenario.buyers.refresh.is_some();
    let timed_edge = tracks_edge_deadlines(topo);
    if !timed_edge
        && routes.clone().flat_map(|route| &route.hops).any(|&i| {
            matches!(topo.edges[i].cfg, EdgeCfg::BotFilter(_))
                || (bots.is_some() && matches!(topo.edges[i].cfg, EdgeCfg::Cdn(_)))
        })
    {
        return Err(
            "design: Flow bot and filter routes require a CDN before other edge boxes".into(),
        );
    }
    if refresh
        && !timed_edge
        && chain
            .hops
            .iter()
            .any(|&i| matches!(topo.edges[i].cfg, EdgeCfg::Cdn(_)))
    {
        return Err("scenario: a CDN on a Flow refresh route must be the first edge".into());
    }
    let room_count = chain
        .hops
        .iter()
        .filter(|&&i| matches!(topo.edges[i].cfg, EdgeCfg::WaitingRoom(_)))
        .count();
    if let Some(patience_ms) = p.scenario.buyers.patience_ms
        && p.scenario.buyers.retry.max_attempts > 1
        && (room_count > 1
            || chain.hops.iter().any(|&i| match &topo.edges[i].cfg {
                EdgeCfg::WaitingRoom(cfg) => !timed_edge && cfg.session_ms <= patience_ms,
                EdgeCfg::RateLimiter(cfg) => {
                    !timed_edge
                        && (cfg.algorithm == failcraft_schema::RateAlgorithm::LeakyBucket
                            || topo.edges[i].backend.is_some())
                }
                EdgeCfg::Cdn(_) | EdgeCfg::BotFilter(_) => !timed_edge,
                EdgeCfg::Lottery(_) => false,
            }))
    {
        return Err("scenario: flow retry patience requires a supported timed edge chain or immediate decisions with at most one waiting room whose session outlasts patience".into());
    }
    for (ix, e) in topo.edges.iter().enumerate() {
        if let EdgeCfg::RateLimiter(cfg) = &e.cfg {
            if cfg.algorithm == failcraft_schema::RateAlgorithm::LeakyBucket && !timed_edge {
                let max_wait_ns = 1_000_000_000u64
                    .div_ceil(u64::from(cfg.rate_per_s))
                    .saturating_mul(u64::from(cfg.burst));
                if max_wait_ns >= u64::from(p.scenario.buyers.timeout_ms) * crate::model::MS {
                    return Err(format!(
                        "{}: no flow model for a leaky bucket that can outwait the buyer deadline yet",
                        topo.box_ids[e.box_ix].as_str()
                    ));
                }
            }
            if chain.hops.contains(&ix)
                && room_count > 0
                && !timed_edge
                && (!matches!(cfg.scope, failcraft_schema::RateScope::PerClient {})
                    || edge::buyer_bucket_needs_tracking(cfg, &p.scenario, draw.is_some()))
            {
                return Err(format!(
                    "{}: rate limits with tracked room sessions require checkout deadline tracking",
                    topo.box_ids[e.box_ix].as_str()
                ));
            }
        }
    }
    for f in &topo.faults {
        if f.fault.target == failcraft_schema::Role::QueueConsumer
            && topo.workers.iter().enumerate().any(|(w, worker)| {
                f.targets.contains(&topo.queues[worker.queue].box_ix)
                    && ((worker.payment.is_some() && !queue::supports_paid_restart(topo, w))
                        || topo.k8s.managing_worker(w).is_some()
                        || topo
                            .workers
                            .iter()
                            .filter(|other| other.queue == worker.queue)
                            .count()
                            > 1)
            })
        {
            return Err(
                "scenario: no flow model for queue restarts with this worker configuration yet"
                    .into(),
            );
        }
        if matches!(
            f.fault.target,
            failcraft_schema::Role::StockStore | failcraft_schema::Role::OrderStore
        ) && !matches!(f.kind, FaultKind::Failover {})
        {
            let split_order_store = f.fault.target == failcraft_schema::Role::OrderStore
                && matches!(
                    topo.stores[topo.stock_store].cfg,
                    crate::validate::StoreCfg::CacheKv(_)
                );
            if split_order_store
                && (topo
                    .relays
                    .iter()
                    .any(|relay| relay.source == topo.order_store)
                    || topo.checkouts.iter().any(|checkout| {
                        checkout.db != Some(topo.order_store)
                            || checkout.queue.is_some()
                            || checkout.pooler.is_some()
                            || checkout.cfg.per_user_limit_check
                                != failcraft_schema::PerUserLimitCheck::None
                    }))
            {
                return Err(
                    "scenario: separate SQL order-store faults require direct checkout without per-user order checks"
                        .into(),
                );
            }
            if split_order_store
                && topo.checkouts.iter().any(|checkout| {
                    checkout.payment.is_some_and(|pay| {
                        let config = &topo.payments[pay].1;
                        !matches!(config.capture, failcraft_schema::Capture::Immediate {})
                            || !matches!(config.pending, failcraft_schema::PendingMode::Off {})
                            || !matches!(config.webhooks, failcraft_schema::Webhooks::Off {})
                            || config.error_prob > 0.0
                            || config.unknown_outcome_prob > 0.0
                            || config.rate_limit_per_s > 0
                            || !matches!(
                                checkout.cfg.retry.backoff,
                                failcraft_schema::Backoff::None {}
                                    | failcraft_schema::Backoff::Fixed { .. }
                                    | failcraft_schema::Backoff::Exponential { .. }
                            )
                            || topo.expiry.is_some()
                            || !topo.reconcilers.is_empty()
                    })
                })
            {
                return Err(
                    "scenario: paid separate SQL order-store faults require synchronous payments, no, fixed, or exponential SQL backoff, and no expiry or reconciliation"
                        .into(),
                );
            }
            if split_order_store
                && topo.checkouts.iter().enumerate().any(|(c, checkout)| {
                    (checkout.cfg.retry.max_attempts > 1 || checkout.payment.is_some())
                        && topo.k8s.managing(c).is_some()
                })
            {
                return Err(
                    "scenario: separate SQL order-store retries need stable checkout replicas"
                        .into(),
                );
            }
            let store = if split_order_store {
                topo.order_store
            } else {
                topo.stock_store
            };
            // an Aerospike AP `partition` is the one NoSQL fault the flow models (`sql::Split`)
            let partition = matches!(f.kind, FaultKind::Partition { .. });
            if matches!(
                topo.stores[store].cfg,
                crate::validate::StoreCfg::CacheKv(_)
            ) || (matches!(topo.stores[store].cfg, crate::validate::StoreCfg::Nosql(_))
                && !partition)
                || f.stores.is_empty()
                || f.stores.iter().any(|&target| target != store)
            {
                return Err("scenario: no flow model for faults on this store role yet".into());
            }
        }
        if matches!(
            f.fault.target,
            failcraft_schema::Role::StockStore | failcraft_schema::Role::OrderStore
        ) && matches!(
            f.kind,
            FaultKind::Down { .. }
                | FaultKind::Kill { .. }
                | FaultKind::Restart { .. }
                | FaultKind::Pause { .. }
        ) && (topo.workers.iter().enumerate().any(|(w, worker)| {
            (f.stores.contains(&worker.db)
                || worker
                    .stock_store
                    .is_some_and(|store| f.stores.contains(&store)))
                && !worker_sql::supports_worker(topo, w)
        }) || (!queue::supports_reconciler_sql(topo)
            && topo.reconcilers.iter().any(|r| {
                (r.cfg.repair_stock || r.cfg.repair_payments)
                    && r.order_store.is_some_and(|store| f.stores.contains(&store))
            }))
            || (topo.expiry.is_some() && !async_sql::supports_expiry(topo)))
        {
            return Err(
                "scenario: no flow model for SQL outages or pauses across asynchronous writers yet"
                    .into(),
            );
        }
        if f.fault.target == failcraft_schema::Role::RatelimitBackend
            && f.targets.iter().any(|&ix| {
                p.design.links.iter().any(|link| {
                    link.to == topo.box_ids[ix]
                        && link.role != failcraft_schema::Role::RatelimitBackend
                })
            })
        {
            return Err(
                "scenario: no flow model for backend faults targeting a shared dependency yet"
                    .into(),
            );
        }
        if f.fault.target == failcraft_schema::Role::PaymentProvider
            && !queue::supports_reconciler_sql(topo)
            && topo
                .reconcilers
                .iter()
                .filter(|r| r.cfg.repair_payments)
                .filter_map(|r| r.payment)
                .any(|pay| f.targets.contains(&topo.payments[pay].0))
        {
            return Err(
                "scenario: no flow model for payment faults with payment reconciliation yet".into(),
            );
        }
        if f.fault.target == failcraft_schema::Role::PaymentProvider
            && topo.workers.iter().any(|worker| {
                worker
                    .payment
                    .is_some_and(|pay| f.targets.contains(&topo.payments[pay].0))
                    && topo
                        .workers
                        .iter()
                        .filter(|other| other.queue == worker.queue)
                        .count()
                        > 1
            })
        {
            return Err("scenario: no flow model for payment faults with multiple worker groups on the same queue yet".into());
        }
    }
    Ok(())
}

fn draw_positions(topo: &Topology) -> [Option<usize>; 2] {
    topo.chains.each_ref().map(|chain| {
        chain
            .hops
            .iter()
            .position(|&ix| matches!(topo.edges[ix].cfg, crate::validate::EdgeCfg::Lottery(_)))
    })
}

fn tracks_edge_deadlines(topo: &Topology) -> bool {
    use crate::validate::EdgeCfg;
    let positions = draw_positions(topo);
    if positions.iter().any(Option::is_some) {
        return (topo.bots.is_some() && positions.iter().any(Option::is_none))
            || topo
                .chains
                .iter()
                .zip(positions)
                .any(|(chain, draw)| draw.is_some_and(|p| p + 1 < chain.hops.len()))
            || topo.chains.iter().flat_map(|chain| &chain.hops).any(|&i| {
                let edge = &topo.edges[i];
                edge.backend.is_some()
                    || matches!(
                        edge.cfg,
                        EdgeCfg::Cdn(_) | EdgeCfg::BotFilter(_) | EdgeCfg::WaitingRoom(_)
                    )
                    || matches!(&edge.cfg, EdgeCfg::RateLimiter(cfg)
                    if cfg.algorithm == failcraft_schema::RateAlgorithm::LeakyBucket)
            });
    }
    topo.chains.iter().all(|chain| {
        let hops = chain.hops.as_slice();
        let rest = match hops {
            [first, rest @ ..] if matches!(topo.edges[*first].cfg, EdgeCfg::Cdn(_)) => rest,
            _ => hops,
        };
        rest.iter().all(|&i| {
            matches!(
                topo.edges[i].cfg,
                EdgeCfg::RateLimiter(_) | EdgeCfg::WaitingRoom(_) | EdgeCfg::BotFilter(_)
            )
        })
    }) && topo.chains.iter().flat_map(|chain| &chain.hops).any(|&i| {
        let edge = &topo.edges[i];
        edge.backend.is_some()
            || match &edge.cfg {
                EdgeCfg::Cdn(_) | EdgeCfg::WaitingRoom(_) | EdgeCfg::BotFilter(_) => true,
                EdgeCfg::RateLimiter(cfg) => {
                    cfg.algorithm == failcraft_schema::RateAlgorithm::LeakyBucket
                }
                _ => false,
            }
    })
}

struct SkuState {
    id: Ident,
    initial: u64,
    /// Row value and truth, as masses.
    row: f64,
    truth: f64,
}

pub struct FlashSaleFlow {
    topo: Topology,
    dt_ns: u64,
    skus: Vec<SkuState>,
    /// Registered in `init`.
    h: Option<Handles>,
    /// Reused each tick for the digest input.
    scratch: Vec<u8>,
    bits: Vec<u64>,
    client: Client,
    edge: Edge,
    faults: Timeline,
    server: Server,
}

impl FlashSaleFlow {
    pub fn new(topo: Topology, p: FlashSaleParams, duration_ms: u64) -> FlashSaleFlow {
        let skus: Vec<SkuState> = p
            .scenario
            .skus
            .iter()
            .map(|s| SkuState {
                id: s.id.clone(),
                initial: s.stock,
                row: s.stock as f64,
                truth: s.stock as f64,
            })
            .collect();
        let scratch = Vec::with_capacity(skus.len() * 16);
        let dt = dt_ms(duration_ms);
        let dt_s = dt as f64 / 1e3;
        let total_ticks = duration_ms.div_ceil(dt) as usize;
        let retry_after = topo
            .edges
            .iter()
            .filter_map(|e| match &e.cfg {
                crate::validate::EdgeCfg::RateLimiter(cfg) => cfg.retry_after_ms,
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let client_horizon = client::horizon_ticks(&p.scenario, dt_s)
            .max(u64::from(retry_after).div_ceil(dt) as usize);
        let timed_edge = tracks_edge_deadlines(&topo);
        let edge = Edge::new(&topo, &p.scenario, dt * 1_000_000, total_ticks, timed_edge);
        let track_checkout_visits = (edge.tracks_buyer_visits()
            || edge.tracks_draw_checkout_visits())
            && (edge.tracks_room_tickets()
                || p.scenario.buyers.retry.max_attempts > 1
                || p.scenario
                    .buyers
                    .refresh
                    .as_ref()
                    .is_some_and(|refresh| refresh.max > 0));
        let timed_checkout = timed_edge || track_checkout_visits;
        let mut client = Client::new(
            &p.scenario,
            dt_s,
            client_horizon,
            total_ticks,
            timed_checkout,
        );
        client.core_hop_ns = topo.core_net_hops(0) * topo.hop_ns;
        if edge.has_room() {
            client.enable_room(edge.tracks_room_tickets());
        }
        if edge.draw_schedules_clicks() {
            client.draw_schedules_clicks();
        }
        if let Some(deadline) = edge.draw_entry_deadline() {
            client.track_draw_visits(deadline, track_checkout_visits);
        }
        if edge.tracks_buyer_visits() {
            client.track_buyer_visits();
        }
        let server = Server::new(
            &topo,
            &p.scenario,
            dt_s,
            total_ticks,
            timed_checkout,
            track_checkout_visits,
        );
        let faults = Timeline::new(&topo);
        FlashSaleFlow {
            topo,
            dt_ns: dt * 1_000_000,
            skus,
            h: None,
            scratch,
            bits: Vec::new(),
            client,
            edge,
            faults,
            server,
        }
    }

    /// The flow state the estimated checks read (SKU 0).
    pub fn facts(&self) -> &FlowFacts {
        self.server.facts()
    }

    /// Integrates tick `k`: the buyers send, the servers answer.
    fn step(&mut self, k: usize, m: &mut Metrics) {
        let h = self.h.as_ref().expect("init registers the handles");
        self.faults.step(k as u64 * self.dt_ns, &self.topo, m, h);
        let mut s = self.client.sends(k);
        self.server.refresh_queued(k, &mut self.client);
        let refresh = self.client.refreshes(k, m, h);
        if refresh.double_click > 0.0 {
            s.merge(refresh);
        }
        let s = self.edge.step(k, s, &mut self.client, &self.faults, m, h);
        self.server.step(
            k,
            s,
            &mut self.client,
            self.edge.verified_room_tickets(),
            &self.faults,
            m,
            h,
        );
        self.client.retry_metrics(k, m, h);
    }

    /// SKU 0's row and truth come from the server; the other SKUs are never sold (P2a).
    fn row_truth(&self, i: usize) -> (f64, f64) {
        let f = self.server.facts();
        if i == 0 {
            (f.row, f.truth)
        } else {
            (self.skus[i].row, self.skus[i].truth)
        }
    }

    fn set_gauges(&self, m: &mut Metrics) {
        let h = self.h.as_ref().expect("init registers the handles");
        for (i, h) in h.skus.iter().enumerate() {
            let (row, truth) = self.row_truth(i);
            m.set_gauge(h.stock_remaining, row);
            m.set_gauge(h.stock_true, truth);
            m.set_gauge(h.oversold, 0.0); // the oversell ledger arrives with the race windows
            if let Some(drift) = h.drift {
                m.set_gauge(drift, row - truth);
            }
        }
    }

    /// FNV-1a over the little-endian `f64` bits of the state vector, in a fixed order.
    fn digest(&mut self) -> u64 {
        self.bits.clear();
        for i in 0..self.skus.len() {
            let (row, truth) = self.row_truth(i);
            self.bits.extend([row.to_bits(), truth.to_bits()]);
        }
        self.server.state_bits(&mut self.bits);
        self.edge.state_bits(&mut self.bits);
        self.faults.state_bits(&mut self.bits);
        self.scratch.clear();
        for b in &self.bits {
            self.scratch.extend_from_slice(&b.to_le_bytes());
        }
        fnv1a64(&self.scratch)
    }
}

impl Model for FlashSaleFlow {
    type Event = FlowEvent;

    fn init(&mut self, ctx: &mut Ctx<FlowEvent>) {
        let ids: Vec<Ident> = self.skus.iter().map(|s| s.id.clone()).collect();
        self.h = Some(Handles::register(&mut ctx.metrics, &self.topo, &ids));
        self.set_gauges(&mut ctx.metrics);
        ctx.schedule_at(SimTime::ZERO, FlowEvent::Tick { k: 0, digest: 0 });
    }

    fn handle(&mut self, ctx: &mut Ctx<FlowEvent>, event: FlowEvent) {
        let FlowEvent::Tick { k, .. } = event;
        // compute the tick, record, digest, reschedule
        self.step(k as usize, &mut ctx.metrics);
        self.set_gauges(&mut ctx.metrics);
        let digest = self.digest();
        let k = k + 1;
        ctx.schedule_at(
            SimTime(u64::from(k) * self.dt_ns),
            FlowEvent::Tick { k, digest },
        );
    }

    fn sim_summary(&self) -> serde_json::Value {
        let mut summary = estimates::summary(
            self.facts(),
            self.client.winners(),
            self.client.latency(),
            &self.skus[0].id,
        );
        summary.k8s = self.server.k8s_summary();
        // the other SKUs are never sold (P2a)
        summary
            .skus
            .extend(self.skus.iter().enumerate().skip(1).map(|(i, s)| {
                let (row, truth) = self.row_truth(i);
                SkuOutcome {
                    id: s.id.clone(),
                    initial: s.initial,
                    confirmed: 0,
                    true_remaining: truth.round() as i64,
                    row_value: row.round() as i64,
                    cache_value: None,
                }
            }));
        serde_json::to_value(summary).expect("the summary serializes")
    }
}
