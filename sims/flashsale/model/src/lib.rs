//! FlashSale simulation: inventory contention under a flash-sale spike.

mod capabilities;
pub mod checks;
mod entities;
pub mod flow;
mod kv;
mod locks;
mod metrics;
mod model;
mod nosql;
mod pooler;
pub mod real;
mod replica;
mod resources;
mod sql;
mod stock;
mod truth;
mod validate;
mod values;

use failcraft_engine_core::{Engine, EngineOptions};
use failcraft_schema::{BoxSpec, EngineKind, FlashSaleParams, Link, RunRequest};
use serde::Deserialize;
use serde_json::Value;

pub use capabilities::{CAPABILITIES, Capability, capability};
pub use checks::WITNESS_CAP;
pub use model::{
    Event, FlashSale, OutcomeCounts, PaymentView, PlannedBuyer, ScheduledBuyer, StockView,
    backoff_ns, buyer_schedule,
};
pub use pooler::PoolerView;
pub use validate::{
    CheckoutTopo, ExpiryTopo, FaultTopo, LbTopo, PoolerTopo, QueueTopo, ReconcilerTopo, RelayTopo,
    StoreCfg, StoreTopo, Target, Topology, WorkerTopo, validate,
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

/// Flow duration cap, params parse, design/scenario validation for `req.engine`, then (exact
/// only) the `MODELLED` gate (ruling P2b-4) and the kv stock gate (Task 14 removes it).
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
    if req.engine == EngineKind::Exact {
        validate::check_modelled(&params)?;
        let stock = &topo.stores[topo.stock_store];
        if matches!(stock.cfg, StoreCfg::CacheKv(_)) {
            return Err(format!(
                "{}: cache_kv as a stock store is not modelled yet",
                topo.box_ids[stock.box_ix].as_str()
            ));
        }
    }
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
