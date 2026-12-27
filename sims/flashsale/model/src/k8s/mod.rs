//! K2–K19: modelled Kubernetes control plane (nodes, pods, rollouts, autoscaling, probes, mesh, chaos).

pub(crate) mod autoscale;
pub(crate) mod chaos;
pub(crate) mod cluster;
pub(crate) mod hpa;
pub(crate) mod keda;
pub(crate) mod mesh;
pub(crate) mod pods;
pub(crate) mod probes;
pub(crate) mod rollout;
pub(crate) mod topo;

use failcraft_engine_core::{CounterId, Ctx, GaugeId, Metrics, Xoshiro256PlusPlus, metric_id};
use failcraft_schema::{DeploymentOutcome, K8sSummary, PodEvent, ScaleEvent};

use crate::k8s::autoscale::{HpaHandles, HpaState};
use crate::k8s::chaos::ChaosEntry;
use crate::k8s::cluster::Nodes;
use crate::k8s::mesh::{HttpHandles, HttpState, SidecarState};
use crate::k8s::probes::{ProbeKind, ProbeState};
use crate::k8s::topo::Workload;
use crate::model::{Event, FlashSale};
use crate::resources::Servers;
use crate::validate::Topology;

pub(crate) const POD_EVENTS_CAP: usize = 10_000;
pub(crate) const SCALE_EVENTS_CAP: usize = 1_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KillReason {
    Grace,
    Chaos,
    Liveness,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum K8sEvent {
    PodPhaseDone {
        pod: u32,
        r#gen: u32,
    },
    NodeReady {
        node: u32,
    },
    EndpointRemove {
        pod: u32,
        r#gen: u32,
    },
    RolloutStart {
        dep: u16,
    },
    StopAccepting {
        pod: u32,
        r#gen: u32,
    },
    GraceExpired {
        pod: u32,
        r#gen: u32,
    },
    ChaosStart {
        chaos: u32,
    },
    ChaosEnd {
        chaos: u32,
    },
    CheckoutArrived {
        attempt: u32,
    },
    StatementArrived {
        txn: u32,
        seq: u32,
    },
    ProbeTick {
        pod: u32,
        r#gen: u32,
        kind: ProbeKind,
    },
    ProbeTimeout {
        attempt: u32,
    },
    SidecarDone {
        attempt: u32,
        cpu_ns: u64,
    },
    HopTimeout {
        hop: u32,
        try_no: u32,
    },
    HopRetry {
        hop: u32,
    },
    GatewayTimeout {
        hop: u32,
    },
    WorkerRestartDone {
        pod: u32,
        r#gen: u32,
    },
    KedaPoll {
        autoscaler: u32,
    },
    KedaSync {
        autoscaler: u32,
    },
    Scrape,
    HpaSync {
        autoscaler: u32,
    },
    RestartDone {
        pod: u32,
        r#gen: u32,
    },
}

impl K8sEvent {
    pub(crate) fn trace_parts(self) -> (u64, u32, u32) {
        match self {
            K8sEvent::PodPhaseDone { pod, r#gen } => (100, pod, r#gen),
            K8sEvent::NodeReady { node } => (101, node, 0),
            K8sEvent::EndpointRemove { pod, r#gen } => (102, pod, r#gen),
            K8sEvent::RolloutStart { dep } => (103, u32::from(dep), 0),
            K8sEvent::StopAccepting { pod, r#gen } => (104, pod, r#gen),
            K8sEvent::GraceExpired { pod, r#gen } => (105, pod, r#gen),
            K8sEvent::ChaosStart { chaos } => (106, chaos, 0),
            K8sEvent::ChaosEnd { chaos } => (107, chaos, 0),
            K8sEvent::CheckoutArrived { attempt } => (108, attempt, 0),
            K8sEvent::StatementArrived { txn, seq } => (109, txn, seq),
            K8sEvent::ProbeTick { pod, r#gen, kind } => (110 + kind as u64, pod, r#gen),
            K8sEvent::ProbeTimeout { attempt } => (113, attempt, 0),
            K8sEvent::RestartDone { pod, r#gen } => (114, pod, r#gen),
            K8sEvent::SidecarDone { attempt, .. } => (117, attempt, 0),
            K8sEvent::HopTimeout { hop, try_no } => (118, hop, try_no),
            K8sEvent::HopRetry { hop } => (119, hop, 0),
            K8sEvent::GatewayTimeout { hop } => (120, hop, 0),
            K8sEvent::WorkerRestartDone { pod, r#gen } => (123, pod, r#gen),
            K8sEvent::KedaPoll { autoscaler } => (121, autoscaler, 0),
            K8sEvent::KedaSync { autoscaler } => (122, autoscaler, 0),
            K8sEvent::Scrape => (115, 0, 0),
            K8sEvent::HpaSync { autoscaler } => (116, autoscaler, 0),
        }
    }
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PodPhase {
    None = 0,
    Pending = 1,
    Starting = 2,
    NotReady = 3,
    Ready = 4,
    Terminating = 5,
    Backoff = 6,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartStep {
    Scheduling,
    Pull,
    AppInit,
}

pub(crate) struct Pod {
    pub phase: PodPhase,
    pub start_step: StartStep,
    pub dep: u16,
    pub rev: u32,
    pub r#gen: u32,
    pub node: u32,
    pub seq: u32,
    pub startup_ns: [u64; 3],
    pub ready_since_ns: u64,
    pub app_cpu_ns: u64,
    pub sidecar_cpu_ns: u64,
    pub cpu_slots: Option<Servers>,
    pub accepting: bool,
    /// Blue-green preview pod: runs but is never an endpoint.
    pub preview: bool,
    pub probes: ProbeState,
    pub sidecar: Option<SidecarState>,
    pub consecutive_errors: u32,
    pub ejected_until: u64,
    pub ejection_count: u32,
}

impl Pod {
    fn empty() -> Pod {
        Pod {
            phase: PodPhase::None,
            start_step: StartStep::Scheduling,
            dep: 0,
            rev: 0,
            r#gen: 0,
            node: u32::MAX,
            seq: 0,
            startup_ns: [0; 3],
            ready_since_ns: 0,
            app_cpu_ns: 0,
            sidecar_cpu_ns: 0,
            cpu_slots: None,
            accepting: true,
            preview: false,
            probes: ProbeState::default(),
            sidecar: None,
            consecutive_errors: 0,
            ejected_until: 0,
            ejection_count: 0,
        }
    }
}

pub(crate) struct DepState {
    pub first_pod: usize,
    pub max_pods: u32,
    pub slot_count: u32,
    pub desired: u32,
    /// Argo canary / blue-green pods on top of `desired`.
    pub extra: u32,
    pub rev: u32,
    pub rollout_active: bool,
    pub endpoints: Vec<u32>,
    pub rr: usize,
    pub pods_created: u64,
    pub restarts: u64,
    pub min_ready: u32,
    pub max_ready: u32,
    pub final_ready: u32,
    pub rollout_done_ns: Option<u64>,
    pub min_ready_during_rollout: Option<u32>,
    pub pod_stream: Xoshiro256PlusPlus,
    pub canary_stream: Xoshiro256PlusPlus,
}

pub(crate) struct K8sState {
    pub nodes: Nodes,
    pub ready_nodes: u32,
    pub provisioning_nodes: u32,
    pub node_stream: Option<Xoshiro256PlusPlus>,
    pub deps: Vec<DepState>,
    pub pods: Vec<Pod>,
    pub next_seq: u32,
    pub scale_events: Vec<ScaleEvent>,
    pub pod_events: Vec<PodEvent>,
    pub chaos: Vec<ChaosEntry>,
    pub active_chaos: usize,
    pub hpa: Vec<HpaState>,
    pub http: HttpState,
}

pub(crate) struct DepHandles {
    pub pods: [GaugeId; 4],
    pub desired: GaugeId,
    pub pod_phase: Vec<GaugeId>,
    pub restarts: CounterId,
    /// Requests the canary or blue-green version served (only with such a rollout).
    pub canary: Option<CounterId>,
}

pub(crate) struct K8sHandles {
    pub deps: Vec<DepHandles>,
    pub nodes: Option<[GaugeId; 2]>,
    pub chaos_active: Vec<GaugeId>,
    pub hpa: Vec<HpaHandles>,
    pub http: HttpHandles,
}

impl K8sHandles {
    pub(crate) fn register(m: &mut Metrics, topo: &Topology) -> Option<K8sHandles> {
        if topo.k8s.is_empty() {
            return None;
        }
        let id = |ix: usize| topo.box_ids[ix].as_str();
        let deps = topo
            .k8s
            .deployments
            .iter()
            .map(|dep| {
                let b = id(dep.box_ix);
                let mut gauge = |name: &str, l: &[(&str, &str)]| {
                    let g = m.gauge(&metric_id(name, l));
                    m.set_gauge(g, 0.0);
                    g
                };
                let pods = ["pending", "starting", "ready", "terminating"]
                    .map(|s| gauge("pods", &[("box", b), ("state", s)]));
                let desired = gauge("pods_desired", &[("box", b)]);
                let pod_phase = (0..dep.max_pods)
                    .map(|slot| {
                        let s = slot.to_string();
                        gauge("pod_phase", &[("box", b), ("pod", s.as_str())])
                    })
                    .collect();
                let restarts = m.counter(&metric_id("restarts_total", &[("box", b)]));
                let canary = matches!(
                    dep.cfg.rollout,
                    failcraft_schema::Rollout::Canary { .. }
                        | failcraft_schema::Rollout::BlueGreen { .. }
                )
                .then(|| m.counter(&metric_id("canary_requests_total", &[("box", b)])));
                DepHandles {
                    pods,
                    desired,
                    pod_phase,
                    restarts,
                    canary,
                }
            })
            .collect();
        let nodes = topo.k8s.cluster.as_ref().map(|(ix, _)| {
            let b = id(*ix);
            ["ready", "provisioning"].map(|s| {
                let g = m.gauge(&metric_id("nodes", &[("box", b), ("state", s)]));
                m.set_gauge(g, 0.0);
                g
            })
        });
        let chaos_active = topo
            .k8s
            .chaos
            .iter()
            .map(|(ix, _)| {
                let g = m.gauge(&metric_id("chaos_active", &[("box", id(*ix))]));
                m.set_gauge(g, 0.0);
                g
            })
            .collect();
        Some(K8sHandles {
            deps,
            nodes,
            chaos_active,
            hpa: HpaHandles::register(m, topo),
            http: HttpHandles::register(m, topo),
        })
    }
}

impl FlashSale {
    pub(crate) fn init_k8s(&mut self, ctx: &mut Ctx<Event>) {
        if self.topo.k8s.is_empty() {
            return;
        }
        let key = |ix: usize, what: &str| format!("box/{}/{what}", self.topo.box_ids[ix].as_str());
        let (nodes, ready_nodes, node_stream) = match &self.topo.k8s.cluster {
            Some((ix, c)) => (
                Nodes::new(c.nodes, c.node_cpu_millis, c.node_memory_mib),
                c.nodes,
                Some(ctx.stream(&key(*ix, "nodes"))),
            ),
            None => (Nodes::unlimited(), 0, None),
        };
        let mut deps = Vec::with_capacity(self.topo.k8s.deployments.len());
        let mut total_pods = 0usize;
        for dep in &self.topo.k8s.deployments {
            let replicas = match dep.workload {
                Workload::Checkout(c) => self.topo.checkouts[c].cfg.replicas,
                Workload::Worker(w) => self.topo.workers[w].cfg.replicas,
            };
            let desired = match dep.autoscaler {
                Some(a) => {
                    let ac = &self.topo.k8s.autoscalers[a].1;
                    match ac.metric {
                        failcraft_schema::ScaleMetric::Cpu { .. } => {
                            replicas.clamp(ac.min_replicas, ac.max_replicas)
                        }
                        failcraft_schema::ScaleMetric::QueueLag { .. } => {
                            ac.min_replicas.min(self.keda_max(a))
                        }
                    }
                }
                None => replicas,
            };
            deps.push(DepState {
                first_pod: total_pods,
                max_pods: dep.max_pods,
                slot_count: dep.pod_slots(),
                desired,
                extra: 0,
                rev: 0,
                rollout_active: false,
                endpoints: Vec::with_capacity(dep.pod_slots() as usize),
                rr: 0,
                pods_created: 0,
                restarts: 0,
                min_ready: 0,
                max_ready: 0,
                final_ready: 0,
                rollout_done_ns: None,
                min_ready_during_rollout: None,
                pod_stream: ctx.stream(&key(dep.box_ix, "pods")),
                canary_stream: ctx.stream(&key(dep.box_ix, "canary")),
            });
            total_pods += dep.pod_slots() as usize;
        }
        let mut pods = Vec::with_capacity(total_pods);
        pods.resize_with(total_pods, Pod::empty);
        self.k8s = Some(Box::new(K8sState {
            nodes,
            ready_nodes,
            provisioning_nodes: 0,
            node_stream,
            deps,
            pods,
            next_seq: 0,
            scale_events: Vec::new(),
            pod_events: Vec::new(),
            chaos: self
                .topo
                .k8s
                .chaos
                .iter()
                .map(|(ix, _)| ChaosEntry {
                    active: false,
                    stream: ctx.stream(&key(*ix, "chaos")),
                })
                .collect(),
            active_chaos: 0,
            http: HttpState::new(ctx, &self.topo),
            hpa: self
                .topo
                .k8s
                .autoscalers
                .iter()
                .map(|_| HpaState::new())
                .collect(),
        }));
        for d in 0..self.topo.k8s.deployments.len() {
            self.init_deployment_pods(ctx, d);
        }
        self.init_chaos(ctx);
        self.init_hpa(ctx);
    }

    pub(crate) fn handle_k8s(&mut self, ctx: &mut Ctx<Event>, ev: K8sEvent) {
        match ev {
            K8sEvent::PodPhaseDone { pod, r#gen } => self.pod_phase_done(ctx, pod, r#gen),
            K8sEvent::NodeReady { node } => self.node_ready(ctx, node),
            K8sEvent::EndpointRemove { pod, r#gen } => {
                if let Some(k8s) = &self.k8s {
                    let p = &k8s.pods[pod as usize];
                    if p.r#gen == r#gen
                        && matches!(p.phase, PodPhase::NotReady | PodPhase::Terminating)
                    {
                        let d = usize::from(p.dep);
                        let local_slot = (pod as usize - k8s.deps[d].first_pod) as u32;
                        self.endpoint_remove(d, local_slot);
                    }
                }
            }
            K8sEvent::RolloutStart { dep } => self.start_rollout(ctx, usize::from(dep)),
            K8sEvent::StopAccepting { pod, r#gen } => self.stop_accepting(pod as usize, r#gen),
            K8sEvent::GraceExpired { pod, r#gen } => self.grace_expired(ctx, pod as usize, r#gen),
            K8sEvent::ChaosStart { chaos } => self.chaos_start(ctx, chaos as usize),
            K8sEvent::ChaosEnd { chaos } => self.chaos_end(ctx, chaos as usize),
            K8sEvent::CheckoutArrived { attempt } => self.checkout_arrived(ctx, attempt),
            K8sEvent::StatementArrived { txn, seq } => self.statement_arrived(ctx, txn, seq),
            K8sEvent::ProbeTick { pod, r#gen, kind } => {
                self.probe_tick(ctx, pod as usize, r#gen, kind)
            }
            K8sEvent::ProbeTimeout { attempt } => self.probe_timeout(ctx, attempt),
            K8sEvent::RestartDone { pod, r#gen } => self.restart_done(ctx, pod as usize, r#gen),
            K8sEvent::SidecarDone { attempt, cpu_ns } => self.sidecar_done(ctx, attempt, cpu_ns),
            K8sEvent::HopTimeout { hop, try_no } => self.hop_timeout(ctx, hop as usize, try_no),
            K8sEvent::HopRetry { hop } => self.spawn_hop_retry(ctx, hop as usize),
            K8sEvent::GatewayTimeout { hop } => self.gateway_timeout(ctx, hop as usize),
            K8sEvent::WorkerRestartDone { pod, r#gen } => {
                let slot = pod as usize;
                let p = &self.k8s.as_ref().unwrap().pods[slot];
                if p.r#gen == r#gen && p.phase == PodPhase::NotReady {
                    self.pod_ready(ctx, slot);
                }
            }
            K8sEvent::KedaPoll { autoscaler } => self.keda_poll(ctx, autoscaler as usize),
            K8sEvent::KedaSync { autoscaler } => self.keda_sync(ctx, autoscaler as usize),
            K8sEvent::Scrape => self.scrape(ctx),
            K8sEvent::HpaSync { autoscaler } => self.hpa_sync(ctx, autoscaler as usize),
        }
    }

    pub(crate) fn k8s_app_done(&mut self, ctx: &mut Ctx<Event>, attempt: u32) {
        let (base_d, g, c) = {
            let at = &self.attempts[attempt as usize];
            (at.app_base_ns, at.replica as usize, self.locate(attempt).0)
        };
        let Some(slot) = self.k8s_pod_slot(c, g) else {
            return;
        };
        let next = {
            let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
            pod.app_cpu_ns += base_d;
            pod.cpu_slots.as_mut().and_then(Servers::release)
        };
        if let Some(next_a) = next {
            let at = &self.attempts[next_a as usize];
            let (r#gen, d) = (at.r#gen, at.app_scaled_ns);
            ctx.schedule_in(
                d,
                Event::AppDone {
                    attempt: next_a,
                    r#gen,
                },
            );
        }
    }

    pub(crate) fn k8s_summary(&self) -> Option<K8sSummary> {
        let k8s = self.k8s.as_ref()?;
        let deployments = self
            .topo
            .k8s
            .deployments
            .iter()
            .zip(&k8s.deps)
            .map(|(dep, ds)| DeploymentOutcome {
                id: self.topo.box_ids[dep.box_ix].clone(),
                pods_created: ds.pods_created,
                restarts: ds.restarts,
                min_ready: ds.min_ready,
                max_ready: ds.max_ready,
                final_ready: ds.final_ready,
                rollout_done_ns: ds.rollout_done_ns,
                min_ready_during_rollout: ds.min_ready_during_rollout,
            })
            .collect();
        Some(K8sSummary {
            deployments,
            scale_events: k8s.scale_events.clone(),
            pod_events: k8s.pod_events.clone(),
        })
    }
}
