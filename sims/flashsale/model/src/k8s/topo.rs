//! K2/K19: validation and topology resolution for Kubernetes boxes (`cluster`, `deployment`,
//! `autoscaler`, `health_probes`, `gateway`, `service_mesh`, `chaos`).

use failcraft_schema::{
    AutoscalerConfig, Backoff, BoxConfig, BoxSpec, CanaryStep, ChaosConfig, ChaosFault,
    ChaosTarget, ClusterConfig, DeploymentConfig, GatewayConfig, HealthProbesConfig, HopRetry,
    NodeAutoscaler, Probe, ProbeCheck, Role, Rollout, ScaleMetric, ServiceMeshConfig,
};

use crate::validate::{Kind, Target};
use crate::values::{MAX_POOL_TOTAL, dist, positive, prob};

pub const MAX_PODS: u32 = 256;
const MAX_NODES: u32 = 1000;
const MAX_SCALE_DOWN_WINDOW_MS: u32 = 3_600_000;
const MAX_CANARY_STEPS: usize = 32;

#[derive(Clone, Debug)]
pub struct DepTopo {
    pub box_ix: usize,
    pub cfg: DeploymentConfig,
    pub workload: Workload,
    /// Index into `K8sTopo::autoscalers`.
    pub autoscaler: Option<usize>,
    /// Index into `K8sTopo::probes`.
    pub probes: Option<usize>,
    /// Index into `K8sTopo::meshes`.
    pub mesh: Option<usize>,
    pub max_pods: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Workload {
    Checkout(usize),
    Worker(usize),
}

impl DepTopo {
    /// Active pods (`max_pods`) plus concurrent `Terminating` pods draining under `grace_ms`.
    pub(crate) fn pod_slots(&self) -> u32 {
        self.max_pods.saturating_mul(2)
    }
}

#[derive(Clone, Debug)]
pub struct GwTopo {
    pub box_ix: usize,
    pub cfg: GatewayConfig,
    pub targets: Vec<Target>,
}

#[derive(Clone, Debug, Default)]
pub struct K8sTopo {
    pub cluster: Option<(usize, ClusterConfig)>,
    pub deployments: Vec<DepTopo>,
    pub autoscalers: Vec<(usize, AutoscalerConfig, usize /* deployment */)>,
    pub probes: Vec<(usize, HealthProbesConfig)>,
    pub meshes: Vec<(usize, ServiceMeshConfig)>,
    pub gateways: Vec<GwTopo>,
    pub chaos: Vec<(usize, ChaosConfig)>,
}

impl K8sTopo {
    pub fn is_empty(&self) -> bool {
        self.cluster.is_none()
            && self.deployments.is_empty()
            && self.autoscalers.is_empty()
            && self.probes.is_empty()
            && self.meshes.is_empty()
            && self.gateways.is_empty()
            && self.chaos.is_empty()
    }

    pub fn managing(&self, checkout: usize) -> Option<usize> {
        self.deployments
            .iter()
            .position(|d| d.workload == Workload::Checkout(checkout))
    }
    pub fn managing_worker(&self, worker: usize) -> Option<usize> {
        self.deployments
            .iter()
            .position(|d| d.workload == Workload::Worker(worker))
    }
}

pub(crate) fn max_pods(
    dep: &DeploymentConfig,
    checkout_replicas: u32,
    autoscaler: Option<&AutoscalerConfig>,
) -> u32 {
    let mut base = checkout_replicas;
    if let Some(a) = autoscaler {
        base = base.max(a.max_replicas);
    }
    if let Rollout::RollingUpdate {
        set_replicas: Some(n),
        ..
    } = dep.rollout
    {
        base = base.max(n);
    }
    let surge = match dep.rollout {
        Rollout::RollingUpdate { max_surge_pct, .. } => {
            (u64::from(base) * u64::from(max_surge_pct)).div_ceil(100)
        }
        // canary pods (< the stable set) or the blue-green preview set
        Rollout::Canary { .. } | Rollout::BlueGreen { .. } => u64::from(base),
        _ => 0,
    };
    u64::from(base)
        .saturating_add(surge)
        .min(u64::from(u32::MAX)) as u32
}

/// K1/K12/K19 graph and value rules, running after P2b's graph rules (in fixed order).
#[allow(clippy::too_many_arguments)]
pub(crate) fn check(
    boxes: &[BoxSpec],
    kinds: &[Kind],
    links: &[(usize, usize, Role)],
    out: &dyn Fn(usize, Role) -> Vec<usize>,
    http: &[Vec<usize>],
    has_checkout_db: &dyn Fn(usize) -> bool,
) -> Result<(), String> {
    let n = boxes.len();
    let id = |i: usize| boxes[i].id.as_str();
    let of_kind = |k: Kind| (0..n).filter(move |&i| kinds[i] == k);
    let callers = |to: usize, role: Role| -> Vec<usize> {
        links
            .iter()
            .filter(|&&(_, t, r)| t == to && r == role)
            .map(|&(f, _, _)| f)
            .collect()
    };

    // Graph rules 1..12 (Plan order).
    if of_kind(Kind::Cluster).count() > 1 {
        return Err("design: at most one cluster box".into());
    }
    for i in of_kind(Kind::Deployment) {
        if out(i, Role::Manages).len() != 1 {
            return Err(format!("{}: needs exactly one manages link", id(i)));
        }
    }
    for i in of_kind(Kind::Deployment) {
        if let BoxConfig::Deployment(c) = &boxes[i].config
            && matches!(
                c.rollout,
                Rollout::Canary { .. } | Rollout::BlueGreen { .. }
            )
            && kinds[out(i, Role::Manages)[0]] != Kind::Checkout
        {
            return Err(format!(
                "{}: canary and blue_green rollouts need a checkout workload",
                id(i)
            ));
        }
    }
    for i in of_kind(Kind::Checkout).chain(of_kind(Kind::Worker)) {
        if callers(i, Role::Manages).len() > 1 {
            return Err(format!("{}: managed by more than one deployment", id(i)));
        }
    }
    for i in of_kind(Kind::Autoscaler) {
        if out(i, Role::Scales).len() != 1 {
            return Err(format!("{}: needs exactly one scales link", id(i)));
        }
    }
    for i in of_kind(Kind::Deployment) {
        if callers(i, Role::Scales).len() > 1 {
            return Err(format!("{}: scaled by more than one autoscaler", id(i)));
        }
    }
    for i in of_kind(Kind::HealthProbes) {
        if out(i, Role::Probes).len() != 1 {
            return Err(format!("{}: needs exactly one probes link", id(i)));
        }
    }
    for i in of_kind(Kind::Deployment) {
        if callers(i, Role::Probes).len() > 1 {
            return Err(format!("{}: more than one health_probes box", id(i)));
        }
    }
    for i in of_kind(Kind::ServiceMesh) {
        if out(i, Role::Sidecar).len() != 1 {
            return Err(format!("{}: needs exactly one sidecar link", id(i)));
        }
    }
    for i in of_kind(Kind::Deployment) {
        if callers(i, Role::Sidecar).len() > 1 {
            return Err(format!("{}: more than one service_mesh box", id(i)));
        }
    }
    for i in of_kind(Kind::Gateway) {
        if http[i].is_empty() {
            return Err(format!("{}: needs at least one http target", id(i)));
        }
    }
    for (i, b) in boxes.iter().enumerate() {
        let BoxConfig::Chaos(c) = &b.config else {
            continue;
        };
        let (role_ok, role_name) = match c.target {
            ChaosTarget::Checkout => (of_kind(Kind::Checkout).next().is_some(), "checkout"),
            ChaosTarget::StockStore => (
                links.iter().any(|&(_, _, r)| r == Role::StockStore),
                "stock_store",
            ),
            ChaosTarget::PaymentProvider => (
                links.iter().any(|&(_, _, r)| r == Role::PaymentProvider),
                "payment_provider",
            ),
        };
        if !role_ok {
            return Err(format!("{}: no box plays {role_name}", id(i)));
        }
        if matches!(c.fault, ChaosFault::PodKill { .. })
            && !of_kind(Kind::Deployment).any(|d| kinds[out(d, Role::Manages)[0]] == Kind::Checkout)
        {
            return Err(format!(
                "{}: pod_kill needs a checkout managed by a deployment",
                id(i)
            ));
        }
    }
    // Ruling P2d-6: a database probe needs a managed checkout with a DB connection.
    for (i, b) in boxes.iter().enumerate() {
        let BoxConfig::HealthProbes(pc) = &b.config else {
            continue;
        };
        let uses_db = [&pc.liveness, &pc.readiness, &pc.startup]
            .into_iter()
            .any(|p| p.enabled && p.check == ProbeCheck::Database);
        if uses_db {
            let dep = out(i, Role::Probes)[0];
            let co = out(dep, Role::Manages)[0];
            if !has_checkout_db(co) {
                return Err(format!(
                    "{}: a database probe needs a checkout with a database connection",
                    id(i)
                ));
            }
        }
    }

    // Value rules.
    for (i, b) in boxes.iter().enumerate() {
        check_box_values(id(i), &b.config)?;
    }

    // Pod budget + pool budget per deployment.
    for (i, b) in boxes.iter().enumerate() {
        let BoxConfig::Deployment(dep) = &b.config else {
            continue;
        };
        let co_ix = out(i, Role::Manages)[0];
        let (replicas, pool_size, concurrency) = match &boxes[co_ix].config {
            BoxConfig::Checkout(co) => (co.replicas, co.pool_size, None),
            BoxConfig::Worker(w) => (w.replicas, w.pool_size, Some(w.concurrency)),
            _ => unreachable!("validated workload"),
        };
        let hpa = callers(i, Role::Scales)
            .first()
            .and_then(|&h| match &boxes[h].config {
                BoxConfig::Autoscaler(a) => Some(a),
                _ => None,
            });
        if hpa.is_some_and(|h| matches!(h.metric, ScaleMetric::QueueLag { .. }))
            && concurrency.is_none()
        {
            return Err(format!(
                "{}: queue_lag needs a deployment that manages a worker",
                id(callers(i, Role::Scales)[0])
            ));
        }
        if concurrency.is_some()
            && (!callers(i, Role::Probes).is_empty() || !callers(i, Role::Sidecar).is_empty())
        {
            return Err(format!(
                "{}: worker deployments do not support HTTP probes or sidecars",
                id(i)
            ));
        }
        let mp = max_pods(dep, replicas, hpa);
        if mp > MAX_PODS {
            return Err(format!("{}: at most {MAX_PODS} pods (max_pods)", id(i)));
        }
        if u64::from(mp) * u64::from(pool_size) > MAX_POOL_TOTAL {
            return Err(format!(
                "{}: max_pods × pool_size must be ≤ {MAX_POOL_TOTAL}",
                id(co_ix)
            ));
        }
        if concurrency.is_some_and(|n| u64::from(mp) * u64::from(n) > 100_000) {
            return Err(format!(
                "{}: max_pods × concurrency must be ≤ 100000",
                id(i)
            ));
        }
    }

    Ok(())
}

fn check_box_values(who: &str, cfg: &BoxConfig) -> Result<(), String> {
    match cfg {
        BoxConfig::Cluster(c) => {
            positive(who, "nodes", c.nodes)?;
            if c.nodes > MAX_NODES {
                return Err(format!("{who}: nodes must be ≤ {MAX_NODES}"));
            }
            positive(who, "node_cpu_millis", c.node_cpu_millis)?;
            positive(who, "node_memory_mib", c.node_memory_mib)?;
            if let NodeAutoscaler::Karpenter {
                max_nodes,
                provision_time,
            }
            | NodeAutoscaler::ClusterAutoscaler {
                max_nodes,
                provision_time,
            } = &c.node_autoscaler
            {
                dist(who, "node_autoscaler.provision_time", provision_time)?;
                if *max_nodes < c.nodes || *max_nodes > MAX_NODES {
                    return Err(format!(
                        "{who}: node_autoscaler.max_nodes must be ≥ nodes and ≤ {MAX_NODES}"
                    ));
                }
            }
            Ok(())
        }
        BoxConfig::Deployment(c) => {
            positive(who, "memory_request_mib", c.memory_request_mib)?;
            if let Some(req) = c.cpu_request_millis {
                positive(who, "cpu_request_millis", req)?;
            }
            if let Some(lim) = c.cpu_limit_millis {
                positive(who, "cpu_limit_millis", lim)?;
                if let Some(req) = c.cpu_request_millis
                    && lim < req
                {
                    return Err(format!(
                        "{who}: cpu_limit_millis must be ≥ cpu_request_millis"
                    ));
                }
            }
            dist(who, "startup.scheduling", &c.startup.scheduling)?;
            dist(who, "startup.image_pull", &c.startup.image_pull)?;
            dist(who, "startup.app_init", &c.startup.app_init)?;
            if c.termination.grace_ms < c.termination.pre_stop_ms {
                return Err(format!(
                    "{who}: termination.grace_ms must be ≥ termination.pre_stop_ms"
                ));
            }
            check_argo(who, &c.rollout)?;
            if let Rollout::RollingUpdate {
                max_surge_pct,
                max_unavailable_pct,
                ..
            } = c.rollout
            {
                if max_surge_pct > 100 || max_unavailable_pct > 100 {
                    return Err(format!(
                        "{who}: rollout surge and unavailable must be ≤ 100"
                    ));
                }
                if max_surge_pct == 0 && max_unavailable_pct == 0 {
                    return Err(format!(
                        "{who}: rollout max_surge_pct and max_unavailable_pct cannot both be 0"
                    ));
                }
            }
            Ok(())
        }
        BoxConfig::Autoscaler(c) => {
            positive(who, "max_replicas", c.max_replicas)?;
            if c.min_replicas > c.max_replicas {
                return Err(format!("{who}: min_replicas must be ≤ max_replicas"));
            }
            if c.scale_down_window_ms > MAX_SCALE_DOWN_WINDOW_MS {
                return Err(format!(
                    "{who}: scale_down_window_ms must be ≤ {MAX_SCALE_DOWN_WINDOW_MS}"
                ));
            }
            match c.metric {
                ScaleMetric::Cpu { target_pct, .. } => {
                    if c.min_replicas == 0 {
                        return Err(format!("{who}: min_replicas must be > 0 for a cpu metric"));
                    }
                    if target_pct == 0 || target_pct > 1000 {
                        return Err(format!("{who}: target_pct must be in 1..=1000"));
                    }
                }
                ScaleMetric::QueueLag {
                    lag_threshold,
                    polling_interval_ms,
                    ..
                } => {
                    positive(who, "metric.lag_threshold", lag_threshold)?;
                    positive(who, "metric.polling_interval_ms", polling_interval_ms)?;
                }
            }
            Ok(())
        }
        BoxConfig::HealthProbes(c) => {
            for (name, p) in [
                ("liveness", &c.liveness),
                ("readiness", &c.readiness),
                ("startup", &c.startup),
            ] {
                check_probe(who, name, p)?;
            }
            Ok(())
        }
        BoxConfig::Gateway(c) => {
            positive(who, "timeout_ms", c.timeout_ms)?;
            check_hop_retry(who, &c.retry)
        }
        BoxConfig::ServiceMesh(c) => {
            check_hop_retry(who, &c.retry)?;
            if c.retry_budget_pct > 100 {
                return Err(format!("{who}: retry_budget_pct must be ≤ 100"));
            }
            if c.outlier.max_ejection_pct > 100 {
                return Err(format!("{who}: outlier.max_ejection_pct must be ≤ 100"));
            }
            if c.outlier.enabled {
                positive(who, "outlier.consecutive_5xx", c.outlier.consecutive_5xx)?;
                positive(who, "outlier.base_ejection_ms", c.outlier.base_ejection_ms)?;
            }
            positive(who, "sidecar.max_concurrency", c.sidecar.max_concurrency)?;
            positive(
                who,
                "sidecar.cpu_request_millis",
                c.sidecar.cpu_request_millis,
            )?;
            positive(who, "sidecar.cpu_limit_millis", c.sidecar.cpu_limit_millis)?;
            if c.sidecar.cpu_limit_millis < c.sidecar.cpu_request_millis {
                return Err(format!(
                    "{who}: sidecar.cpu_limit_millis must be ≥ sidecar.cpu_request_millis"
                ));
            }
            dist(who, "sidecar.cpu_per_request", &c.sidecar.cpu_per_request)
        }
        BoxConfig::Chaos(c) => match &c.fault {
            ChaosFault::PodKill { count } => positive(who, "fault.count", *count),
            ChaosFault::Latency { duration_ms, add } => {
                positive(who, "fault.duration_ms", *duration_ms)?;
                dist(who, "fault.add", add)
            }
            ChaosFault::Loss {
                duration_ms,
                prob: p,
            }
            | ChaosFault::Reset {
                duration_ms,
                prob: p,
            } => {
                positive(who, "fault.duration_ms", *duration_ms)?;
                prob(who, "fault.prob", *p)
            }
            ChaosFault::Partition { duration_ms } => {
                positive(who, "fault.duration_ms", *duration_ms)
            }
        },
        _ => Ok(()),
    }
}

fn check_argo(who: &str, r: &Rollout) -> Result<(), String> {
    match r {
        Rollout::Canary {
            at_ms,
            steps,
            error_rate,
            abort_at_ms,
        } => {
            prob(who, "rollout.error_rate", *error_rate)?;
            check_abort(who, *at_ms, *abort_at_ms)?;
            if steps.len() > MAX_CANARY_STEPS {
                return Err(format!(
                    "{who}: rollout.steps must have at most {MAX_CANARY_STEPS} steps"
                ));
            }
            for s in steps {
                match *s {
                    CanaryStep::SetWeight { weight_pct } if weight_pct > 100 => {
                        return Err(format!("{who}: rollout weight_pct must be ≤ 100"));
                    }
                    CanaryStep::Pause {
                        duration_ms: Some(0),
                    } => return Err(format!("{who}: rollout pause duration_ms must be > 0")),
                    _ => {}
                }
            }
            Ok(())
        }
        Rollout::BlueGreen {
            at_ms,
            error_rate,
            abort_at_ms,
            ..
        } => {
            prob(who, "rollout.error_rate", *error_rate)?;
            check_abort(who, *at_ms, *abort_at_ms)
        }
        _ => Ok(()),
    }
}

fn check_abort(who: &str, at_ms: u32, abort_at_ms: Option<u32>) -> Result<(), String> {
    if abort_at_ms.is_some_and(|a| a < at_ms) {
        return Err(format!("{who}: rollout.abort_at_ms must be ≥ at_ms"));
    }
    Ok(())
}

fn check_probe(who: &str, name: &str, p: &Probe) -> Result<(), String> {
    if p.period_ms < 1000 {
        return Err(format!("{who}: {name}.period_ms must be ≥ 1000"));
    }
    if p.timeout_ms < 1000 {
        return Err(format!("{who}: {name}.timeout_ms must be ≥ 1000"));
    }
    if p.timeout_ms > p.period_ms {
        return Err(format!(
            "{who}: {name}.timeout_ms must be ≤ {name}.period_ms"
        ));
    }
    if p.enabled {
        positive(
            who,
            &format!("{name}.failure_threshold"),
            p.failure_threshold,
        )?;
    }
    Ok(())
}

fn check_hop_retry(who: &str, r: &HopRetry) -> Result<(), String> {
    if r.retries > 10 {
        return Err(format!("{who}: retry.retries must be ≤ 10"));
    }
    if let Backoff::Exponential { base_ms, cap_ms }
    | Backoff::FullJitter { base_ms, cap_ms }
    | Backoff::DecorrelatedJitter { base_ms, cap_ms } = r.backoff
        && base_ms > cap_ms
    {
        return Err(format!("{who}: retry.backoff base_ms must be ≤ cap_ms"));
    }
    Ok(())
}

pub(crate) fn build_topo(
    boxes: &[BoxSpec],
    kinds: &[Kind],
    links: &[(usize, usize, Role)],
    slot: &[usize],
    http: &[Vec<usize>],
    target: &dyn Fn(usize) -> Vec<Target>,
) -> K8sTopo {
    let mut k8s = K8sTopo::default();
    let callers = |to: usize, role: Role| -> Vec<usize> {
        links
            .iter()
            .filter(|&&(_, t, r)| t == to && r == role)
            .map(|&(f, _, _)| f)
            .collect()
    };
    let out_first = |from: usize, role: Role| {
        links
            .iter()
            .find(|&&(f, _, r)| f == from && r == role)
            .map(|&(_, t, _)| t)
    };
    let mut dep_slot_of_box = vec![None; boxes.len()];
    let mut dep_count = 0usize;
    for (i, &k) in kinds.iter().enumerate() {
        if k == Kind::Deployment {
            dep_slot_of_box[i] = Some(dep_count);
            dep_count += 1;
        }
    }
    let mut hpa_slot = vec![None; boxes.len()];
    let mut probe_slot = vec![None; boxes.len()];
    let mut mesh_slot = vec![None; boxes.len()];
    for (i, b) in boxes.iter().enumerate() {
        match &b.config {
            BoxConfig::Cluster(c) => k8s.cluster = Some((i, c.clone())),
            BoxConfig::Autoscaler(c) => {
                let dep_box = out_first(i, Role::Scales).expect("scales link");
                let d_ix = dep_slot_of_box[dep_box].expect("deployment");
                hpa_slot[i] = Some(k8s.autoscalers.len());
                k8s.autoscalers.push((i, c.clone(), d_ix));
            }
            BoxConfig::HealthProbes(c) => {
                probe_slot[i] = Some(k8s.probes.len());
                k8s.probes.push((i, c.clone()));
            }
            BoxConfig::ServiceMesh(c) => {
                mesh_slot[i] = Some(k8s.meshes.len());
                k8s.meshes.push((i, c.clone()));
            }
            BoxConfig::Gateway(c) => {
                k8s.gateways.push(GwTopo {
                    box_ix: i,
                    cfg: c.clone(),
                    targets: http[i].iter().flat_map(|&t| target(t)).collect(),
                });
            }
            BoxConfig::Chaos(c) => k8s.chaos.push((i, c.clone())),
            _ => {}
        }
    }
    for (i, b) in boxes.iter().enumerate() {
        let BoxConfig::Deployment(c) = &b.config else {
            continue;
        };
        let co_box = out_first(i, Role::Manages).expect("manages link");
        let (workload, replicas) = match &boxes[co_box].config {
            BoxConfig::Checkout(co) => (Workload::Checkout(slot[co_box]), co.replicas),
            BoxConfig::Worker(w) => (Workload::Worker(slot[co_box]), w.replicas),
            _ => unreachable!("validated workload"),
        };
        let autoscaler = callers(i, Role::Scales).first().and_then(|&h| hpa_slot[h]);
        let hpa_cfg = autoscaler.map(|ix| &k8s.autoscalers[ix].1);
        let mp = max_pods(c, replicas, hpa_cfg);
        k8s.deployments.push(DepTopo {
            box_ix: i,
            cfg: c.clone(),
            workload,
            autoscaler,
            probes: callers(i, Role::Probes)
                .first()
                .and_then(|&p| probe_slot[p]),
            mesh: callers(i, Role::Sidecar)
                .first()
                .and_then(|&m| mesh_slot[m]),
            max_pods: mp,
        });
    }
    k8s
}
