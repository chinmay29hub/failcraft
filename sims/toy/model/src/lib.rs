//! M/M/1 toy simulation: Poisson arrivals, one server, FIFO. Service is exponential unless
//! `service_dist` picks another distribution (M/G/1).
//! Exists to validate the engine against queueing theory and to pin goldens.

use failcraft_engine_core::{
    CounterId, Ctx, Engine, EngineOptions, GaugeId, HistId, Model, SampleNs, Traceable,
    Xoshiro256PlusPlus, metric_id,
};
use failcraft_schema::{Dist, EngineKind, RunRequest, ToyParams};
use serde_json::{Value, json};
use std::collections::VecDeque;

pub const SIM_ID: &str = "toy.single-queue";

#[derive(Clone, Copy, Debug)]
pub enum Event {
    Arrival,
    Departure,
}

/// Kind-only keys are enough here: with one FIFO server, the order of arrivals and departures
/// alone decides which customer every event belongs to, so no two entities can swap outcomes
/// without changing the trace. Models with competing entities must key by entity.
impl Traceable for Event {
    fn trace_key(&self) -> u64 {
        match self {
            Event::Arrival => 1,
            Event::Departure => 2,
        }
    }
}

pub struct SingleQueue {
    interarrival: Dist,
    service: Dist,
    /// Arrival times of customers in the system; the front one is in service.
    in_system: VecDeque<u64>,
    served: u64,
    total_time_ns: u128,
    /// Created in `init`, where the context is available.
    run: Option<Run>,
}

/// Owned RNG streams and metric handles of one run.
struct Run {
    arrivals: Xoshiro256PlusPlus,
    service: Xoshiro256PlusPlus,
    depth: GaugeId,
    served: CounterId,
    latency: HistId,
}

fn mean_ns(name: &str, rate: f64) -> Result<u64, String> {
    if !rate.is_finite() || rate <= 0.0 {
        return Err(format!("{name} must be finite and > 0, got {rate}"));
    }
    let m = (1e9 / rate).round() as u64;
    if m == 0 {
        return Err(format!("{name} too high: mean must be at least 1 ns"));
    }
    Ok(m)
}

impl SingleQueue {
    pub fn new(p: &ToyParams) -> Result<Self, String> {
        let service = match &p.service_dist {
            Some(d) => d.clone(),
            None => Dist::Exponential {
                mean_ns: mean_ns("service_rate_per_s", p.service_rate_per_s)?,
            },
        };
        Ok(Self {
            interarrival: Dist::Exponential {
                mean_ns: mean_ns("arrival_rate_per_s", p.arrival_rate_per_s)?,
            },
            service,
            in_system: VecDeque::new(),
            served: 0,
            total_time_ns: 0,
            run: None,
        })
    }
}

impl Model for SingleQueue {
    type Event = Event;

    fn init(&mut self, ctx: &mut Ctx<Event>) {
        let mut run = Run {
            arrivals: ctx.stream("arrivals"),
            service: ctx.stream("service"),
            depth: ctx.metrics.gauge(&metric_id("queue_depth", &[])),
            served: ctx
                .metrics
                .counter(&metric_id("requests_total", &[("outcome", "served")])),
            latency: ctx.metrics.histogram(&metric_id("latency_ns", &[])),
        };
        let d = self.interarrival.sample_ns(&mut run.arrivals);
        ctx.schedule_in(d, Event::Arrival);
        self.run = Some(run);
    }

    fn handle(&mut self, ctx: &mut Ctx<Event>, event: Event) {
        let run = self.run.as_mut().expect("init runs before handle");
        match event {
            Event::Arrival => {
                let d = self.interarrival.sample_ns(&mut run.arrivals);
                ctx.schedule_in(d, Event::Arrival);
                self.in_system.push_back(ctx.now().as_ns());
                if self.in_system.len() == 1 {
                    let d = self.service.sample_ns(&mut run.service);
                    ctx.schedule_in(d, Event::Departure);
                }
            }
            Event::Departure => {
                let arrived = self
                    .in_system
                    .pop_front()
                    .expect("departure with empty system");
                let latency = ctx.now().as_ns() - arrived;
                self.served += 1;
                self.total_time_ns += u128::from(latency);
                ctx.metrics.inc(run.served, 1);
                ctx.metrics.observe_ns(run.latency, latency);
                if !self.in_system.is_empty() {
                    let d = self.service.sample_ns(&mut run.service);
                    ctx.schedule_in(d, Event::Departure);
                }
            }
        }
        let waiting = self.in_system.len().saturating_sub(1);
        ctx.metrics.set_gauge(run.depth, waiting as f64);
    }

    fn sim_summary(&self) -> Value {
        let mean = if self.served == 0 {
            0
        } else {
            (self.total_time_ns / u128::from(self.served)) as u64
        };
        json!({"served": self.served, "mean_time_in_system_ns": mean})
    }
}

/// Builds the engine from a request whose options the registry already validated
/// (`EngineOptions::from_request`); every other failure is an `Err` message.
pub fn build(
    req: &RunRequest,
    opts: EngineOptions,
    engine_version: &str,
) -> Result<Engine<SingleQueue>, String> {
    if req.sim != SIM_ID {
        return Err(format!("unknown sim {:?} (expected {SIM_ID:?})", req.sim));
    }
    if req.engine != EngineKind::Exact {
        return Err("engine must be \"exact\" for this sim".into());
    }
    let params: ToyParams =
        serde_json::from_value(req.params.clone()).map_err(|e| format!("invalid params: {e}"))?;
    let model = SingleQueue::new(&params)?;
    Ok(Engine::new(model, req.seed, SIM_ID, engine_version, opts))
}
