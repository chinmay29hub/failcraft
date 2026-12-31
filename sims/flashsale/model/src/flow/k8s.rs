//! Fluid flow models for Kubernetes (P5 T8c, F15): deployments, rolling updates, CPU & KEDA
//! HPA, node autoscaling, health probes + DB liveness restarts, sidecar limits + retry
//! amplification, gateway retries, and chaos faults.

use std::collections::VecDeque;

use failcraft_engine_core::Metrics;
use failcraft_engine_flow::dist::mean_s;
use failcraft_engine_flow::series::Carry;
use failcraft_engine_flow::station::{Service, Station};
use failcraft_schema::{
    AutoscalerConfig, Backoff, Broker, ChaosFault, ChaosTarget, ClusterConfig, CpuSource,
    DeploymentConfig, Dist, GatewayConfig, HealthProbesConfig, Ident, K8sSummary, LbAlgorithm,
    NodeAutoscaler, PodEvent, PodEventKind, ProbeCheck, Rollout, ScaleEvent, ScaleMetric,
    ServiceMeshConfig,
};

use super::server::add_counter;
use crate::k8s::cluster::{BACKOFF_RESET_NS, Nodes, backoff_delay_ns, nodes_needed};
use crate::k8s::hpa::{PodSample, SYNC_NS, Stabilizer, decide, recommend, recommend_average};
use crate::k8s::keda::{activation, cap};
use crate::k8s::rollout::{RsCounts, canary_state, is_blue_green, reconcile, surge_pods};
use crate::k8s::topo::Workload;
use crate::k8s::{POD_EVENTS_CAP, PodPhase, SCALE_EVENTS_CAP};
use crate::metrics::Handles;
use crate::validate::{Target, Topology};

fn ticks(s: f64, dt_s: f64) -> usize {
    if s <= 0.0 {
        0
    } else {
        ((s / dt_s).ceil() as usize).max(1)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PodStage {
    Scheduling,
    ImagePull,
    AppInit,
    Listening,
    Running,
    Terminating,
    Backoff,
}

/// Erlang B expressed as the reciprocal of a sum relative to the full state.
/// Walk toward empty and stop once the remaining descending tail is negligible.
fn loss_probability(slots: u32, load: f64) -> f64 {
    if load <= 0.0 {
        return 0.0;
    }
    let (mut term, mut sum) = (1.0, 1.0);
    for n in (1..=slots).rev() {
        let ratio = f64::from(n) / load;
        term *= ratio;
        sum += term;
        if sum >= 1e15 || (ratio < 1.0 && term < 1e-15 * sum * (1.0 - ratio)) {
            break;
        }
    }
    1.0 / sum
}

/// With one slot and round-robin routing, every rth aggregate arrival visits
/// the same pod. Each accepted request blocks floor(N/r) arrivals during its
/// mean hold, with N Poisson at the aggregate rate.
fn round_robin_single_slot_loss(load: f64, replicas: u32) -> f64 {
    if load <= 0.0 {
        return 0.0;
    }
    let per_pod = load / f64::from(replicas);
    if per_pod >= 1e8 {
        return 1.0 - 1.0 / (1.0 + per_pod);
    }
    let mode = load as u64;
    let replicas = u64::from(replicas);
    let mut total = 1.0;
    let mut blocked = (mode / replicas) as f64;
    let mut weight = 1.0;
    for n in (1..=mode).rev() {
        weight *= n as f64 / load;
        total += weight;
        blocked += weight * ((n - 1) / replicas) as f64;
        if weight < 1e-13 {
            break;
        }
    }
    weight = 1.0;
    for n in mode + 1.. {
        weight *= load / n as f64;
        total += weight;
        blocked += weight * (n / replicas) as f64;
        if weight < 1e-13 {
            break;
        }
    }
    blocked / (total + blocked)
}

#[derive(Clone)]
struct FlowPod {
    phase: PodPhase,
    stage: PodStage,
    rev: u32,
    node: Option<u32>,
    stage_done_tick: usize,
    image_pull_ticks: usize,
    grace_done_tick: Option<usize>,
    endpoint_remove_tick: Option<usize>,
    endpoint_live: bool,
    /// Blue-green preview pod: runs but is never an endpoint.
    preview: bool,
    ready_since_tick: usize,
    started_ns: u64,
    restart_no: u32,
    app_cpu_ns: u64,
    sidecar_cpu_ns: u64,
    /// `[startup, liveness, readiness]` consecutive failure counts & next check ticks.
    probe_fails: [u32; 3],
    next_probe_tick: [Option<usize>; 3],
    probe_result: [Option<(usize, bool)>; 3],
    startup_passed: bool,
    ejected_until_tick: usize,
    ejection_count: u32,
}

impl FlowPod {
    fn begin_startup(&mut self, k: usize, scheduling: usize, init: usize) {
        let (stage, delay) = if scheduling > 0 {
            (PodStage::Scheduling, scheduling)
        } else if self.image_pull_ticks > 0 {
            (PodStage::ImagePull, self.image_pull_ticks)
        } else {
            (PodStage::AppInit, init)
        };
        self.stage = stage;
        self.stage_done_tick = k.saturating_add(delay);
    }

    fn empty() -> Self {
        Self {
            phase: PodPhase::None,
            stage: PodStage::Scheduling,
            rev: 0,
            node: None,
            stage_done_tick: 0,
            image_pull_ticks: 0,
            grace_done_tick: None,
            endpoint_remove_tick: None,
            endpoint_live: false,
            preview: false,
            ready_since_tick: 0,
            started_ns: 0,
            restart_no: 0,
            app_cpu_ns: 0,
            sidecar_cpu_ns: 0,
            probe_fails: [0; 3],
            next_probe_tick: [None; 3],
            probe_result: [None; 3],
            startup_passed: true,
            ejected_until_tick: 0,
            ejection_count: 0,
        }
    }
}

struct DepFlow {
    box_id: Ident,
    cfg: DeploymentConfig,
    workload: Workload,
    probes: Option<usize>,
    mesh: Option<usize>,
    slot_count: usize,
    pods: Vec<FlowPod>,
    desired: u32,
    /// Argo canary / blue-green pods on top of `desired`.
    extra: u32,
    rev: u32,
    rollout_at_tick: Option<usize>,
    rollout_active: bool,
    rollout_done_ns: Option<u64>,
    min_ready_during_rollout: Option<u32>,
    pods_created: u64,
    restarts: u64,
    restarts_carry: Carry,
    canary_carry: Carry,
    min_ready: u32,
    max_ready: u32,
    final_ready: u32,
    sched_ticks: usize,
    pull_ticks: usize,
    init_ticks: usize,
    pre_stop_ticks: usize,
    grace_ticks: usize,
    ep_lag_ticks: usize,
}

struct HpaFlow {
    box_id: Ident,
    cfg: AutoscalerConfig,
    dep: usize,
    stabilizer: Stabilizer,
    samples: Vec<PodSample>,
    idle_since_ns: Option<u64>,
    poll_ticks: usize,
    last_desired: u32,
    last_metric_pct: f64,
    inert: bool,
}

pub(crate) struct MeshFlow {
    pub(crate) cfg: ServiceMeshConfig,
    gate: Station,
    pub(crate) sidecar_svc_s: f64,
    pub(crate) req_cpu_ns: f64,
    pub(crate) retries_c: Carry,
    pub(crate) overflow_c: Carry,
    pub(crate) ejections_c: Carry,
    ejection_pressure: f64,
    retry_budget_hits: f64,
    window_reqs: f64,
    /// The share of the last tick's arrivals the sidecar refused: failed tries a retry sees.
    overflow_frac: f64,
}

pub(crate) struct GatewayFlow {
    pub(crate) cfg: GatewayConfig,
    pub(crate) retries_c: Carry,
}

struct ChaosFlow {
    cfg_fault: ChaosFault,
    target: ChaosTarget,
    at_tick: usize,
    end_tick: usize,
    delay_s: f64,
    prob: f64,
    active: bool,
    pod_kill_done: bool,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct ChaosEffects {
    pub(crate) delay_s: f64,
    pub(crate) min_delay_ns: u64,
    pub(crate) fail_prob: f64,
}

pub(crate) struct K8sFlow {
    dt_s: f64,
    dt_ns: u64,
    cluster_cfg: Option<ClusterConfig>,
    nodes: Nodes,
    ready_nodes: u32,
    provisioning_nodes: u32,
    prov_ticks: usize,
    prov_queue: VecDeque<usize>,
    deps: Vec<DepFlow>,
    hpas: Vec<HpaFlow>,
    probes: Vec<HealthProbesConfig>,
    pub(crate) meshes: Vec<MeshFlow>,
    round_robin_checkout: Option<usize>,
    pub(crate) gateways: Vec<GatewayFlow>,
    /// This tick's expected time a request spends in failed gateway and mesh tries before its
    /// last one (`step_http_retries`).
    pub(crate) retry_wait_s: f64,
    chaos: Vec<ChaosFlow>,
    scrape_ticks: usize,
    scale_events: Vec<ScaleEvent>,
    pod_events: Vec<PodEvent>,
}

impl K8sFlow {
    pub(crate) fn new(topo: &Topology, dt_s: f64) -> Option<Self> {
        if topo.k8s.is_empty() {
            return None;
        }
        let dt_ns = (dt_s * 1e9).round() as u64;
        let (cluster_cfg, mut nodes, ready_nodes, prov_ticks) = match &topo.k8s.cluster {
            Some((_, c)) => {
                let pt = match &c.node_autoscaler {
                    NodeAutoscaler::None {} => 0,
                    NodeAutoscaler::Karpenter { provision_time, .. }
                    | NodeAutoscaler::ClusterAutoscaler { provision_time, .. } => {
                        ticks(mean_s(provision_time), dt_s)
                    }
                };
                (
                    Some(c.clone()),
                    Nodes::new(c.nodes, c.node_cpu_millis, c.node_memory_mib),
                    c.nodes,
                    pt,
                )
            }
            None => (None, Nodes::unlimited(), 0, 0),
        };

        let scrape_ticks = ticks(SYNC_NS as f64 / 1e9, dt_s).max(1);
        let probes: Vec<HealthProbesConfig> =
            topo.k8s.probes.iter().map(|(_, c)| c.clone()).collect();

        let keda_cap_for = |a: usize| -> u32 {
            let (_, cfg, d) = &topo.k8s.autoscalers[a];
            if let ScaleMetric::QueueLag {
                allow_idle_consumers,
                ..
            } = cfg.metric
                && let Workload::Worker(w) = topo.k8s.deployments[*d].workload
            {
                let q = topo.workers[w].queue;
                if let Broker::Kafka { partitions, .. } = topo.queues[q].cfg.broker {
                    return cap(cfg.max_replicas, partitions, allow_idle_consumers);
                }
            }
            cfg.max_replicas
        };

        let mut deps = Vec::with_capacity(topo.k8s.deployments.len());
        let mut hpas = Vec::with_capacity(topo.k8s.autoscalers.len());
        let scale_events = Vec::new();
        let mut pod_events = Vec::new();
        let mut pending_node_prov = false;

        for (d_ix, dep) in topo.k8s.deployments.iter().enumerate() {
            let replicas = match dep.workload {
                Workload::Checkout(c) => topo.checkouts[c].cfg.replicas,
                Workload::Worker(w) => topo.workers[w].cfg.replicas,
            };
            let desired = match dep.autoscaler {
                Some(a) => {
                    let ac = &topo.k8s.autoscalers[a].1;
                    match ac.metric {
                        ScaleMetric::Cpu { .. } => replicas.clamp(ac.min_replicas, ac.max_replicas),
                        ScaleMetric::QueueLag { .. } => ac.min_replicas.min(keda_cap_for(a)),
                    }
                }
                None => replicas,
            };
            let slot_count = dep.pod_slots() as usize;
            let sched_ticks = ticks(mean_s(&dep.cfg.startup.scheduling), dt_s);
            let pull_ticks = ticks(mean_s(&dep.cfg.startup.image_pull), dt_s);
            let init_ticks = ticks(mean_s(&dep.cfg.startup.app_init), dt_s);
            let pre_stop_ticks = ticks(f64::from(dep.cfg.termination.pre_stop_ms) / 1e3, dt_s);
            let grace_ticks = ticks(f64::from(dep.cfg.termination.grace_ms) / 1e3, dt_s);
            let ep_lag_ticks = ticks(f64::from(dep.cfg.termination.endpoint_lag_ms) / 1e3, dt_s);
            let rollout_at_tick = match dep.cfg.rollout {
                Rollout::RollingUpdate { at_ms, .. } => Some(ticks(f64::from(at_ms) / 1e3, dt_s)),
                _ => None,
            };
            let mut df = DepFlow {
                box_id: topo.box_ids[dep.box_ix].clone(),
                cfg: dep.cfg.clone(),
                workload: dep.workload,
                probes: dep.probes,
                mesh: dep.mesh,
                slot_count,
                pods: vec![FlowPod::empty(); slot_count],
                desired,
                extra: 0,
                rev: 0,
                rollout_at_tick,
                rollout_active: false,
                rollout_done_ns: None,
                min_ready_during_rollout: None,
                pods_created: 0,
                restarts: 0,
                restarts_carry: Carry::default(),
                canary_carry: Carry::default(),
                min_ready: desired,
                max_ready: 0,
                final_ready: 0,
                sched_ticks,
                pull_ticks,
                init_ticks,
                pre_stop_ticks,
                grace_ticks,
                ep_lag_ticks,
            };
            let cpu_req = df.cfg.cpu_request_millis.unwrap_or(0);
            let mem_req = df.cfg.memory_request_mib;
            let pcfg = df.probes.map(|i| &probes[i]);
            for slot in 0..desired as usize {
                let node = nodes.bind(cpu_req, mem_req);
                if let Some(nd) = node {
                    nodes.mark_cached(nd, d_ix as u16, 0);
                } else {
                    pending_node_prov = true;
                }
                let p = &mut df.pods[slot];
                p.rev = 0;
                p.node = node;
                df.pods_created += 1;
                if pod_events.len() < POD_EVENTS_CAP {
                    pod_events.push(PodEvent {
                        t_ns: 0,
                        box_id: df.box_id.clone(),
                        pod: slot as u32,
                        kind: PodEventKind::Created,
                    });
                }
                if node.is_some() {
                    let init_not_ready =
                        pcfg.is_some_and(|c| c.startup.enabled || c.readiness.enabled);
                    if init_not_ready {
                        p.phase = PodPhase::NotReady;
                        p.stage = PodStage::Listening;
                        p.endpoint_live = false;
                        p.startup_passed = pcfg.is_none_or(|c| !c.startup.enabled);
                    } else {
                        p.phase = PodPhase::Ready;
                        p.stage = PodStage::Running;
                        p.endpoint_live = true;
                        p.startup_passed = true;
                        if pod_events.len() < POD_EVENTS_CAP {
                            pod_events.push(PodEvent {
                                t_ns: 0,
                                box_id: df.box_id.clone(),
                                pod: slot as u32,
                                kind: PodEventKind::Ready,
                            });
                        }
                    }
                    schedule_initial_probes(p, pcfg, 0, dt_s);
                } else {
                    p.phase = PodPhase::Pending;
                    p.stage = PodStage::Scheduling;
                }
            }
            let ready_init = df
                .pods
                .iter()
                .filter(|p| p.phase == PodPhase::Ready)
                .count() as u32;
            df.min_ready = ready_init;
            df.max_ready = ready_init;
            df.final_ready = ready_init;
            deps.push(df);
        }

        for (ix, cfg, d) in &topo.k8s.autoscalers {
            let poll_ticks = match &cfg.metric {
                ScaleMetric::QueueLag {
                    polling_interval_ms,
                    ..
                } => ticks(f64::from(*polling_interval_ms) / 1e3, dt_s).max(1),
                ScaleMetric::Cpu { .. } => scrape_ticks,
            };
            let inert = matches!(cfg.metric, ScaleMetric::Cpu { .. })
                && deps[*d].cfg.cpu_request_millis.is_none();
            hpas.push(HpaFlow {
                box_id: topo.box_ids[*ix].clone(),
                cfg: cfg.clone(),
                dep: *d,
                stabilizer: Stabilizer::new(),
                samples: Vec::new(),
                idle_since_ns: None,
                poll_ticks,
                last_desired: deps[*d].desired,
                last_metric_pct: 0.0,
                inert,
            });
        }

        let meshes = topo
            .k8s
            .meshes
            .iter()
            .map(|(_, cfg)| {
                let req_cpu_ns = mean_s(&cfg.sidecar.cpu_per_request) * 1e9;
                let limit = f64::from(cfg.sidecar.cpu_limit_millis.max(1));
                let cores = f64::from(cfg.sidecar.cpu_limit_millis.div_ceil(1000).max(1));
                let sidecar_svc_s = (req_cpu_ns / 1e9) * cores * 1000.0 / limit;
                MeshFlow {
                    cfg: cfg.clone(),
                    gate: Station::new(f64::from(cfg.sidecar.max_concurrency)),
                    sidecar_svc_s,
                    req_cpu_ns,
                    retries_c: Carry::default(),
                    overflow_c: Carry::default(),
                    ejections_c: Carry::default(),
                    ejection_pressure: 0.0,
                    retry_budget_hits: 0.0,
                    window_reqs: 0.0,
                    overflow_frac: 0.0,
                }
            })
            .collect();

        let gateways = topo
            .k8s
            .gateways
            .iter()
            .map(|gw| GatewayFlow {
                cfg: gw.cfg.clone(),
                retries_c: Carry::default(),
            })
            .collect();

        let chaos = topo
            .k8s
            .chaos
            .iter()
            .map(|(_, c)| {
                let at_tick = ticks(f64::from(c.at_ms) / 1e3, dt_s);
                let (dur_ms, delay_s, prob) = match &c.fault {
                    ChaosFault::PodKill { .. } => (0, 0.0, 0.0),
                    ChaosFault::Latency { duration_ms, add } => (*duration_ms, mean_s(add), 0.0),
                    ChaosFault::Loss { duration_ms, prob }
                    | ChaosFault::Reset { duration_ms, prob } => (*duration_ms, 0.0, *prob),
                    ChaosFault::Partition { duration_ms } => (*duration_ms, 0.0, 1.0),
                };
                ChaosFlow {
                    cfg_fault: c.fault.clone(),
                    target: c.target,
                    at_tick,
                    end_tick: at_tick.saturating_add(ticks(f64::from(dur_ms) / 1e3, dt_s)),
                    delay_s,
                    prob,
                    active: false,
                    pod_kill_done: false,
                }
            })
            .collect();

        let round_robin_checkout = match topo.front {
            Target::Lb(l) if topo.lbs[l].algorithm == LbAlgorithm::RoundRobin => {
                match topo.lbs[l].targets.as_slice() {
                    [Target::Pods { checkout, .. }] => Some(*checkout),
                    _ => None,
                }
            }
            _ => None,
        };
        let mut flow = Self {
            dt_s,
            dt_ns,
            cluster_cfg,
            nodes,
            ready_nodes,
            provisioning_nodes: 0,
            prov_ticks,
            prov_queue: VecDeque::new(),
            deps,
            hpas,
            probes,
            meshes,
            round_robin_checkout,
            gateways,
            retry_wait_s: 0.0,
            chaos,
            scrape_ticks,
            scale_events,
            pod_events,
        };
        if pending_node_prov {
            flow.provision_nodes(0);
        }
        Some(flow)
    }

    pub(crate) fn state_bits(&self, push: &mut impl FnMut(f64)) {
        push(f64::from(self.ready_nodes));
        push(f64::from(self.provisioning_nodes));
        for d in &self.deps {
            push(f64::from(d.desired));
            push(f64::from(d.final_ready));
            push(d.restarts as f64);
            push(d.canary_carry.total());
        }
        for c in &self.chaos {
            push(if c.active { 1.0 } else { 0.0 });
        }
        for m in &self.meshes {
            push(m.retries_c.total());
            push(m.overflow_c.total());
            push(m.ejections_c.total());
        }
        for g in &self.gateways {
            push(g.retries_c.total());
        }
    }

    pub(crate) fn deployment_for_checkout(&self, c: usize) -> Option<usize> {
        self.deps
            .iter()
            .position(|d| d.workload == Workload::Checkout(c))
    }

    /// Serving replicas and the share of routes to endpoints that have stopped accepting.
    pub(crate) fn checkout_capacity(&self, c: usize, k: usize) -> Option<(f64, f64)> {
        let dep = &self.deps[self.deployment_for_checkout(c)?];
        let (mut serving, mut stale) = (0.0, 0.0);
        for pod in &dep.pods {
            if !pod.endpoint_live || pod.ejected_until_tick != 0 {
                continue;
            }
            let stopped = pod.phase == PodPhase::Terminating
                && pod.endpoint_remove_tick.is_some_and(|remove| {
                    k >= remove
                        .saturating_sub(dep.ep_lag_ticks)
                        .saturating_add(dep.pre_stop_ticks)
                });
            if stopped {
                stale += 1.0;
            } else {
                serving += 1.0;
            }
        }
        let total: f64 = serving + stale;
        Some((serving, stale / total.max(1.0)))
    }

    /// `(deployment, weight, error rate)` while a canary or blue-green version serves traffic.
    fn canary_at(&self, c: usize, k: usize) -> Option<(usize, f64, f64)> {
        let d = self.deployment_for_checkout(c)?;
        let t_ms = (k as f64 * self.dt_s * 1e3).round() as u64;
        let (w, e) = canary_state(&self.deps[d].cfg.rollout, t_ms)?;
        (w > 0.0).then_some((d, w, e))
    }

    /// Share of requests to checkout `c` that a bad release fails at tick `k`.
    pub(crate) fn canary_fail_prob(&self, c: usize, k: usize) -> f64 {
        self.canary_at(c, k).map_or(0.0, |(_, w, e)| w * e)
    }

    /// Argo Rollouts at tick `k`: of `reached` requests that got to a pod of checkout `c`, the
    /// share the new version serves and the share it fails (a bad release). `(0, 0)` outside a
    /// canary or blue-green window.
    pub(crate) fn step_canary(
        &mut self,
        c: usize,
        k: usize,
        reached: f64,
        m: &mut Metrics,
        h: &Handles,
    ) -> f64 {
        let Some((d, weight, error_rate)) = self.canary_at(c, k) else {
            return 0.0;
        };
        if let Some(id) = h.k8s.as_ref().and_then(|kh| kh.deps[d].canary) {
            add_counter(m, id, &mut self.deps[d].canary_carry, reached * weight);
        }
        reached * weight * error_rate
    }

    pub(crate) fn checkout_chaos(&self) -> ChaosEffects {
        self.chaos_for(ChaosTarget::Checkout)
    }

    pub(crate) fn store_chaos(&self) -> ChaosEffects {
        self.chaos_for(ChaosTarget::StockStore)
    }

    pub(crate) fn payment_chaos(&self) -> ChaosEffects {
        self.chaos_for(ChaosTarget::PaymentProvider)
    }

    fn chaos_for(&self, target: ChaosTarget) -> ChaosEffects {
        let mut out = ChaosEffects::default();
        for c in &self.chaos {
            if c.active && c.target == target {
                out.delay_s += c.delay_s;
                if let ChaosFault::Latency { add, .. } = &c.cfg_fault {
                    let min_ns = match add {
                        Dist::Constant { ns } => *ns,
                        Dist::Uniform { min_ns, .. } => *min_ns,
                        Dist::Exponential { .. } | Dist::LogNormal { .. } => 0,
                    };
                    out.min_delay_ns = out.min_delay_ns.saturating_add(min_ns);
                }
                out.fail_prob = 1.0 - (1.0 - out.fail_prob) * (1.0 - c.prob);
            }
        }
        out
    }

    pub(crate) fn mesh_for_checkout(&self, c: usize) -> Option<usize> {
        let d = self.deployment_for_checkout(c)?;
        self.deps[d].mesh
    }

    /// The proxy's time on a request it answers with an error itself (overflow, no endpoint,
    /// a reset or bad release behind it), as Exact's `proxy_reject_ns`; 0 off the mesh.
    pub(crate) fn proxy_reject_s(&self, c: usize) -> f64 {
        self.mesh_for_checkout(c)
            .map_or(0.0, |m| self.meshes[m].sidecar_svc_s)
    }

    pub(crate) fn app_cpu_scale(&self, c: usize) -> f64 {
        let Some(d) = self.deployment_for_checkout(c) else {
            return 1.0;
        };
        let dep = &self.deps[d];
        if let Some(lim) = dep.cfg.cpu_limit_millis {
            let cores = f64::from(lim.div_ceil(1000).max(1));
            cores * 1000.0 / f64::from(lim.max(1))
        } else {
            1.0
        }
    }

    /// Sidecar admission & CPU delay for checkout `c` receiving total arrival rate `inflow_tot`.
    /// `pod_err` is the share of requests the pods behind it fail, which outlier detection counts.
    /// Returns `(admitted_tot, overflow_tot, extra_sidecar_lat_s)`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step_sidecar(
        &mut self,
        c: usize,
        inflow_tot: f64,
        pod_err: f64,
        checkout_times_s: (f64, f64),
        k: usize,
        m: &mut Metrics,
        h: &Handles,
    ) -> (f64, f64, f64) {
        let Some(m_ix) = self.mesh_for_checkout(c) else {
            return (inflow_tot, 0.0, 0.0);
        };
        let d_ix = self.deployment_for_checkout(c).unwrap();
        let replicas = self.checkout_capacity(c, k).unwrap().0;
        let kh = h.k8s.as_ref().expect("k8s handles");
        let (admitted, overflow, sc_lat, sc_ns) = {
            let mesh = &mut self.meshes[m_ix];
            let (pod_hold_s, thread_wait_s) = checkout_times_s;
            let hold_s = pod_hold_s.max(0.001) + mesh.sidecar_svc_s;
            let conc = f64::from(mesh.cfg.sidecar.max_concurrency) * replicas.max(1.0);
            mesh.gate.servers = conc;
            let (overflow, wait_s) = if mesh.cfg.sidecar.max_pending == 0 {
                // With no queue, an arrival is refused whenever all slots on its selected
                // pod are occupied. Independent Poisson arrivals give the Erlang B loss model.
                let load = inflow_tot * hold_s / self.dt_s;
                let slots = mesh.cfg.sidecar.max_concurrency;
                let blocked =
                    if slots == 1 && self.round_robin_checkout == Some(c) && replicas > 1.0 {
                        round_robin_single_slot_loss(load, replicas as u32)
                    } else {
                        loss_probability(slots, load / replicas.max(1.0))
                    };
                (inflow_tot * blocked, 0.0)
            } else {
                let r = mesh.gate.step(
                    inflow_tot,
                    Service {
                        // A buffered request keeps its sidecar slot while waiting for a thread.
                        mean_s: hold_s + thread_wait_s,
                        scv: 0.5,
                    },
                    self.dt_s,
                    None,
                );
                let max_q = f64::from(mesh.cfg.sidecar.max_pending) * replicas.max(1.0);
                let overflow = (mesh.gate.backlog - max_q).max(0.0);
                mesh.gate.backlog = mesh.gate.backlog.min(max_q);
                (overflow, r.wait.mean_s())
            };
            let admitted = (inflow_tot - overflow).max(0.0);
            if overflow > 0.0 {
                add_counter(
                    m,
                    kh.http.meshes[m_ix].overflow,
                    &mut mesh.overflow_c,
                    overflow,
                );
            }
            mesh.window_reqs += inflow_tot;
            mesh.overflow_frac = if inflow_tot > 0.0 {
                overflow / inflow_tot
            } else {
                0.0
            };
            (
                admitted,
                overflow,
                mesh.sidecar_svc_s + wait_s,
                admitted * mesh.req_cpu_ns,
            )
        };
        let mesh = &mut self.meshes[m_ix];
        let outlier = &mesh.cfg.outlier;
        if outlier.enabled && inflow_tot > 0.0 {
            let pods = &mut self.deps[d_ix].pods;
            let endpoints = pods.iter().filter(|p| p.endpoint_live).count();
            let already_ejected = pods.iter().filter(|p| p.ejected_until_tick > k).count();
            let cap = (endpoints * outlier.max_ejection_pct as usize / 100).max(1);
            if already_ejected < cap {
                // Envoy does not count its own overflow 503s toward ejection.
                let failed = pod_err.clamp(0.0, 1.0);
                let threshold = f64::from(outlier.consecutive_5xx);
                let streak = libm::pow(failed, threshold);
                // Expected completed error streaks per request. The limit at
                // p=1 is one streak per consecutive_5xx attempts.
                let rate = if streak < 1.0 {
                    (1.0 - failed) * streak / (1.0 - streak)
                } else {
                    1.0 / threshold
                };
                mesh.ejection_pressure += inflow_tot * rate;
                if mesh.ejection_pressure >= 1.0
                    && let Some(pod) = pods
                        .iter_mut()
                        .filter(|p| {
                            p.phase == PodPhase::Ready
                                && p.endpoint_live
                                && p.ejected_until_tick == 0
                        })
                        .min_by_key(|p| p.ejection_count)
                {
                    pod.ejection_count += 1;
                    let duration_s =
                        f64::from(outlier.base_ejection_ms) * f64::from(pod.ejection_count) / 1e3;
                    pod.ejected_until_tick = k.saturating_add(ticks(duration_s, self.dt_s).max(1));
                    mesh.ejection_pressure = 0.0;
                    add_counter(
                        m,
                        kh.http.meshes[m_ix].ejections,
                        &mut mesh.ejections_c,
                        1.0,
                    );
                }
            } else {
                mesh.ejection_pressure = 0.0;
            }
        }
        let ready_n = self.deps[d_ix]
            .pods
            .iter()
            .filter(|p| p.phase == PodPhase::Ready)
            .count()
            .max(1) as f64;
        let per_pod_sc = (sc_ns / ready_n) as u64;
        for p in &mut self.deps[d_ix].pods {
            if p.phase == PodPhase::Ready {
                p.sidecar_cpu_ns = p.sidecar_cpu_ns.saturating_add(per_pod_sc);
            }
        }
        (admitted, overflow, sc_lat)
    }

    /// Charges app CPU work (`base_app_s * served_tot`) evenly onto Ready pods of deployment.
    pub(crate) fn record_app_cpu(&mut self, c: usize, served_tot: f64, app_base_s: f64) {
        let Some(d) = self.deployment_for_checkout(c) else {
            return;
        };
        let ready_n = self.deps[d]
            .pods
            .iter()
            .filter(|p| p.phase == PodPhase::Ready)
            .count();
        if ready_n == 0 || served_tot <= 0.0 {
            return;
        }
        let per_pod_ns = ((served_tot * app_base_s * 1e9) / ready_n as f64) as u64;
        for p in &mut self.deps[d].pods {
            if p.phase == PodPhase::Ready {
                p.app_cpu_ns = p.app_cpu_ns.saturating_add(per_pod_ns);
            }
        }
    }

    /// Computes gateway + service mesh retry amplification factor for incoming checkout demand
    /// when latency exceeds `per_try_timeout_ms` or downstream fails, emitting hop retry metrics.
    pub(crate) fn step_http_retries(
        &mut self,
        k: usize,
        checkout_inflow: f64,
        req_lat_s: f64,
        err_frac: f64,
        m: &mut Metrics,
        h: &Handles,
    ) -> f64 {
        self.retry_wait_s = 0.0;
        let Some(kh) = &h.k8s else {
            return 1.0;
        };
        let mut amp = 1.0;
        // a failed try costs the request's latency, cut at the per-try timeout, then the backoff
        let try_wait_s = |pto_s: f64, backoff: &Backoff, max_r: u32, fail_share: f64| {
            let (mut wait, mut p) = (0.0, fail_share);
            for r in 1..=max_r as usize {
                wait += p * (req_lat_s.min(pto_s) + super::server::backoff_mean_s(backoff, r));
                p *= fail_share;
            }
            wait
        };
        let mut wait_s = 0.0;
        // Exact's gateway retries a sidecar overflow, so an overflowed request's earlier tries count here.
        // shortcut: the overflow lengthens the wait only, not `amp` or the retry counters (Flow
        // undercounts them against Exact), and an overflowed try is charged a full try's latency;
        // feed it into `fail_share` once Flow's overflow no longer runs away under the extra load
        let overflow = self
            .meshes
            .iter()
            .map(|m| m.overflow_frac)
            .fold(0.0, f64::max);
        for (g_ix, gw) in self.gateways.iter_mut().enumerate() {
            let max_r = gw.cfg.retry.retries;
            if max_r == 0 || checkout_inflow <= 0.0 {
                continue;
            }
            let pto_s = if gw.cfg.retry.per_try_timeout_ms > 0 {
                f64::from(gw.cfg.retry.per_try_timeout_ms) / 1e3
            } else {
                f64::from(gw.cfg.timeout_ms) / 1e3
            };
            let (fail_share, wait_share) = if req_lat_s > pto_s {
                (1.0, 1.0)
            } else {
                (
                    err_frac.clamp(0.0, 1.0),
                    (err_frac + overflow).clamp(0.0, 1.0),
                )
            };
            wait_s += try_wait_s(pto_s, &gw.cfg.retry.backoff, max_r, wait_share)
                .min(f64::from(gw.cfg.timeout_ms) / 1e3);
            if fail_share > 0.0 {
                let mut extra = 0.0;
                let mut p = fail_share;
                for _ in 0..max_r {
                    extra += p;
                    p *= fail_share;
                }
                let r_cnt = checkout_inflow * amp * extra;
                if r_cnt > 0.0 {
                    add_counter(m, kh.http.gateways[g_ix], &mut gw.retries_c, r_cnt);
                    amp *= 1.0 + extra;
                }
            }
        }
        for (m_ix, mesh) in self.meshes.iter_mut().enumerate() {
            let max_r = mesh.cfg.retry.retries;
            if max_r == 0 || checkout_inflow <= 0.0 {
                continue;
            }
            let pto_s = if mesh.cfg.retry.per_try_timeout_ms > 0 {
                f64::from(mesh.cfg.retry.per_try_timeout_ms) / 1e3
            } else {
                f64::INFINITY
            };
            // The mesh never retries its own overflow, so only real errors cost it tries.
            let fail_share = if req_lat_s > pto_s {
                1.0
            } else {
                err_frac.clamp(0.0, 1.0)
            };
            wait_s += try_wait_s(pto_s, &mesh.cfg.retry.backoff, max_r, fail_share);
            if fail_share > 0.0 {
                let budget_frac = f64::from(mesh.cfg.retry_budget_pct) / 100.0;
                let mut extra = 0.0;
                let mut p = fail_share;
                for _ in 0..max_r {
                    extra += p;
                    p *= fail_share;
                }
                extra = extra.min(budget_frac.max(extra * 0.5));
                let r_cnt = checkout_inflow * amp * extra;
                if r_cnt > 0.0 {
                    add_counter(m, kh.http.meshes[m_ix].retries, &mut mesh.retries_c, r_cnt);
                    mesh.retry_budget_hits += r_cnt;
                    amp *= 1.0 + extra;
                }
            }
        }
        let _ = k;
        // shortcut: gateway and mesh waits add up rather than nest (mesh tries inside each
        // gateway try); nest them if a design with both retrying ever needs the tail right
        self.retry_wait_s = wait_s;
        amp
    }

    /// Advances chaos, pod phases, rollouts, node provisioning, health probes, and HPA/KEDA at tick `k`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn step(
        &mut self,
        k: usize,
        db_probe_lat_s: &[f64],
        db_pool_exhausted: &[bool],
        queue_lags: &[f64],
        m: &mut Metrics,
        h: &Handles,
    ) {
        let now_ns = k as u64 * self.dt_ns;
        let kh = h.k8s.as_ref().expect("k8s handles");

        // 1. Node provisioning completions
        while self.prov_queue.front().is_some_and(|&t| t <= k) {
            self.prov_queue.pop_front();
            self.nodes.add_ready();
            self.ready_nodes += 1;
            self.provisioning_nodes = self.provisioning_nodes.saturating_sub(1);
        }

        // 2. Chaos start/end & pod_kill
        for (c_ix, ch) in self.chaos.iter_mut().enumerate() {
            if k == ch.at_tick {
                match ch.cfg_fault {
                    ChaosFault::PodKill { count } if !ch.pod_kill_done => {
                        ch.pod_kill_done = true;
                        kill_checkout_pods(
                            k,
                            now_ns,
                            count,
                            &mut self.deps,
                            &mut self.nodes,
                            &mut self.pod_events,
                        );
                    }
                    _ => {
                        ch.active = true;
                        m.set_gauge(kh.chaos_active[c_ix], 1.0);
                    }
                }
            }
            if ch.active && k >= ch.end_tick {
                ch.active = false;
                m.set_gauge(kh.chaos_active[c_ix], 0.0);
            }
        }

        let probe_chaos_delay = self.store_chaos().delay_s;

        // 3. Deployment rollouts & pod phase progressions
        let mut need_provision = false;
        for d_ix in 0..self.deps.len() {
            if self.deps[d_ix].rollout_at_tick == Some(k) {
                self.deps[d_ix].rev += 1;
                self.deps[d_ix].rollout_active = true;
                if let Rollout::RollingUpdate {
                    set_replicas: Some(target),
                    ..
                } = self.deps[d_ix].cfg.rollout
                {
                    self.deps[d_ix].desired = target;
                }
            }
            // Advance per-pod lifecycle & health probes
            let ep_lag = self.deps[d_ix].ep_lag_ticks;
            let pre_stop = self.deps[d_ix].pre_stop_ticks;
            let grace = self.deps[d_ix].grace_ticks;
            let sched_t = self.deps[d_ix].sched_ticks;
            let pull_t = self.deps[d_ix].pull_ticks;
            let init_t = self.deps[d_ix].init_ticks;
            let cpu_req = self.deps[d_ix].cfg.cpu_request_millis.unwrap_or(0);
            let mem_req = self.deps[d_ix].cfg.memory_request_mib;
            let pcfg = self.deps[d_ix].probes.map(|i| &self.probes[i]);
            let dt_s = self.dt_s;
            let box_id = self.deps[d_ix].box_id.clone();

            let (probe_latency, pool_exhausted) = match self.deps[d_ix].workload {
                Workload::Checkout(c) => {
                    (db_probe_lat_s[c] + probe_chaos_delay, db_pool_exhausted[c])
                }
                Workload::Worker(_) => (0.0, false),
            };
            let _ = (ep_lag, pre_stop);

            let mut any_transition = false;
            let mut restarts_now = 0u64;
            for slot in 0..self.deps[d_ix].slot_count {
                let pod = &mut self.deps[d_ix].pods[slot];
                if pod.phase == PodPhase::None {
                    continue;
                }
                if let Some(rm_t) = pod.endpoint_remove_tick
                    && k >= rm_t
                {
                    pod.endpoint_live = false;
                    pod.endpoint_remove_tick = None;
                }
                if pod.ejected_until_tick > 0 && k >= pod.ejected_until_tick {
                    pod.ejected_until_tick = 0;
                }
                let was_initializing = pod.stage == PodStage::AppInit;
                match pod.phase {
                    PodPhase::Pending => {
                        if let Some(nd) = self.nodes.bind(cpu_req, mem_req) {
                            pod.node = Some(nd);
                            let cached = self.nodes.cached(nd, d_ix as u16, pod.rev);
                            self.nodes.mark_cached(nd, d_ix as u16, pod.rev);
                            pod.phase = PodPhase::Starting;
                            pod.image_pull_ticks = if cached { 0 } else { pull_t };
                            pod.begin_startup(k, sched_t, init_t);
                            any_transition = true;
                        } else {
                            need_provision = true;
                        }
                    }
                    PodPhase::Starting if k >= pod.stage_done_tick => match pod.stage {
                        PodStage::Scheduling => {
                            pod.begin_startup(k, 0, init_t);
                        }
                        PodStage::ImagePull => {
                            pod.stage = PodStage::AppInit;
                            pod.stage_done_tick = k.saturating_add(init_t);
                        }
                        PodStage::AppInit => {
                            let wait_probe = pcfg.is_some_and(|c| {
                                (c.startup.enabled && !pod.startup_passed) || c.readiness.enabled
                            });
                            if wait_probe {
                                pod.phase = PodPhase::NotReady;
                                pod.stage = PodStage::Listening;
                                pod.endpoint_live = false;
                            } else {
                                pod.phase = PodPhase::Ready;
                                pod.stage = PodStage::Running;
                                pod.endpoint_live = true;
                                pod.ready_since_tick = k;
                                if self.pod_events.len() < POD_EVENTS_CAP {
                                    self.pod_events.push(PodEvent {
                                        t_ns: now_ns,
                                        box_id: box_id.clone(),
                                        pod: slot as u32,
                                        kind: PodEventKind::Ready,
                                    });
                                }
                                any_transition = true;
                            }
                        }
                        _ => {}
                    },
                    PodPhase::Terminating => {
                        if pod.grace_done_tick.is_some_and(|t| k >= t) {
                            if let Some(nd) = pod.node.take() {
                                self.nodes.release(nd, cpu_req, mem_req);
                            }
                            pod.phase = PodPhase::None;
                            pod.endpoint_live = false;
                            pod.grace_done_tick = None;
                            any_transition = true;
                        }
                    }
                    PodPhase::Backoff if k >= pod.stage_done_tick => {
                        pod.phase = PodPhase::Starting;
                        pod.stage = PodStage::AppInit;
                        pod.stage_done_tick = k.saturating_add(init_t);
                        pod.probe_fails = [0; 3];
                        pod.startup_passed = pcfg.is_none_or(|c| !c.startup.enabled);
                        any_transition = true;
                    }
                    _ => {}
                }

                let initializing =
                    pod.phase == PodPhase::Starting && pod.stage == PodStage::AppInit;
                if initializing && !was_initializing {
                    pod.started_ns = now_ns;
                    schedule_initial_probes(pod, pcfg, k, dt_s);
                }
                if let Some(pc) = pcfg
                    && (initializing || matches!(pod.phase, PodPhase::NotReady | PodPhase::Ready))
                {
                    let checks = [&pc.startup, &pc.liveness, &pc.readiness];
                    for (idx, pr) in checks.into_iter().enumerate() {
                        let startup = idx == 0;
                        let probe_active = if startup {
                            !pod.startup_passed
                        } else {
                            pod.startup_passed
                        };
                        if !pr.enabled || !probe_active {
                            continue;
                        }
                        if pod.next_probe_tick[idx].is_some_and(|due| k >= due) {
                            pod.next_probe_tick[idx] = Some(
                                k.saturating_add(ticks(f64::from(pr.period_ms) / 1e3, dt_s).max(1)),
                            );
                            if pod.probe_result[idx].is_none() {
                                let timeout = f64::from(pr.timeout_ms) / 1e3;
                                let (latency, fails) = if initializing {
                                    (0.0, true)
                                } else if pr.check == ProbeCheck::Database {
                                    let fails = pool_exhausted || probe_latency > timeout;
                                    (if fails { timeout } else { probe_latency }, fails)
                                } else {
                                    (0.0, false)
                                };
                                pod.probe_result[idx] =
                                    Some((k.saturating_add(ticks(latency, dt_s)), fails));
                            }
                        }
                        let Some((result_tick, fails)) = pod.probe_result[idx] else {
                            continue;
                        };
                        if k < result_tick {
                            continue;
                        }
                        pod.probe_result[idx] = None;
                        if fails {
                            pod.probe_fails[idx] += 1;
                            if pod.probe_fails[idx] >= pr.failure_threshold {
                                if idx == 2 {
                                    if pod.phase == PodPhase::Ready {
                                        pod.phase = PodPhase::NotReady;
                                        pod.endpoint_live = false;
                                        any_transition = true;
                                    }
                                } else {
                                    if now_ns.saturating_sub(pod.started_ns) >= BACKOFF_RESET_NS {
                                        pod.restart_no = 0;
                                    }
                                    pod.restart_no += 1;
                                    let bo_ns = backoff_delay_ns(pod.restart_no);
                                    let bo_t = ticks(bo_ns as f64 / 1e9, dt_s);
                                    pod.phase = PodPhase::Backoff;
                                    pod.stage = PodStage::Backoff;
                                    pod.stage_done_tick = k.saturating_add(bo_t);
                                    pod.endpoint_live = false;
                                    pod.next_probe_tick = [None; 3];
                                    pod.probe_result = [None; 3];
                                    restarts_now += 1;
                                    if self.pod_events.len() < POD_EVENTS_CAP {
                                        self.pod_events.push(PodEvent {
                                            t_ns: now_ns,
                                            box_id: box_id.clone(),
                                            pod: slot as u32,
                                            kind: PodEventKind::Restarted,
                                        });
                                    }
                                    any_transition = true;
                                    break;
                                }
                            }
                        } else {
                            pod.probe_fails[idx] = 0;
                            if idx == 0 {
                                pod.startup_passed = true;
                                if !pc.readiness.enabled && pod.phase != PodPhase::Ready {
                                    pod.phase = PodPhase::Ready;
                                    pod.stage = PodStage::Running;
                                    pod.endpoint_live = true;
                                    pod.ready_since_tick = k;
                                    any_transition = true;
                                }
                                if pc.liveness.enabled {
                                    pod.next_probe_tick[1] = Some(k.saturating_add(ticks(
                                        f64::from(pc.liveness.initial_delay_ms) / 1e3,
                                        dt_s,
                                    )));
                                }
                                if pc.readiness.enabled {
                                    pod.next_probe_tick[2] = Some(k.saturating_add(ticks(
                                        f64::from(pc.readiness.initial_delay_ms) / 1e3,
                                        dt_s,
                                    )));
                                }
                            } else if idx == 2 && pod.phase != PodPhase::Ready {
                                pod.phase = PodPhase::Ready;
                                pod.stage = PodStage::Running;
                                pod.endpoint_live = true;
                                pod.ready_since_tick = k;
                                if self.pod_events.len() < POD_EVENTS_CAP {
                                    self.pod_events.push(PodEvent {
                                        t_ns: now_ns,
                                        box_id: box_id.clone(),
                                        pod: slot as u32,
                                        kind: PodEventKind::Ready,
                                    });
                                }
                                any_transition = true;
                            }
                        }
                    }
                }
            }
            if restarts_now > 0 {
                self.deps[d_ix].restarts += restarts_now;
                add_counter(
                    m,
                    kh.deps[d_ix].restarts,
                    &mut self.deps[d_ix].restarts_carry,
                    restarts_now as f64,
                );
            }

            let extra = surge_pods(
                &self.deps[d_ix].cfg.rollout,
                self.deps[d_ix].desired,
                (k as f64 * dt_s * 1e3).round() as u64,
            );
            let resized = extra != self.deps[d_ix].extra;
            self.deps[d_ix].extra = extra;
            if self.deps[d_ix].rollout_at_tick == Some(k) || any_transition || resized {
                reconcile_dep(
                    k,
                    now_ns,
                    d_ix,
                    grace,
                    &mut self.deps[d_ix],
                    &mut self.nodes,
                    &self.probes,
                    &mut self.pod_events,
                    dt_s,
                );
            }
            for p in self.deps[d_ix].pods.iter_mut().filter(|p| p.preview) {
                p.endpoint_live = false;
            }
        }

        // 4. Autoscalers (CPU HPA & KEDA QueueLag)
        for a_ix in 0..self.hpas.len() {
            let d_ix = self.hpas[a_ix].dep;
            let ac = self.hpas[a_ix].cfg.clone();
            match ac.metric {
                ScaleMetric::Cpu { target_pct, source } => {
                    if k == 0 || !k.is_multiple_of(self.scrape_ticks) {
                        continue;
                    }
                    if self.hpas[a_ix].inert {
                        continue;
                    }
                    let app_req = self.deps[d_ix].cfg.cpu_request_millis.unwrap();
                    let sidecar_req = self.deps[d_ix]
                        .mesh
                        .map_or(0, |mi| self.meshes[mi].cfg.sidecar.cpu_request_millis);
                    let resource_req =
                        (SYNC_NS / 1000) * (u64::from(app_req) + u64::from(sidecar_req));
                    let req = match source {
                        CpuSource::Resource => resource_req,
                        CpuSource::ContainerResource => (SYNC_NS / 1000) * u64::from(app_req),
                    };
                    let samples = &mut self.hpas[a_ix].samples;
                    samples.clear();
                    let (mut tot_u, mut tot_r) = (0u64, 0u64);
                    for (slot, pod) in self.deps[d_ix].pods.iter_mut().enumerate() {
                        let app = std::mem::take(&mut pod.app_cpu_ns);
                        let sc = std::mem::take(&mut pod.sidecar_cpu_ns);
                        let res_u = app.saturating_add(sc);
                        let usage = match source {
                            CpuSource::Resource => res_u,
                            CpuSource::ContainerResource => app,
                        };
                        let sample = match pod.phase {
                            PodPhase::None | PodPhase::Terminating => None,
                            PodPhase::Ready
                                if k.saturating_sub(pod.ready_since_tick) >= self.scrape_ticks =>
                            {
                                tot_u = tot_u.saturating_add(usage);
                                tot_r = tot_r.saturating_add(req);
                                Some(PodSample::Metric {
                                    usage,
                                    request: req,
                                })
                            }
                            PodPhase::Ready => Some(PodSample::Missing { request: req }),
                            _ => Some(PodSample::Unready { request: req }),
                        };
                        if let Some(&g) = kh.hpa[a_ix].cpu_pct.get(slot) {
                            let pct = if matches!(sample, Some(PodSample::Metric { .. })) {
                                res_u as f64 * 100.0 / resource_req.max(1) as f64
                            } else {
                                0.0
                            };
                            m.set_gauge(g, pct);
                        }
                        if let Some(s) = sample {
                            samples.push(s);
                        }
                    }
                    let pct = if tot_r == 0 {
                        0.0
                    } else {
                        tot_u as f64 * 100.0 / tot_r as f64
                    };
                    self.hpas[a_ix].last_metric_pct = pct;
                    m.set_gauge(kh.hpa[a_ix].metric_pct, pct);
                    let cur = self.deps[d_ix].desired;
                    let rec = recommend(cur, target_pct, &self.hpas[a_ix].samples);
                    let desired = decide(
                        cur,
                        rec,
                        &mut self.hpas[a_ix].stabilizer,
                        now_ns,
                        u64::from(ac.scale_down_window_ms) * 1_000_000,
                        ac.min_replicas,
                        ac.max_replicas,
                    );
                    if desired != cur {
                        self.apply_scale(k, now_ns, a_ix, desired, m, kh);
                    }
                }
                ScaleMetric::QueueLag {
                    lag_threshold,
                    activation_lag_threshold,
                    cooldown_ms,
                    allow_idle_consumers,
                    ..
                } => {
                    let Workload::Worker(w) = self.deps[d_ix].workload else {
                        continue;
                    };
                    let lag = queue_lags.get(w).copied().unwrap_or(0.0).round() as u64;
                    if k > 0 && k.is_multiple_of(self.hpas[a_ix].poll_ticks) {
                        if lag == 0 {
                            self.hpas[a_ix].idle_since_ns.get_or_insert(now_ns);
                        } else {
                            self.hpas[a_ix].idle_since_ns = None;
                        }
                        if let Some(target) = activation(
                            self.deps[d_ix].desired,
                            lag,
                            u64::from(activation_lag_threshold),
                            self.hpas[a_ix].idle_since_ns,
                            now_ns,
                            u64::from(cooldown_ms) * 1_000_000,
                            ac.min_replicas,
                        ) {
                            self.apply_scale(k, now_ns, a_ix, target, m, kh);
                        }
                    }
                    if k > 0 && k.is_multiple_of(self.scrape_ticks) {
                        let cur = self.deps[d_ix].desired;
                        let rec = recommend_average(cur, lag, u64::from(lag_threshold));
                        let max_r = cap(ac.max_replicas, 256, allow_idle_consumers);
                        let desired = decide(
                            cur,
                            rec,
                            &mut self.hpas[a_ix].stabilizer,
                            now_ns,
                            u64::from(ac.scale_down_window_ms) * 1_000_000,
                            ac.min_replicas,
                            max_r,
                        );
                        if desired != cur {
                            self.apply_scale(k, now_ns, a_ix, desired, m, kh);
                        }
                    }
                }
            }
        }

        if need_provision {
            self.provision_nodes(k);
        }

        // 5. Update bounds & gauges
        for (d_ix, df) in self.deps.iter_mut().enumerate() {
            let mut counts = [0u32; 4];
            for (slot, pod) in df.pods.iter().enumerate() {
                if let Some(&g) = kh.deps[d_ix].pod_phase.get(slot) {
                    m.set_gauge(g, f64::from(pod.phase as u8));
                }
                match pod.phase {
                    PodPhase::Pending => counts[0] += 1,
                    PodPhase::Starting | PodPhase::NotReady | PodPhase::Backoff => counts[1] += 1,
                    PodPhase::Ready => counts[2] += 1,
                    PodPhase::Terminating => counts[3] += 1,
                    PodPhase::None => {}
                }
            }
            for (i, &c) in counts.iter().enumerate() {
                m.set_gauge(kh.deps[d_ix].pods[i], f64::from(c));
            }
            m.set_gauge(kh.deps[d_ix].desired, f64::from(df.desired + df.extra));
            let ready = counts[2];
            df.min_ready = df.min_ready.min(ready);
            df.max_ready = df.max_ready.max(ready);
            df.final_ready = ready;
            if df.rollout_active {
                df.min_ready_during_rollout = Some(
                    df.min_ready_during_rollout
                        .map_or(ready, |mv| mv.min(ready)),
                );
            }
        }
        if let Some([g_ready, g_prov]) = kh.nodes {
            m.set_gauge(g_ready, f64::from(self.ready_nodes));
            m.set_gauge(g_prov, f64::from(self.provisioning_nodes));
        }
        for (a_ix, hpa) in self.hpas.iter().enumerate() {
            m.set_gauge(kh.hpa[a_ix].desired, f64::from(self.deps[hpa.dep].desired));
            m.set_gauge(kh.hpa[a_ix].inert, if hpa.inert { 1.0 } else { 0.0 });
        }
    }

    fn apply_scale(
        &mut self,
        k: usize,
        now_ns: u64,
        a_ix: usize,
        desired: u32,
        m: &mut Metrics,
        kh: &crate::k8s::K8sHandles,
    ) {
        let d_ix = self.hpas[a_ix].dep;
        let cur = self.deps[d_ix].desired;
        if desired == cur {
            return;
        }
        self.deps[d_ix].desired = desired;
        self.hpas[a_ix].last_desired = desired;
        if self.scale_events.len() < SCALE_EVENTS_CAP {
            self.scale_events.push(ScaleEvent {
                t_ns: now_ns,
                box_id: self.hpas[a_ix].box_id.clone(),
                from: cur,
                to: desired,
            });
        }
        m.set_gauge(kh.hpa[a_ix].desired, f64::from(desired));
        let grace = self.deps[d_ix].grace_ticks;
        reconcile_dep(
            k,
            now_ns,
            d_ix,
            grace,
            &mut self.deps[d_ix],
            &mut self.nodes,
            &self.probes,
            &mut self.pod_events,
            self.dt_s,
        );
    }

    fn provision_nodes(&mut self, k: usize) {
        let Some(cfg) = &self.cluster_cfg else {
            return;
        };
        let (NodeAutoscaler::Karpenter { max_nodes, .. }
        | NodeAutoscaler::ClusterAutoscaler { max_nodes, .. }) = cfg.node_autoscaler
        else {
            return;
        };
        let (mut p_cpu, mut p_mem) = (0u64, 0u64);
        for d in &self.deps {
            let pending = d
                .pods
                .iter()
                .filter(|p| p.phase == PodPhase::Pending)
                .count() as u64;
            p_cpu += pending * u64::from(d.cfg.cpu_request_millis.unwrap_or(0));
            p_mem += pending * u64::from(d.cfg.memory_request_mib);
        }
        let add = nodes_needed(
            p_cpu,
            p_mem,
            cfg.node_cpu_millis,
            cfg.node_memory_mib,
            self.ready_nodes,
            self.provisioning_nodes,
            max_nodes,
        );
        for _ in 0..add {
            self.provisioning_nodes += 1;
            self.prov_queue.push_back(k.saturating_add(self.prov_ticks));
        }
    }

    pub(crate) fn summary(&self) -> K8sSummary {
        K8sSummary {
            deployments: self
                .deps
                .iter()
                .map(|df| failcraft_schema::DeploymentOutcome {
                    id: df.box_id.clone(),
                    pods_created: df.pods_created,
                    restarts: df.restarts,
                    min_ready: df.min_ready,
                    max_ready: df.max_ready,
                    final_ready: df.final_ready,
                    rollout_done_ns: df.rollout_done_ns,
                    min_ready_during_rollout: df.min_ready_during_rollout,
                })
                .collect(),
            scale_events: self.scale_events.clone(),
            pod_events: self.pod_events.clone(),
        }
    }
}

fn schedule_initial_probes(
    pod: &mut FlowPod,
    pcfg: Option<&HealthProbesConfig>,
    k: usize,
    dt_s: f64,
) {
    let Some(pc) = pcfg else {
        return;
    };
    if pc.startup.enabled {
        pod.next_probe_tick[0] =
            Some(k.saturating_add(ticks(f64::from(pc.startup.initial_delay_ms) / 1e3, dt_s)));
        pod.next_probe_tick[1] = None;
        pod.next_probe_tick[2] = None;
    } else {
        pod.next_probe_tick[0] = None;
        pod.next_probe_tick[1] = pc.liveness.enabled.then_some(
            k.saturating_add(ticks(f64::from(pc.liveness.initial_delay_ms) / 1e3, dt_s)),
        );
        pod.next_probe_tick[2] = pc.readiness.enabled.then_some(
            k.saturating_add(ticks(f64::from(pc.readiness.initial_delay_ms) / 1e3, dt_s)),
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn reconcile_dep(
    k: usize,
    now_ns: u64,
    d_ix: usize,
    grace: usize,
    df: &mut DepFlow,
    nodes: &mut Nodes,
    probes: &[HealthProbesConfig],
    pod_events: &mut Vec<PodEvent>,
    dt_s: f64,
) {
    let cpu_req = df.cfg.cpu_request_millis.unwrap_or(0);
    let mem_req = df.cfg.memory_request_mib;
    let pcfg = df.probes.map(|i| &probes[i]);

    if df.rollout_active {
        let (surge, unavail) = match df.cfg.rollout {
            Rollout::RollingUpdate {
                max_surge_pct,
                max_unavailable_pct,
                ..
            } => (max_surge_pct, max_unavailable_pct),
            _ => (25, 25),
        };
        // as Exact's `reconcile_rollout`: re-sync until neither ReplicaSet can scale
        for _ in 0..4 {
            let mut counts = RsCounts {
                old: 0,
                old_ready: 0,
                new: 0,
                new_ready: 0,
            };
            for p in &df.pods {
                if matches!(p.phase, PodPhase::None | PodPhase::Terminating) {
                    continue;
                }
                if p.rev < df.rev {
                    counts.old += 1;
                    if p.phase == PodPhase::Ready {
                        counts.old_ready += 1;
                    }
                } else {
                    counts.new += 1;
                    if p.phase == PodPhase::Ready {
                        counts.new_ready += 1;
                    }
                }
            }
            let step = reconcile(df.desired, surge, unavail, counts);
            if step.done {
                df.rollout_active = false;
                if df.rollout_done_ns.is_none() {
                    df.rollout_done_ns = Some(now_ns);
                }
                break;
            }
            for _ in 0..step.create_new {
                spawn_pod(k, now_ns, d_ix, df, nodes, pcfg, pod_events, dt_s);
            }
            for _ in 0..step.delete_old_unready {
                terminate_one(
                    k, now_ns, df, true, false, grace, nodes, cpu_req, mem_req, pod_events,
                );
            }
            for _ in 0..step.delete_old_ready {
                terminate_one(
                    k, now_ns, df, true, true, grace, nodes, cpu_req, mem_req, pod_events,
                );
            }
            if step.create_new == 0 && step.delete_old_unready == 0 && step.delete_old_ready == 0 {
                break;
            }
        }
    } else {
        let cur_active = df
            .pods
            .iter()
            .filter(|p| !matches!(p.phase, PodPhase::None | PodPhase::Terminating))
            .count() as u32;
        let target = df.desired + df.extra;
        if target > cur_active {
            for _ in 0..(target - cur_active) {
                spawn_pod(k, now_ns, d_ix, df, nodes, pcfg, pod_events, dt_s);
            }
        } else if target < cur_active {
            for _ in 0..(cur_active - target) {
                if !terminate_one(
                    k, now_ns, df, false, false, grace, nodes, cpu_req, mem_req, pod_events,
                ) {
                    terminate_one(
                        k, now_ns, df, false, true, grace, nodes, cpu_req, mem_req, pod_events,
                    );
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn spawn_pod(
    k: usize,
    now_ns: u64,
    d_ix: usize,
    df: &mut DepFlow,
    nodes: &mut Nodes,
    pcfg: Option<&HealthProbesConfig>,
    pod_events: &mut Vec<PodEvent>,
    dt_s: f64,
) {
    let Some(slot) = df.pods.iter().position(|p| p.phase == PodPhase::None) else {
        return;
    };
    let cpu_req = df.cfg.cpu_request_millis.unwrap_or(0);
    let mem_req = df.cfg.memory_request_mib;
    let node = nodes.bind(cpu_req, mem_req);
    let stable = df
        .pods
        .iter()
        .filter(|p| !matches!(p.phase, PodPhase::None | PodPhase::Terminating) && !p.preview)
        .count() as u32;
    let preview = is_blue_green(&df.cfg.rollout) && stable >= df.desired;
    let p = &mut df.pods[slot];
    *p = FlowPod::empty();
    p.preview = preview;
    p.rev = df.rev;
    p.node = node;
    p.started_ns = now_ns;
    p.startup_passed = pcfg.is_none_or(|c| !c.startup.enabled);
    df.pods_created += 1;
    if pod_events.len() < POD_EVENTS_CAP {
        pod_events.push(PodEvent {
            t_ns: now_ns,
            box_id: df.box_id.clone(),
            pod: slot as u32,
            kind: PodEventKind::Created,
        });
    }
    if let Some(nd) = node {
        let cached = nodes.cached(nd, d_ix as u16, df.rev);
        nodes.mark_cached(nd, d_ix as u16, df.rev);
        p.phase = PodPhase::Starting;
        if df.sched_ticks == 0 && (cached || df.pull_ticks == 0) && df.init_ticks == 0 {
            let wait_probe = pcfg.is_some_and(|c| c.startup.enabled || c.readiness.enabled);
            if wait_probe {
                p.phase = PodPhase::NotReady;
                p.stage = PodStage::Listening;
            } else {
                p.phase = PodPhase::Ready;
                p.stage = PodStage::Running;
                p.endpoint_live = true;
                p.ready_since_tick = k;
            }
            schedule_initial_probes(p, pcfg, k, dt_s);
        } else {
            p.image_pull_ticks = if cached { 0 } else { df.pull_ticks };
            p.begin_startup(k, df.sched_ticks, df.init_ticks);
            if p.stage == PodStage::AppInit {
                schedule_initial_probes(p, pcfg, k, dt_s);
            }
        }
    } else {
        p.phase = PodPhase::Pending;
        p.stage = PodStage::Scheduling;
    }
}

#[allow(clippy::too_many_arguments)]
fn terminate_one(
    k: usize,
    now_ns: u64,
    df: &mut DepFlow,
    old_only: bool,
    ready_match: bool,
    grace: usize,
    nodes: &mut Nodes,
    cpu_req: u32,
    mem_req: u32,
    pod_events: &mut Vec<PodEvent>,
) -> bool {
    let find = |preview_only: bool| {
        df.pods.iter().position(|p| {
            if matches!(p.phase, PodPhase::None | PodPhase::Terminating) {
                return false;
            }
            if (preview_only && !p.preview) || (old_only && p.rev >= df.rev) {
                return false;
            }
            (p.phase == PodPhase::Ready) == ready_match
        })
    };
    let slot = find(true).or_else(|| find(false));
    let Some(slot) = slot else {
        return false;
    };
    let p = &mut df.pods[slot];
    if p.phase == PodPhase::Pending {
        p.phase = PodPhase::None;
        p.endpoint_live = false;
        return true;
    }
    p.phase = PodPhase::Terminating;
    p.stage = PodStage::Terminating;
    if p.endpoint_live {
        if df.ep_lag_ticks == 0 {
            p.endpoint_live = false;
        } else {
            p.endpoint_remove_tick = Some(k.saturating_add(df.ep_lag_ticks));
        }
    }
    let drain_done = k.saturating_add(df.pre_stop_ticks.max(grace));
    if grace == 0 && df.pre_stop_ticks == 0 {
        if let Some(nd) = p.node.take() {
            nodes.release(nd, cpu_req, mem_req);
        }
        p.phase = PodPhase::None;
        p.endpoint_live = false;
    } else {
        p.grace_done_tick = Some(drain_done);
    }
    if pod_events.len() < POD_EVENTS_CAP {
        pod_events.push(PodEvent {
            t_ns: now_ns,
            box_id: df.box_id.clone(),
            pod: slot as u32,
            kind: PodEventKind::Killed,
        });
    }
    true
}

fn kill_checkout_pods(
    k: usize,
    now_ns: u64,
    count: u32,
    deps: &mut [DepFlow],
    nodes: &mut Nodes,
    pod_events: &mut Vec<PodEvent>,
) {
    let mut rem = count;
    for df in deps.iter_mut() {
        if !matches!(df.workload, Workload::Checkout(_)) {
            continue;
        }
        let cpu_req = df.cfg.cpu_request_millis.unwrap_or(0);
        let mem_req = df.cfg.memory_request_mib;
        let ep_lag = df.ep_lag_ticks;
        let grace = df.grace_ticks;
        while rem > 0 {
            if !terminate_one(
                k,
                now_ns,
                df,
                false,
                true,
                grace.min(ep_lag.max(1)),
                nodes,
                cpu_req,
                mem_req,
                pod_events,
            ) {
                break;
            }
            rem -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::round_robin_single_slot_loss;

    #[test]
    fn round_robin_losses_for_two_pods_match_the_poisson_parity_formula() {
        for load in [0.0, 0.1, 1.0, 10.0, 1_000.0] {
            // floor(N/2) = (N - indicator(N is odd)) / 2.
            let expected = load / 2.0 - (1.0 - libm::exp(-2.0 * load)) / 4.0;
            let actual = round_robin_single_slot_loss(load, 2);
            assert!((actual - expected / (1.0 + expected)).abs() < 1e-11);
        }
    }
}
