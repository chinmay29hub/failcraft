//! FlashSale simulation: inventory contention under a flash-sale spike.

mod entities;
mod locks;
mod model;
mod postgres;
mod resources;
mod validate;

use failcraft_engine_core::{Engine, EngineOptions};
use failcraft_schema::{EngineKind, FlashSaleParams, RunRequest};

pub use model::{Event, FlashSale, OutcomeCounts, StockView, backoff_ns};
pub use validate::{CAPABILITIES, Capability, CheckoutTopo, LbTopo, Target, Topology, validate};

pub const SIM_ID: &str = "flashsale";

/// Builds the engine from a request whose options the registry already validated
/// (`EngineOptions::from_request`); every other failure is an `Err` message.
pub fn build(
    req: &RunRequest,
    opts: EngineOptions,
    engine_version: &str,
) -> Result<Engine<FlashSale>, String> {
    let (params, topo) = parse_and_validate(req)?;
    // domain events and LB paths address boxes as u16
    if topo.box_ids.len() > usize::from(u16::MAX) {
        return Err(format!("design: at most {} boxes", u16::MAX));
    }
    let model = FlashSale::new(topo, params);
    Ok(Engine::new(model, req.seed, SIM_ID, engine_version, opts))
}

/// Engine check, params parse, then design/scenario validation. Request options are the
/// registry's concern (ruling P2a-10).
pub fn parse_and_validate(req: &RunRequest) -> Result<(FlashSaleParams, Topology), String> {
    if req.engine != EngineKind::Exact {
        return Err("engine must be \"exact\" for sim flashsale".into());
    }
    let params: FlashSaleParams =
        serde_json::from_value(req.params.clone()).map_err(|e| format!("invalid params: {e}"))?;
    let topo = validate(&params)?;
    Ok((params, topo))
}
