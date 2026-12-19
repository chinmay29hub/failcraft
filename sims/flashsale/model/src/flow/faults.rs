//! Tick-indexed role faults shared by the Flow stages that handle those roles.

use failcraft_engine_core::Metrics;
use failcraft_schema::{FaultKind, Role};

use crate::metrics::Handles;
use crate::model::MS;
use crate::validate::{FaultTopo, Topology};

fn interrupts_transactions(fault: &FaultTopo) -> bool {
    matches!(
        fault.kind,
        FaultKind::Down { .. } | FaultKind::Kill { .. } | FaultKind::Restart { .. }
    )
}

fn sql_fault(fault: &FaultTopo) -> bool {
    matches!(fault.fault.target, Role::StockStore | Role::OrderStore)
}

#[derive(Clone, Copy, Default)]
struct State {
    latency: Option<(usize, u64)>,
    pause: Option<(u64, u64)>,
    down: bool,
    disruption: usize,
}

#[derive(Clone, Copy, Default)]
pub(super) struct Effect {
    pub down: bool,
    pub delay_ns: u64,
    pub pause_ns: u64,
    pub disruption: usize,
}

pub(super) struct Timeline {
    boxes: Vec<State>,
    interruptions: Vec<Vec<u64>>,
    events: Vec<(u64, usize, bool)>,
    next: usize,
    now_ns: u64,
}

impl Timeline {
    pub(super) fn new(topo: &Topology) -> Self {
        let mut events = Vec::new();
        for (id, f) in topo.faults.iter().enumerate() {
            if !matches!(
                f.fault.target,
                Role::RatelimitBackend
                    | Role::PaymentProvider
                    | Role::StockStore
                    | Role::OrderStore
                    | Role::QueueConsumer
            ) || matches!(f.kind, FaultKind::Failover {})
            {
                continue;
            }
            events.push((f.at_ns, id, true));
            let duration = match f.kind {
                FaultKind::Latency { duration_ms, .. }
                | FaultKind::Down { duration_ms }
                | FaultKind::Pause { duration_ms } => Some(duration_ms),
                FaultKind::Kill { duration_ms } => duration_ms,
                FaultKind::Restart { duration_ms } => Some(duration_ms.unwrap_or(0)),
                FaultKind::Failover {} => unreachable!(),
            };
            if let Some(duration) = duration {
                events.push((f.at_ns + u64::from(duration) * MS, id, false));
            }
        }
        // Equal-time events keep their scenario insertion order, as in Exact.
        events.sort_by_key(|event| event.0);
        let mut interruptions = vec![Vec::new(); topo.box_ids.len()];
        for &(at, id, start) in &events {
            let fault = &topo.faults[id];
            if !start || !interrupts_transactions(fault) {
                continue;
            }
            if fault.fault.target == Role::PaymentProvider {
                for &box_ix in &fault.targets {
                    interruptions[box_ix].push(at);
                }
            } else if sql_fault(fault) {
                for &store in &fault.stores {
                    let times = &mut interruptions[topo.stores[store].box_ix];
                    if times.last() != Some(&at) {
                        times.push(at);
                    }
                }
            }
        }
        Self {
            boxes: if events.is_empty() {
                Vec::new()
            } else {
                vec![State::default(); topo.box_ids.len()]
            },
            events,
            interruptions,
            next: 0,
            now_ns: 0,
        }
    }

    pub(super) fn step(&mut self, now_ns: u64, topo: &Topology, m: &mut Metrics, h: &Handles) {
        self.now_ns = now_ns;
        while let Some(&(at, id, start)) = self.events.get(self.next) {
            if at > now_ns {
                break;
            }
            self.next += 1;
            let f = &topo.faults[id];
            if let Some(g) = h.faults[id] {
                m.set_gauge(g, f64::from(start));
            }
            for &box_ix in &f.targets {
                let state = &mut self.boxes[box_ix];
                match f.kind {
                    FaultKind::Latency {
                        latency_ms,
                        jitter_ms,
                        ..
                    } => {
                        if start {
                            let lat = f64::from(latency_ms);
                            let jitter = f64::from(jitter_ms.unwrap_or(0));
                            // Expected value of Exact's uniform jitter clamped at zero.
                            let mean = if jitter <= lat {
                                lat
                            } else {
                                (lat + jitter) * (lat + jitter) / (4.0 * jitter)
                            };
                            state.latency = Some((id, (mean * MS as f64).round() as u64));
                        } else if state.latency.is_some_and(|(active, _)| active == id) {
                            state.latency = None;
                        }
                    }
                    FaultKind::Pause { duration_ms } => {
                        if start {
                            state.pause = Some((f.at_ns, f.at_ns + u64::from(duration_ms) * MS));
                        } else if state.pause.is_some_and(|(from, _)| from == f.at_ns) {
                            state.pause = None;
                        }
                    }
                    FaultKind::Down { .. } | FaultKind::Kill { .. } => {
                        state.down = start;
                        state.disruption += usize::from(start);
                    }
                    FaultKind::Restart { duration_ms } => {
                        state.down = start && duration_ms.is_some_and(|d| d > 0);
                        state.disruption += usize::from(start);
                    }
                    FaultKind::Failover {} => {}
                }
            }
            if start && sql_fault(f) && interrupts_transactions(f) {
                for (index, &store) in f.stores.iter().enumerate() {
                    let box_ix = topo.stores[store].box_ix;
                    if !f.targets.contains(&box_ix) && !f.stores[..index].contains(&store) {
                        // Pooler disruption kills upstream transactions without taking SQL offline.
                        self.boxes[box_ix].disruption += 1;
                    }
                }
            }
        }
    }

    pub(super) fn effect(&self, box_ix: usize) -> Effect {
        let Some(state) = self.boxes.get(box_ix) else {
            return Effect::default();
        };
        let latency = state.latency.map_or(0, |(_, ns)| ns);
        let pause = state
            .pause
            .map_or(0, |(_, end)| end.saturating_sub(self.now_ns));
        Effect {
            down: state.down,
            delay_ns: latency.saturating_add(pause),
            pause_ns: pause,
            disruption: state.disruption,
        }
    }

    pub(super) fn time_to_interruption_s(&self, box_ix: usize) -> f64 {
        let times = &self.interruptions[box_ix];
        let next = times.partition_point(|at| *at <= self.now_ns);
        times
            .get(next)
            .map_or(f64::INFINITY, |at| (at - self.now_ns) as f64 / 1e9)
    }

    pub(super) fn state_bits(&self, bits: &mut Vec<u64>) {
        if !self.events.is_empty() {
            bits.push(self.next as u64);
        }
    }
}
