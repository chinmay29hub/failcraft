//! FlashSale simulation: inventory contention under a flash-sale spike.

mod capabilities;
pub mod checks;
mod edge;
mod entities;
mod expiry;
pub mod fakepay;
mod faults;
pub mod flow;
mod k8s;
mod kv;
mod lb;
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
mod traffic;
mod truth;
mod validate;
mod values;
mod worker;

use failcraft_engine_core::{Engine, EngineOptions};
use failcraft_schema::{BoxSpec, EngineKind, FlashSaleParams, Link, RunRequest};
use serde_json::{Value, json};

pub use capabilities::{CAPABILITIES, Capability, LB_CAPABILITIES, capability, lb_supports};
pub use checks::WITNESS_CAP;
pub use kv::KvView;
pub use model::{
    Event, FlashSale, OutcomeCounts, PaymentView, PlannedBuyer, ScheduledBuyer, StockView,
    backoff_ns, buyer_schedule,
};
pub use outbox::RelayView;
pub use pooler::PoolerView;
pub use queue::QueueView;
pub use traffic::{PlannedBot, bot_schedule};
pub use validate::{
    Chain, CheckoutTopo, DepTopo, EdgeCfg, EdgeTopo, ExpiryTopo, FaultTopo, GwTopo, K8sTopo,
    LbTopo, PoolerTopo, QueueTopo, ReconcilerTopo, RelayTopo, StoreCfg, StoreTopo, Target,
    Topology, WorkerTopo, validate,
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
    let mut model = FlashSale::new(topo, params, req.seed);
    if req.options.drain_ms > 0 {
        // Left at u64::MAX otherwise, so a run without a drain schedules nothing new.
        model.sends_end_ns = req.duration_ms.saturating_mul(model::MS);
    }
    Ok(Engine::new(model, req.seed, SIM_ID, engine_version, opts))
}

/// Builds the flow engine from a request whose options the registry already validated.
pub fn build_flow(
    req: &RunRequest,
    opts: EngineOptions,
    engine_version: &str,
) -> Result<Engine<flow::FlashSaleFlow>, String> {
    if req.engine != EngineKind::Flow {
        return Err("engine must be \"flow\" for build_flow".into());
    }
    let (params, topo) = parse_and_validate(req)?;
    let model = flow::FlashSaleFlow::new(topo, params, req.duration_ms);
    Ok(Engine::new(model, req.seed, SIM_ID, engine_version, opts))
}

/// Flow duration cap, params parse, and design/scenario validation for `req.engine`.
/// Request options are the registry's concern (ruling P2a-10).
pub fn parse_and_validate(req: &RunRequest) -> Result<(FlashSaleParams, Topology), String> {
    if req.engine == EngineKind::Flow && req.options.drain_ms > 0 {
        return Err("options.drain_ms works only with the exact engine".into());
    }
    if req.engine == EngineKind::Flow && req.duration_ms > flow::MAX_FLOW_DURATION_MS {
        return Err(format!(
            "duration_ms must be ≤ {} for the flow engine",
            flow::MAX_FLOW_DURATION_MS
        ));
    }
    name_item_errors(&req.params)?;
    let params = parse_params(&req.params)?;
    if req.engine == EngineKind::Flow {
        flow::check_kinds(&params)?;
    }
    let topo = validate(&params, req.engine)?;
    if req.engine == EngineKind::Flow {
        flow::check_edge_routes(&params, &topo)?;
    }
    Ok((params, topo))
}

/// Deserializes `v`; a serde error comes back as (JSON path of the offending field, message).
/// serde loses the path inside internally tagged / flattened enums (every box), so then the
/// field is found by probing: the one leaf that, set to a plausible value, makes `v` parse.
fn parse_at<T: serde::de::DeserializeOwned>(v: &Value) -> Result<T, (String, String)> {
    serde_path_to_error::deserialize(v).map_err(|e| {
        let path = e.path().to_string();
        let path = if path == "." {
            probe_field::<T>(v).unwrap_or_default()
        } else {
            path
        };
        (path, e.into_inner().to_string())
    })
}

fn probe_field<T: serde::de::DeserializeOwned>(v: &Value) -> Option<String> {
    fn leaves(v: &Value, ptr: String, out: &mut Vec<String>) {
        match v {
            Value::Object(m) => m.iter().for_each(|(k, c)| {
                leaves(
                    c,
                    format!("{ptr}/{}", k.replace('~', "~0").replace('/', "~1")),
                    out,
                )
            }),
            Value::Array(a) => a
                .iter()
                .enumerate()
                .for_each(|(i, c)| leaves(c, format!("{ptr}/{i}"), out)),
            _ => out.push(ptr),
        }
    }
    let mut all = Vec::new();
    leaves(v, String::new(), &mut all);
    all.into_iter()
        .find(|ptr| {
            [json!(0), json!(1), json!(true), Value::Null, json!("")]
                .into_iter()
                .any(|probe| {
                    let mut w = v.clone();
                    *w.pointer_mut(ptr).expect("leaf") = probe;
                    T::deserialize(&w).is_ok()
                })
        })
        .map(|ptr| {
            ptr[1..]
                .split('/')
                .fold(String::new(), |acc, seg| match seg.parse::<usize>() {
                    Ok(i) => format!("{acc}[{i}]"),
                    Err(_) if acc.is_empty() => seg.to_owned(),
                    Err(_) => format!("{acc}.{seg}"),
                })
        })
}

fn parse_params(params: &Value) -> Result<FlashSaleParams, String> {
    parse_at(params).map_err(|(path, msg)| {
        let at = if path.is_empty() {
            String::new()
        } else {
            format!("{path}: ")
        };
        format!("invalid params: {at}{msg}")
    })
}

/// Parses every box and link on its own first, so a serde error names the item: the box id
/// (`boxes[i]` when it has none) or `links[i]`, then the field path inside it.
fn name_item_errors(params: &Value) -> Result<(), String> {
    let design = &params["design"];
    let at = |who: &str, (path, msg): (String, String)| {
        let field = if path.is_empty() {
            String::new()
        } else {
            format!("{path}: ")
        };
        format!("invalid params: {who}: {field}{msg}")
    };
    for (i, b) in design["boxes"].as_array().into_iter().flatten().enumerate() {
        if let Err(e) = parse_at::<BoxSpec>(b) {
            let who = b["id"]
                .as_str()
                .map_or_else(|| format!("boxes[{i}]"), str::to_owned);
            return Err(at(&who, e));
        }
    }
    for (i, l) in design["links"].as_array().into_iter().flatten().enumerate() {
        parse_at::<Link>(l).map_err(|e| at(&format!("links[{i}]"), e))?;
    }
    Ok(())
}
