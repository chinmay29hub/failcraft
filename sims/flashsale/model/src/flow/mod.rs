//! The flow engine's FlashSale model (F1): a fixed-step, time-stepped fluid model. Every tick
//! is one event, so `events_processed` is the tick count and cancelling works like any run.
//! The virtual clock stays integer ns; `f64` is for the state inside a tick. The seed is not
//! read, so buckets and `sim_summary` never depend on it.

use failcraft_engine_core::{Ctx, Metrics, Model, SimTime, Traceable, fnv1a64, splitmix64};
use failcraft_schema::{
    Backoff, BoxConfig, DsqlFlavor, FaultKind, FlashSaleParams, Ident, SkuOutcome, StockStrategy,
};

mod client;
mod estimates;
mod payment;
mod race;
mod server;
mod sql;

use crate::metrics::Handles;
use crate::validate::Topology;
use client::Client;
pub use estimates::{CHECK_REL, FAIRNESS_ABS};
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
fn kind_flow_arm(id: &Ident, c: &BoxConfig) -> Result<(), String> {
    let none = |kind: &str| {
        Err(format!(
            "{}: no flow model for kind {kind} yet",
            id.as_str()
        ))
    };
    let no_strategy = |tag: &str| {
        Err(format!(
            "{}: no flow model for strategy {tag} yet",
            id.as_str()
        ))
    };
    let sql_strategy = |strategy: &StockStrategy| match strategy {
        StockStrategy::NaiveRmw {}
        | StockStrategy::SelectForUpdate {}
        | StockStrategy::Optimistic { .. }
        | StockStrategy::ConditionalUpdate {}
        | StockStrategy::GroupCommit { .. } => Ok(()),
        StockStrategy::RowPerUnit { .. } => no_strategy("row_per_unit"),
        StockStrategy::Bucketed { .. } => no_strategy("bucketed"),
        StockStrategy::LuaReservation {} => no_strategy("lua_reservation"),
        StockStrategy::KvDecr {} => no_strategy("kv_decr"),
        StockStrategy::RedisLock { .. } => no_strategy("redis_lock"),
        StockStrategy::AdvisoryLock { .. } => no_strategy("advisory_lock"),
    };
    match c {
        BoxConfig::Buyers {} | BoxConfig::LoadBalancer { .. } | BoxConfig::Payment(_) => Ok(()),
        BoxConfig::Checkout(c) => {
            if c.reject_before_start {
                Err(format!(
                    "{}: no flow model for reject_before_start yet",
                    id.as_str()
                ))
            } else {
                Ok(())
            }
        }
        BoxConfig::Postgres(p) => sql_strategy(&p.strategy),
        BoxConfig::Mysql(p) => sql_strategy(&p.strategy),
        BoxConfig::DistributedSql(p) => match p.flavor {
            DsqlFlavor::Yugabyte { .. } => sql_strategy(&p.strategy),
            DsqlFlavor::Tidb { .. } => Err(format!(
                "{}: no flow model for the TiDB timestamp service yet",
                id.as_str()
            )),
        },
        BoxConfig::Nosql(_) => none("nosql"),
        BoxConfig::ConnectionPooler(_) => none("connection_pooler"),
        BoxConfig::CacheKv(_) => none("cache_kv"),
        BoxConfig::QueueStream(_) => none("queue_stream"),
        BoxConfig::Worker(_) => none("worker"),
        BoxConfig::OutboxRelay(_) => none("outbox_relay"),
        BoxConfig::Reconciler(_) => none("reconciler"),
        BoxConfig::ReservationExpiry(_) => none("reservation_expiry"),
        BoxConfig::Cluster(_) => none("cluster"),
        BoxConfig::Deployment(_) => none("deployment"),
        BoxConfig::Autoscaler(_) => none("autoscaler"),
        BoxConfig::HealthProbes(_) => none("health_probes"),
        BoxConfig::Gateway(_) => none("gateway"),
        BoxConfig::ServiceMesh(_) => none("service_mesh"),
        BoxConfig::Chaos(_) => none("chaos"),
        BoxConfig::Bots {} => none("bots"),
        BoxConfig::Cdn(_) => none("cdn"),
        BoxConfig::BotFilter(_) => none("bot_filter"),
        BoxConfig::RateLimiter(_) => none("rate_limiter"),
        BoxConfig::WaitingRoom(_) => none("waiting_room"),
        BoxConfig::Lottery(_) => none("lottery"),
    }
}

/// `kind_flow_arm` over every box, in design order: the first unmodelled kind is the error.
pub(crate) fn check_kinds(p: &FlashSaleParams) -> Result<(), String> {
    p.design
        .boxes
        .iter()
        .try_for_each(|b| kind_flow_arm(&b.id, &b.config))?;
    if p.scenario.sale.is_some() {
        return Err("scenario: no flow model for sale yet".into());
    }
    if p.scenario.bots.is_some() {
        return Err("scenario: no flow model for bots yet".into());
    }
    if p.scenario.buyers.refresh.is_some() {
        return Err("scenario: no flow model for refresh yet".into());
    }
    if p.scenario.buyers.patience_ms.is_some() {
        return Err("scenario: no flow model for patience_ms yet".into());
    }
    if p.scenario
        .faults
        .iter()
        .any(|f| !matches!(f.kind, FaultKind::Failover {}))
    {
        return Err("scenario: no flow model for faults yet".into());
    }
    if matches!(
        p.scenario.buyers.retry.backoff,
        Backoff::DecorrelatedJitter { .. }
    ) {
        return Err("scenario: no flow model for decorrelated_jitter yet".into());
    }
    Ok(())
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
        let client = Client::new(
            &p.scenario,
            dt_s,
            client::horizon_ticks(&p.scenario, dt_s),
            total_ticks,
        );
        let server = Server::new(&topo, &p.scenario, dt_s, total_ticks);
        FlashSaleFlow {
            topo,
            dt_ns: dt * 1_000_000,
            skus,
            h: None,
            scratch,
            bits: Vec::new(),
            client,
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
        let s = self.client.sends(k);
        self.server.step(k, s, &mut self.client, m, h);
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
