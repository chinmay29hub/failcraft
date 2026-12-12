//! FlashSale simulation: inventory contention under a flash-sale spike.

mod capabilities;
pub mod checks;
mod entities;
mod expiry;
pub mod fakepay;
mod faults;
pub mod flow;
mod k8s;
mod kv;
mod locks;
mod metrics;
mod model;
mod nosql;
mod outbox;
mod payment;
mod pooler;
pub mod queue;
pub mod real;
mod reconciler;
mod replica;
mod resources;
mod sql;
mod stock;
mod truth;
mod validate;
mod values;
mod worker;

use failcraft_engine_core::{Engine, EngineOptions};
use failcraft_schema::{BoxConfig, BoxSpec, EngineKind, FlashSaleParams, Link, RunRequest};
use serde::Deserialize;
use serde_json::Value;

pub use capabilities::{CAPABILITIES, Capability, capability};
pub use checks::WITNESS_CAP;
pub use kv::KvView;
pub use model::{
    Event, FlashSale, OutcomeCounts, PaymentView, PlannedBuyer, ScheduledBuyer, StockView,
    backoff_ns, buyer_schedule,
};
pub use outbox::RelayView;
pub use pooler::PoolerView;
pub use queue::QueueView;
pub use validate::{
    CheckoutTopo, DepTopo, ExpiryTopo, FaultTopo, GwTopo, K8sTopo, LbTopo, PoolerTopo, QueueTopo,
    ReconcilerTopo, RelayTopo, StoreCfg, StoreTopo, Target, Topology, WorkerTopo, validate,
};

pub const SIM_ID: &str = "flashsale";

/// Builds the engine from a request whose options the registry already validated
/// (`EngineOptions::from_request`); every other failure is an `Err` message.
pub fn build(
    req: &RunRequest,
    opts: EngineOptions,
    engine_version: &str,
) -> Result<Engine<FlashSale>, String> {
    if req.engine != EngineKind::Exact {
        return Err("engine must be \"exact\" for sim flashsale".into());
    }
    let (params, topo) = parse_and_validate(req)?;
    let end_ms = opts.end.as_ns() / model::MS;
    let gateway_factor = k8s::mesh::gateway_attempt_factor(&topo);
    let max_mesh = topo
        .k8s
        .meshes
        .iter()
        .map(|(_, m)| u64::from(m.retry.retries))
        .max()
        .unwrap_or(0);
    let child_bound = u64::from(params.scenario.buyers.count)
        .saturating_mul(u64::from(params.scenario.buyers.retry.max_attempts) + 1)
        .saturating_mul(gateway_factor)
        .saturating_mul(max_mesh + 1);
    let probe_bound: u64 = topo
        .k8s
        .deployments
        .iter()
        .map(|dep| {
            let Some(p_ix) = dep.probes else {
                return 0;
            };
            let pc = &topo.k8s.probes[p_ix].1;
            let per_pod: u64 = [&pc.liveness, &pc.readiness, &pc.startup]
                .into_iter()
                .filter(|p| p.enabled)
                .map(|p| end_ms.div_ceil(u64::from(p.period_ms)))
                .sum();
            u64::from(dep.max_pods).saturating_mul(per_pod)
        })
        .sum();
    if probe_bound.saturating_add(child_bound) > validate::MAX_ATTEMPTS_TOTAL {
        return Err("design: probes and retries exceed the attempt budget".into());
    }
    for b in &params.design.boxes {
        if let Some(kind) = match &b.config {
            BoxConfig::Autoscaler(c)
                if matches!(c.metric, failcraft_schema::ScaleMetric::QueueLag { .. }) =>
            {
                Some("autoscaler")
            }
            _ => None,
        } {
            return Err(format!(
                "{}: kind {kind} is not supported yet",
                b.id.as_str()
            ));
        }
    }
    let model = FlashSale::new(topo, params, req.seed);
    Ok(Engine::new(model, req.seed, SIM_ID, engine_version, opts))
}

/// Builds the flow engine from a request whose options the registry already validated. After
/// validation every box must have a flow model (`flow::check_kinds`).
pub fn build_flow(
    req: &RunRequest,
    opts: EngineOptions,
    engine_version: &str,
) -> Result<Engine<flow::FlashSaleFlow>, String> {
    if req.engine != EngineKind::Flow {
        return Err("engine must be \"flow\" for build_flow".into());
    }
    let (params, topo) = parse_and_validate(req)?;
    flow::check_kinds(&params)?;
    let model = flow::FlashSaleFlow::new(topo, params, req.duration_ms);
    Ok(Engine::new(model, req.seed, SIM_ID, engine_version, opts))
}

/// Flow duration cap, params parse, and design/scenario validation for `req.engine`.
/// Request options are the registry's concern (ruling P2a-10).
pub fn parse_and_validate(req: &RunRequest) -> Result<(FlashSaleParams, Topology), String> {
    if req.engine == EngineKind::Flow && req.duration_ms > flow::MAX_FLOW_DURATION_MS {
        return Err(format!(
            "duration_ms must be ≤ {} for the flow engine",
            flow::MAX_FLOW_DURATION_MS
        ));
    }
    name_item_errors(&req.params)?;
    let params: FlashSaleParams =
        serde_json::from_value(req.params.clone()).map_err(|e| format!("invalid params: {e}"))?;
    let topo = validate(&params, req.engine)?;
    Ok((params, topo))
}

/// Parses every box and link on its own first, so a serde error names the item: the box id
/// (`boxes[i]` when it has none) or `links[i]`.
fn name_item_errors(params: &Value) -> Result<(), String> {
    let design = &params["design"];
    for (i, b) in design["boxes"].as_array().into_iter().flatten().enumerate() {
        if let Err(e) = BoxSpec::deserialize(b) {
            let who = b["id"]
                .as_str()
                .map_or_else(|| format!("boxes[{i}]"), str::to_owned);
            return Err(format!("invalid params: {who}: {e}"));
        }
    }
    for (i, l) in design["links"].as_array().into_iter().flatten().enumerate() {
        Link::deserialize(l).map_err(|e| format!("invalid params: links[{i}]: {e}"))?;
    }
    Ok(())
}
