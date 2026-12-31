//! K13–K14: sidecar admission and CPU, outlier detection, and retries at each HTTP hop.

use failcraft_engine_core::{CounterId, Ctx, Metrics, SampleNs, Xoshiro256PlusPlus, metric_id};
use failcraft_schema::HopRetry;

use crate::entities::Outcome;
use crate::k8s::{K8sEvent, PodPhase};
use crate::metrics;
use crate::model::{Event, FlashSale, MS, backoff_ns};
use crate::resources::Servers;
use crate::validate::{Target, Topology};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum HopKind {
    Gateway(usize),
    Mesh { mesh: usize, checkout: usize },
}

pub(crate) struct Hop {
    kind: HopKind,
    root: u32,
    parent: Option<usize>,
    child: Option<usize>,
    last_checkout: Option<usize>,
    try_no: u32,
    waiting: bool,
    open: bool,
}

pub(crate) struct MeshState {
    stream: Xoshiro256PlusPlus,
    requests: u32,
    retries: u32,
}

pub(crate) struct GatewayState {
    stream: Xoshiro256PlusPlus,
    rr: usize,
    pub inflight: u32,
}

pub(crate) struct HttpState {
    meshes: Vec<MeshState>,
    pub gateways: Vec<GatewayState>,
    hops: Vec<Hop>,
    max_ejections: usize,
}

pub(crate) struct MeshHandles {
    pub(crate) retries: CounterId,
    pub(crate) overflow: CounterId,
    pub(crate) ejections: CounterId,
}

pub(crate) struct HttpHandles {
    pub(crate) meshes: Vec<MeshHandles>,
    pub(crate) gateways: Vec<CounterId>,
}

pub(crate) struct SidecarState {
    gate: Servers,
    cpu: Servers,
}

impl HttpState {
    pub(crate) fn new(ctx: &Ctx<Event>, topo: &Topology) -> Self {
        let key = |ix: usize, suffix: &str| format!("box/{}/{suffix}", topo.box_ids[ix].as_str());
        Self {
            meshes: topo
                .k8s
                .meshes
                .iter()
                .map(|(ix, _)| MeshState {
                    stream: ctx.stream(&key(*ix, "mesh")),
                    requests: 0,
                    retries: 0,
                })
                .collect(),
            gateways: topo
                .k8s
                .gateways
                .iter()
                .map(|gw| GatewayState {
                    stream: ctx.stream(&key(gw.box_ix, "gw")),
                    rr: 0,
                    inflight: 0,
                })
                .collect(),
            hops: Vec::new(),
            max_ejections: 0,
        }
    }
}

impl HttpHandles {
    pub(crate) fn register(m: &mut Metrics, topo: &Topology) -> Self {
        let mut counter =
            |name, ix: usize| m.counter(&metric_id(name, &[("box", topo.box_ids[ix].as_str())]));
        Self {
            meshes: topo
                .k8s
                .meshes
                .iter()
                .map(|(ix, _)| MeshHandles {
                    retries: counter("mesh_retries_total", *ix),
                    overflow: counter("mesh_overflow_total", *ix),
                    ejections: counter("mesh_ejections_total", *ix),
                })
                .collect(),
            gateways: topo
                .k8s
                .gateways
                .iter()
                .map(|gw| counter("gateway_retries_total", gw.box_ix))
                .collect(),
        }
    }
}

/// Worst-case multiplication along reachable HTTP paths. Gateways can be chained through LBs.
pub(crate) fn gateway_attempt_factor(topo: &Topology) -> u64 {
    fn visit(topo: &Topology, target: Target, lbs: &mut [u64], gateways: &mut [u64]) -> u64 {
        let (children, factor, cached) = match target {
            Target::Lb(i) => (&topo.lbs[i].targets, 1, lbs[i]),
            Target::Gateway(i) => {
                let g = &topo.k8s.gateways[i];
                (&g.targets, u64::from(g.cfg.retry.retries) + 1, gateways[i])
            }
            _ => return 1,
        };
        if cached != 0 {
            return cached;
        }
        let value = children
            .iter()
            .map(|&child| visit(topo, child, lbs, gateways))
            .max()
            .unwrap_or(1)
            .saturating_mul(factor);
        match target {
            Target::Lb(i) => lbs[i] = value,
            Target::Gateway(i) => gateways[i] = value,
            _ => unreachable!(),
        }
        value
    }

    if topo.k8s.gateways.is_empty() {
        return 1;
    }
    visit(
        topo,
        topo.front,
        &mut vec![0; topo.lbs.len()],
        &mut vec![0; topo.k8s.gateways.len()],
    )
}

impl FlashSale {
    fn http(&self) -> &HttpState {
        &self.k8s.as_ref().unwrap().http
    }

    fn http_mut(&mut self) -> &mut HttpState {
        &mut self.k8s.as_mut().unwrap().http
    }

    fn hop_config(&self, kind: HopKind) -> &HopRetry {
        match kind {
            HopKind::Gateway(g) => &self.topo.k8s.gateways[g].cfg.retry,
            HopKind::Mesh { mesh, .. } => &self.topo.k8s.meshes[mesh].1.retry,
        }
    }

    pub(crate) fn open_hop(&mut self, ctx: &mut Ctx<Event>, attempt: u32, kind: HopKind) {
        let parent = self.attempts[attempt as usize].hop;
        let root = parent.map_or(attempt, |p| self.http().hops[p].root);
        let http = self.http_mut();
        let hop = http.hops.len();
        http.hops.push(Hop {
            kind,
            root,
            parent,
            child: None,
            last_checkout: None,
            try_no: 0,
            waiting: false,
            open: true,
        });
        if let Some(parent) = parent {
            http.hops[parent].child = Some(hop);
        }
        if let HopKind::Gateway(g) = kind {
            http.gateways[g].inflight += 1;
            let timeout = u64::from(self.topo.k8s.gateways[g].cfg.timeout_ms) * MS;
            ctx.schedule_in(
                timeout,
                Event::K8s(K8sEvent::GatewayTimeout { hop: hop as u32 }),
            );
        }
        self.begin_hop_try(ctx, attempt, hop);
    }

    fn begin_hop_try(&mut self, ctx: &mut Ctx<Event>, attempt: u32, hop: usize) {
        let entry = &self.http().hops[hop];
        let timeout_ms = self.hop_config(entry.kind).per_try_timeout_ms;
        let try_no = entry.try_no;
        let at = &mut self.attempts[attempt as usize];
        at.hop = Some(hop);
        at.hop_try = try_no;
        if timeout_ms > 0 {
            ctx.schedule_in(
                u64::from(timeout_ms) * MS,
                Event::K8s(K8sEvent::HopTimeout {
                    hop: hop as u32,
                    try_no,
                }),
            );
        }
    }

    pub(crate) fn gateway_target(&mut self, g: usize) -> Target {
        let n = self.topo.k8s.gateways[g].targets.len();
        let state = &mut self.http_mut().gateways[g];
        let i = state.rr;
        state.rr = (i + 1) % n;
        self.topo.k8s.gateways[g].targets[i]
    }

    pub(crate) fn mesh_open(&mut self, ctx: &mut Ctx<Event>, attempt: u32, checkout: usize) {
        let Some(mesh) = self
            .topo
            .k8s
            .managing(checkout)
            .and_then(|d| self.topo.k8s.deployments[d].mesh)
        else {
            return;
        };
        let kind = HopKind::Mesh { mesh, checkout };
        if self.attempts[attempt as usize]
            .hop
            .is_none_or(|p| self.http().hops[p].kind != kind)
        {
            self.open_hop(ctx, attempt, kind);
        }
    }

    pub(crate) fn note_checkout(&mut self, a: u32, c: usize, routed: bool) {
        let mut hop = self.attempts[a as usize].hop;
        if let Some(inner) = hop
            && let HopKind::Mesh { mesh, .. } = self.http().hops[inner].kind
            && routed
        {
            self.http_mut().meshes[mesh].requests += 1;
            self.attempts[a as usize].mesh_request = Some(mesh);
        }
        while let Some(p) = hop {
            let h = &mut self.http_mut().hops[p];
            h.last_checkout = Some(c);
            hop = h.parent;
        }
    }

    fn close_hop(&mut self, hop: usize) -> Option<usize> {
        let http = self.http_mut();
        let h = &mut http.hops[hop];
        debug_assert!(h.open);
        h.open = false;
        match h.kind {
            HopKind::Gateway(g) => http.gateways[g].inflight -= 1,
            HopKind::Mesh { mesh, .. } if h.waiting => http.meshes[mesh].retries -= 1,
            _ => {}
        }
        h.waiting = false;
        if let Some(parent) = h.parent {
            http.hops[parent].child = None;
            Some(parent)
        } else {
            None
        }
    }

    fn cancel_child(&mut self, hop: usize) {
        if let Some(child) = self.http().hops[hop].child {
            self.cancel_child(child);
            self.close_hop(child);
        }
    }

    pub(crate) fn timeout_http_root(&mut self, attempt: u32) {
        let Some(mut hop) = self.attempts[attempt as usize].hop else {
            return;
        };
        while let Some(parent) = self.http().hops[hop].parent {
            hop = parent;
        }
        if self.http().hops[hop].open {
            self.cancel_child(hop);
            self.close_hop(hop);
        }
    }

    fn retry_hop(&mut self, ctx: &mut Ctx<Event>, hop: usize) -> bool {
        let h = &self.http().hops[hop];
        let (kind, n) = (h.kind, h.try_no + 1);
        let cfg = self.hop_config(kind);
        if n > cfg.retries {
            return false;
        }
        if let HopKind::Mesh { mesh, .. } = kind {
            let state = &self.http().meshes[mesh];
            let pct = self.topo.k8s.meshes[mesh].1.retry_budget_pct;
            let limit = (u64::from(pct) * u64::from(state.requests) / 100).max(3);
            if u64::from(state.retries) >= limit {
                return false;
            }
        }
        let backoff = cfg.backoff.clone();
        let http = self.http_mut();
        let stream = match kind {
            HopKind::Gateway(g) => &mut http.gateways[g].stream,
            HopKind::Mesh { mesh, .. } => {
                http.meshes[mesh].retries += 1;
                &mut http.meshes[mesh].stream
            }
        };
        let delay = backoff_ns(&backoff, n, 0, stream);
        http.hops[hop].try_no = n;
        http.hops[hop].waiting = true;
        ctx.schedule_in(delay, Event::K8s(K8sEvent::HopRetry { hop: hop as u32 }));
        true
    }

    pub(crate) fn spawn_hop_retry(&mut self, ctx: &mut Ctx<Event>, hop: usize) {
        let h = &self.http().hops[hop];
        let (kind, root) = (h.kind, h.root);
        if !h.open || self.attempts[root as usize].client_done {
            return;
        }
        debug_assert!(h.waiting);
        self.http_mut().hops[hop].waiting = false;
        let handles = &self.hd().k8s.as_ref().unwrap().http;
        let counter = match kind {
            HopKind::Gateway(g) => handles.gateways[g],
            HopKind::Mesh { mesh, .. } => handles.meshes[mesh].retries,
        };
        ctx.metrics.inc(counter, 1);
        let (buyer, sent_ns) = (
            self.attempts[root as usize].buyer,
            self.attempts[root as usize].sent_ns,
        );
        let a = self.new_attempt(buyer);
        self.attempts[a as usize].sent_ns = sent_ns;
        // The root owns the original client deadline and the only response to the buyer.
        self.attempts[a as usize].client_done = true;
        let target = match kind {
            HopKind::Gateway(g) => self.gateway_target(g),
            HopKind::Mesh { mesh, checkout } => {
                self.attempts[a as usize].mesh_retry = Some(mesh);
                Target::Pods { checkout }
            }
        };
        self.begin_hop_try(ctx, a, hop);
        self.send_to(ctx, a, target, matches!(kind, HopKind::Gateway(_)));
    }

    pub(crate) fn http_result(&mut self, ctx: &mut Ctx<Event>, attempt: u32, outcome: Outcome) {
        let at = &self.attempts[attempt as usize];
        if let Some(hop) = at.hop {
            let h = &self.http().hops[hop];
            if h.open && !h.waiting && h.try_no == at.hop_try {
                if at.mesh_overflow {
                    // Envoy's router never retries its own pending-overflow reset.
                    self.finish_hop(ctx, hop, outcome);
                } else {
                    self.complete_hop(ctx, hop, outcome);
                }
            }
        } else {
            self.client_result(ctx, attempt, outcome);
        }
    }

    fn complete_hop(&mut self, ctx: &mut Ctx<Event>, hop: usize, outcome: Outcome) {
        let root = self.http().hops[hop].root;
        if outcome == Outcome::Error
            && !self.attempts[root as usize].client_done
            && self.retry_hop(ctx, hop)
        {
            return;
        }
        self.finish_hop(ctx, hop, outcome);
    }

    fn finish_hop(&mut self, ctx: &mut Ctx<Event>, hop: usize, outcome: Outcome) {
        let root = self.http().hops[hop].root;
        if let Some(parent) = self.close_hop(hop) {
            self.complete_hop(ctx, parent, outcome);
        } else {
            self.client_result(ctx, root, outcome);
        }
    }

    pub(crate) fn hop_timeout(&mut self, ctx: &mut Ctx<Event>, hop: usize, try_no: u32) {
        let h = &self.http().hops[hop];
        if h.open && !h.waiting && h.try_no == try_no {
            self.cancel_child(hop);
            self.complete_hop(ctx, hop, Outcome::Error);
        }
    }

    pub(crate) fn gateway_timeout(&mut self, ctx: &mut Ctx<Event>, hop: usize) {
        let h = &self.http().hops[hop];
        if !h.open {
            return;
        }
        let HopKind::Gateway(g) = h.kind else {
            unreachable!()
        };
        let c = h
            .last_checkout
            .unwrap_or_else(|| self.first_checkout(self.topo.k8s.gateways[g].targets[0]));
        ctx.metrics
            .inc(self.hd().checkouts[c].errors[metrics::GATEWAY_TIMEOUT], 1);
        self.cancel_child(hop);
        self.finish_hop(ctx, hop, Outcome::Error);
    }

    fn first_checkout(&self, mut target: Target) -> usize {
        loop {
            target = match target {
                Target::Lb(l) => self.topo.lbs[l].targets[0],
                Target::Gateway(g) => self.topo.k8s.gateways[g].targets[0],
                Target::Replica { checkout, .. } | Target::Pods { checkout } => return checkout,
            };
        }
    }

    pub(crate) fn sidecar_admit(
        &mut self,
        ctx: &mut Ctx<Event>,
        a: u32,
        c: usize,
        g: usize,
    ) -> bool {
        let Some(mesh) = self.attempts[a as usize].mesh_request else {
            return false;
        };
        let slot = self.k8s_pod_slot(c, g).unwrap();
        let cfg = &self.topo.k8s.meshes[mesh].1.sidecar;
        let sidecar = self.k8s.as_mut().unwrap().pods[slot]
            .sidecar
            .get_or_insert_with(|| SidecarState {
                gate: Servers::new(cfg.max_concurrency, 0),
                cpu: Servers::new(cfg.cpu_limit_millis.div_ceil(1000), 0),
            });
        if sidecar.gate.busy() >= cfg.max_concurrency
            && sidecar.gate.queued() >= cfg.max_pending as usize
        {
            ctx.metrics.inc(
                self.hd().k8s.as_ref().unwrap().http.meshes[mesh].overflow,
                1,
            );
            ctx.metrics
                .inc(self.hd().checkouts[c].errors[metrics::OVERFLOW], 1);
            self.drop_checkout_request(a, g);
            let delay = self.proxy_reject_ns(a);
            // The overflow never reached the pod, so outlier detection does not see it.
            self.finish_mesh_request(ctx, a, None, false);
            self.attempts[a as usize].mesh_overflow = true;
            self.reply_after(ctx, a, Outcome::Error, delay);
        } else if sidecar.gate.acquire(a) {
            self.enter_sidecar_cpu(ctx, slot, a);
        }
        true
    }

    fn enter_sidecar_cpu(&mut self, ctx: &mut Ctx<Event>, slot: usize, a: u32) {
        let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
        if pod.sidecar.as_mut().unwrap().cpu.acquire(a) {
            self.start_sidecar_cpu(ctx, a);
        }
    }

    /// The wall time a meshed request spends in its proxy before an error answer (sidecar
    /// overflow, no endpoint, a reset or bad release behind it); 0 off the mesh. Call it
    /// before `finish_mesh_request`, which forgets the mesh.
    /// shortcut: the reject takes no sidecar CPU slot or pod CPU; queue it there if overflow
    /// storms ever need to slow admitted requests.
    pub(crate) fn proxy_reject_ns(&mut self, a: u32) -> u64 {
        let at = &self.attempts[a as usize];
        let hop_mesh = at.hop.and_then(|h| match self.http().hops[h].kind {
            HopKind::Mesh { mesh, .. } => Some(mesh),
            HopKind::Gateway(_) => None,
        });
        at.mesh_request
            .or(hop_mesh)
            .map_or(0, |mesh| self.sidecar_cost_ns(mesh).1)
    }

    /// One request's sidecar CPU: `(cpu_ns, wall_ns)` under the sidecar's CPU limit.
    fn sidecar_cost_ns(&mut self, mesh: usize) -> (u64, u64) {
        let cfg = &self.topo.k8s.meshes[mesh].1.sidecar;
        let limit = u128::from(cfg.cpu_limit_millis);
        let cores = u128::from(cfg.cpu_limit_millis.div_ceil(1000));
        let stream = &mut self.k8s.as_mut().unwrap().http.meshes[mesh].stream;
        let base = cfg.cpu_per_request.sample_ns(stream);
        let delay = (u128::from(base) * cores * 1000)
            .div_ceil(limit)
            .min(u128::from(u64::MAX)) as u64;
        (base, delay)
    }

    fn start_sidecar_cpu(&mut self, ctx: &mut Ctx<Event>, a: u32) {
        let mesh = self.attempts[a as usize].mesh_request.unwrap();
        let (base, delay) = self.sidecar_cost_ns(mesh);
        ctx.schedule_in(
            delay,
            Event::K8s(K8sEvent::SidecarDone {
                attempt: a,
                cpu_ns: base,
            }),
        );
    }

    pub(crate) fn sidecar_done(&mut self, ctx: &mut Ctx<Event>, a: u32, cpu_ns: u64) {
        let at = &self.attempts[a as usize];
        if at.killed || at.server_done {
            return;
        }
        let g = at.replica as usize;
        let c = self.replicas[g].checkout;
        let slot = self.k8s_pod_slot(c, g).unwrap();
        let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
        pod.sidecar_cpu_ns = pod.sidecar_cpu_ns.saturating_add(cpu_ns);
        if let Some(next) = pod.sidecar.as_mut().unwrap().cpu.release() {
            self.start_sidecar_cpu(ctx, next);
        }
        self.enter_checkout_threads(ctx, a, g, c);
    }

    pub(crate) fn finish_mesh_request(
        &mut self,
        ctx: &mut Ctx<Event>,
        a: u32,
        result: Option<Outcome>,
        release_gate: bool,
    ) {
        if let Some(mesh) = self.attempts[a as usize].mesh_retry.take() {
            self.http_mut().meshes[mesh].retries -= 1;
        }
        let Some(mesh) = self.attempts[a as usize].mesh_request.take() else {
            return;
        };
        self.http_mut().meshes[mesh].requests -= 1;
        let g = self.attempts[a as usize].replica as usize;
        let c = self.replicas[g].checkout;
        let slot = self.k8s_pod_slot(c, g).unwrap();
        if let Some(result) = result {
            self.observe_mesh_response(ctx, mesh, slot, result);
        }
        if release_gate {
            let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
            if let Some(next) = pod.sidecar.as_mut().unwrap().gate.release() {
                self.enter_sidecar_cpu(ctx, slot, next);
            }
        }
    }

    fn observe_mesh_response(
        &mut self,
        ctx: &mut Ctx<Event>,
        mesh: usize,
        slot: usize,
        result: Outcome,
    ) {
        let cfg = &self.topo.k8s.meshes[mesh].1.outlier;
        if !cfg.enabled {
            return;
        }
        let now = ctx.now().as_ns();
        let state = self.k8s.as_mut().unwrap();
        let pod = &mut state.pods[slot];
        if result != Outcome::Error {
            pod.consecutive_errors = 0;
            return;
        }
        if pod.phase != PodPhase::Ready || pod.ejected_until > now {
            return;
        }
        pod.consecutive_errors = pod.consecutive_errors.saturating_add(1);
        if pod.consecutive_errors < cfg.consecutive_5xx {
            return;
        }
        let d = &state.deps[usize::from(pod.dep)];
        let count = d
            .endpoints
            .iter()
            .filter(|&&local| state.pods[d.first_pod + local as usize].ejected_until > now)
            .count();
        let cap = (d.endpoints.len() * cfg.max_ejection_pct as usize / 100).max(1);
        if count < cap {
            let pod = &mut state.pods[slot];
            pod.consecutive_errors = 0;
            pod.ejection_count += 1;
            pod.ejected_until = now.saturating_add(
                (u64::from(cfg.base_ejection_ms) * MS)
                    .saturating_mul(u64::from(pod.ejection_count)),
            );
            state.http.max_ejections = state.http.max_ejections.max(count + 1);
            ctx.metrics.inc(
                self.hd().k8s.as_ref().unwrap().http.meshes[mesh].ejections,
                1,
            );
        }
    }

    pub fn max_concurrent_ejections(&self) -> usize {
        self.k8s
            .as_ref()
            .map_or(0, |state| state.http.max_ejections)
    }
}
