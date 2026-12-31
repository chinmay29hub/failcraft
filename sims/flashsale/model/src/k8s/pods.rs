//! K2–K6: pod lifecycle, node binding and provisioning, startup phases, endpoints, LB routing.

use failcraft_engine_core::{Ctx, SampleNs};
use failcraft_schema::{LbAlgorithm, NodeAutoscaler, PodEvent, PodEventKind};

use crate::k8s::cluster::nodes_needed;
use crate::k8s::rollout::{RsCounts, is_blue_green, reconcile, surge_boundaries, surge_pods};
use crate::k8s::topo::Workload;
use crate::k8s::{DepState, K8sEvent, KillReason, POD_EVENTS_CAP, Pod, PodPhase, StartStep};
use crate::model::{Event, FlashSale, MS};
use crate::resources::Servers;
use failcraft_schema::Rollout;

impl FlashSale {
    pub(crate) fn k8s_pod_slot(&self, checkout: usize, replica: usize) -> Option<usize> {
        let d = self.topo.k8s.managing(checkout)?;
        let slot = replica.checked_sub(self.checkouts[checkout].first_replica)?;
        Some(self.k8s.as_ref()?.deps[d].first_pod + slot)
    }

    pub(crate) fn pod_gauges(&self, ctx: &mut Ctx<Event>, d: usize) {
        let Some(k8s) = &self.k8s else {
            return;
        };
        let Some(kh) = &self.hd().k8s else {
            return;
        };
        let ds = &k8s.deps[d];
        let dh = &kh.deps[d];
        let mut counts = [0u32; 4]; // pending, starting (starting+not_ready+backoff), ready, terminating
        for i in 0..ds.slot_count as usize {
            let p = &k8s.pods[ds.first_pod + i];
            if let Some(&g) = dh.pod_phase.get(i) {
                ctx.metrics.set_gauge(g, f64::from(p.phase as u8));
            }
            match p.phase {
                PodPhase::Pending => counts[0] += 1,
                PodPhase::Starting | PodPhase::NotReady | PodPhase::Backoff => counts[1] += 1,
                PodPhase::Ready => counts[2] += 1,
                PodPhase::Terminating => counts[3] += 1,
                PodPhase::None => {}
            }
        }
        for (i, &c) in counts.iter().enumerate() {
            ctx.metrics.set_gauge(dh.pods[i], f64::from(c));
        }
        ctx.metrics
            .set_gauge(dh.desired, f64::from(ds.desired + ds.extra));
    }

    pub(crate) fn node_gauges(&self, ctx: &mut Ctx<Event>) {
        let Some(k8s) = &self.k8s else {
            return;
        };
        let Some(nh) = self.hd().k8s.as_ref().and_then(|k| k.nodes) else {
            return;
        };
        ctx.metrics.set_gauge(nh[0], f64::from(k8s.ready_nodes));
        ctx.metrics
            .set_gauge(nh[1], f64::from(k8s.provisioning_nodes));
    }

    pub(crate) fn record_ready_bounds(ds: &mut DepState, k8s_pods: &[Pod]) {
        let ready = (0..ds.slot_count as usize)
            .filter(|&i| k8s_pods[ds.first_pod + i].phase == PodPhase::Ready)
            .count() as u32;
        ds.min_ready = ds.min_ready.min(ready);
        ds.max_ready = ds.max_ready.max(ready);
        ds.final_ready = ready;
        if ds.rollout_active {
            ds.min_ready_during_rollout =
                Some(ds.min_ready_during_rollout.map_or(ready, |m| m.min(ready)));
        }
    }

    pub(crate) fn emit_pod_event(
        &mut self,
        now: u64,
        d: usize,
        local_slot: u32,
        kind: PodEventKind,
    ) {
        let box_id = self.topo.box_ids[self.topo.k8s.deployments[d].box_ix].clone();
        let k8s = self.k8s.as_mut().expect("k8s exists");
        if k8s.pod_events.len() < POD_EVENTS_CAP {
            k8s.pod_events.push(PodEvent {
                t_ns: now,
                box_id,
                pod: local_slot,
                kind,
            });
        }
    }

    pub(crate) fn init_deployment_pods(&mut self, ctx: &mut Ctx<Event>, d: usize) {
        let (workload, cfg, desired, first_pod, slot_count) = {
            let dep = &self.topo.k8s.deployments[d];
            let k8s = self.k8s.as_ref().expect("k8s");
            let ds = &k8s.deps[d];
            (
                dep.workload,
                dep.cfg.clone(),
                ds.desired,
                ds.first_pod,
                ds.slot_count,
            )
        };
        let cpu_req = cfg.cpu_request_millis.unwrap_or(0);
        let mem_req = cfg.memory_request_mib;
        let threads_per = match workload {
            Workload::Checkout(c) => self.topo.checkouts[c].cfg.threads_per_replica,
            Workload::Worker(w) => self.topo.workers[w].cfg.concurrency,
        };
        for _ in 0..desired {
            let local_slot = (0..slot_count as usize)
                .find(|&i| self.k8s.as_ref().unwrap().pods[first_pod + i].phase == PodPhase::None)
                .expect("desired <= slot_count");
            let global_pod = first_pod + local_slot;
            let (seq, node, rev) = {
                let k8s = self.k8s.as_mut().unwrap();
                k8s.next_seq += 1;
                let seq = k8s.next_seq;
                let node = k8s.nodes.bind(cpu_req, mem_req);
                let rev = k8s.deps[d].rev;
                if let Some(nd) = node {
                    k8s.nodes.mark_cached(nd, d as u16, rev);
                }
                (seq, node, rev)
            };
            let startup_ns = if node.is_none() {
                let stream = &mut self.k8s.as_mut().unwrap().deps[d].pod_stream;
                [
                    cfg.startup.scheduling.sample_ns(stream),
                    cfg.startup.image_pull.sample_ns(stream),
                    cfg.startup.app_init.sample_ns(stream),
                ]
            } else {
                [0, 0, 0]
            };
            let cpu_slots = cfg
                .cpu_limit_millis
                .map(|lim| Servers::new(lim.div_ceil(1000), threads_per as usize));
            {
                let k8s = self.k8s.as_mut().unwrap();
                let pod = &mut k8s.pods[global_pod];
                pod.dep = d as u16;
                pod.rev = rev;
                pod.r#gen += 1;
                pod.seq = seq;
                pod.startup_ns = startup_ns;
                pod.cpu_slots = cpu_slots;
                pod.app_cpu_ns = 0;
                pod.sidecar_cpu_ns = 0;
                pod.accepting = true;
                if let Some(nd) = node {
                    pod.phase = PodPhase::Ready;
                    pod.node = nd;
                    k8s.deps[d].pods_created += 1;
                    k8s.deps[d].endpoints.push(local_slot as u32);
                } else {
                    pod.phase = PodPhase::Pending;
                    pod.node = u32::MAX;
                    k8s.deps[d].pods_created += 1;
                }
            }
            self.emit_pod_event(0, d, local_slot as u32, PodEventKind::Created);
            if node.is_some() {
                if let Workload::Worker(w) = workload {
                    self.workers[w].up[local_slot] = true;
                }
                if self.needs_initial_probe(global_pod) {
                    self.k8s.as_mut().unwrap().pods[global_pod].phase = PodPhase::NotReady;
                    self.endpoint_remove(d, local_slot as u32);
                } else {
                    self.emit_pod_event(0, d, local_slot as u32, PodEventKind::Ready);
                }
                self.start_probes(ctx, global_pod, true);
            }
        }
        {
            let k8s = self.k8s.as_mut().unwrap();
            let pods = &k8s.pods;
            let ds = &mut k8s.deps[d];
            let ready = (0..ds.slot_count as usize)
                .filter(|&i| pods[ds.first_pod + i].phase == PodPhase::Ready)
                .count() as u32;
            ds.min_ready = ready;
            ds.max_ready = ready;
            ds.final_ready = ready;
        }
        self.pod_gauges(ctx, d);
        self.provision_nodes(ctx);
        self.node_gauges(ctx);
        let starts = match cfg.rollout {
            Rollout::RollingUpdate { at_ms, .. } => vec![u64::from(at_ms)],
            ref r => surge_boundaries(r),
        };
        for t in starts {
            ctx.schedule_in(t * MS, Event::K8s(K8sEvent::RolloutStart { dep: d as u16 }));
        }
    }

    pub(crate) fn create_pod(&mut self, ctx: &mut Ctx<Event>, d: usize) -> u32 {
        let now = ctx.now().as_ns();
        let (workload, cfg, first_pod, slot_count) = {
            let dep = &self.topo.k8s.deployments[d];
            let ds = &self.k8s.as_ref().unwrap().deps[d];
            (
                dep.workload,
                dep.cfg.clone(),
                ds.first_pod,
                ds.slot_count as usize,
            )
        };
        let blue_green = is_blue_green(&cfg.rollout);
        let local_slot = (0..slot_count)
            .find(|&i| self.k8s.as_ref().unwrap().pods[first_pod + i].phase == PodPhase::None)
            .expect("create_pod has free slot");
        let global_pod = first_pod + local_slot;
        let threads_per = match workload {
            Workload::Checkout(c) => self.topo.checkouts[c].cfg.threads_per_replica,
            Workload::Worker(w) => self.topo.workers[w].cfg.concurrency,
        };
        let cpu_slots = cfg
            .cpu_limit_millis
            .map(|lim| Servers::new(lim.div_ceil(1000), threads_per as usize));
        let rev = {
            let k8s = self.k8s.as_mut().unwrap();
            let stream = &mut k8s.deps[d].pod_stream;
            let startup_ns = [
                cfg.startup.scheduling.sample_ns(stream),
                cfg.startup.image_pull.sample_ns(stream),
                cfg.startup.app_init.sample_ns(stream),
            ];
            k8s.next_seq += 1;
            let seq = k8s.next_seq;
            let rev = k8s.deps[d].rev;
            let ds = &k8s.deps[d];
            let stable = (0..slot_count)
                .map(|i| &k8s.pods[first_pod + i])
                .filter(|p| {
                    !matches!(p.phase, PodPhase::None | PodPhase::Terminating) && !p.preview
                })
                .count() as u32;
            let preview = blue_green && stable >= ds.desired;
            let pod = &mut k8s.pods[global_pod];
            pod.preview = preview;
            pod.dep = d as u16;
            pod.rev = rev;
            pod.r#gen += 1;
            pod.phase = PodPhase::Pending;
            pod.node = u32::MAX;
            pod.seq = seq;
            pod.startup_ns = startup_ns;
            pod.cpu_slots = cpu_slots;
            pod.app_cpu_ns = 0;
            pod.sidecar_cpu_ns = 0;
            pod.accepting = true;
            pod.probes = Default::default();
            k8s.deps[d].pods_created += 1;
            rev
        };
        let _ = rev;
        self.emit_pod_event(now, d, local_slot as u32, PodEventKind::Created);
        self.bind_pending(ctx);
        self.provision_nodes(ctx);
        self.pod_gauges(ctx, d);
        self.node_gauges(ctx);
        global_pod as u32
    }

    pub(crate) fn bind_pending(&mut self, ctx: &mut Ctx<Event>) {
        let mut pending: Vec<(u32, usize)> = {
            let Some(k8s) = &self.k8s else {
                return;
            };
            k8s.pods
                .iter()
                .enumerate()
                .filter(|(_, p)| p.phase == PodPhase::Pending)
                .map(|(ix, p)| (p.seq, ix))
                .collect()
        };
        pending.sort_unstable();
        for (_, global_pod) in pending {
            let (d, rev, cpu_req, mem_req) = {
                let k8s = self.k8s.as_ref().unwrap();
                let p = &k8s.pods[global_pod];
                let d = usize::from(p.dep);
                let cfg = &self.topo.k8s.deployments[d].cfg;
                (
                    d,
                    p.rev,
                    cfg.cpu_request_millis.unwrap_or(0),
                    cfg.memory_request_mib,
                )
            };
            let k8s = self.k8s.as_mut().unwrap();
            let Some(nd) = k8s.nodes.bind(cpu_req, mem_req) else {
                continue;
            };
            let cached = k8s.nodes.cached(nd, d as u16, rev);
            if !cached {
                k8s.nodes.mark_cached(nd, d as u16, rev);
            }
            let pod = &mut k8s.pods[global_pod];
            if cached {
                pod.startup_ns[1] = 0;
            }
            pod.node = nd;
            pod.phase = PodPhase::Starting;
            pod.start_step = StartStep::Scheduling;
            pod.r#gen += 1;
            let delay = pod.startup_ns[0];
            let r#gen = pod.r#gen;
            ctx.schedule_in(
                delay,
                Event::K8s(crate::k8s::K8sEvent::PodPhaseDone {
                    pod: global_pod as u32,
                    r#gen,
                }),
            );
            self.pod_gauges(ctx, d);
        }
    }

    fn provision_nodes(&mut self, ctx: &mut Ctx<Event>) {
        let Some((cluster_box, c_cfg)) = self.topo.k8s.cluster.clone() else {
            return;
        };
        let (max_nodes, provision_time) = match &c_cfg.node_autoscaler {
            NodeAutoscaler::None {} => return,
            NodeAutoscaler::Karpenter {
                max_nodes,
                provision_time,
            }
            | NodeAutoscaler::ClusterAutoscaler {
                max_nodes,
                provision_time,
            } => (*max_nodes, provision_time),
        };
        let _ = cluster_box;
        let count = {
            let k8s = self.k8s.as_ref().unwrap();
            let (mut p_cpu, mut p_mem) = (0u64, 0u64);
            for p in &k8s.pods {
                if p.phase == PodPhase::Pending {
                    let cfg = &self.topo.k8s.deployments[usize::from(p.dep)].cfg;
                    p_cpu += u64::from(cfg.cpu_request_millis.unwrap_or(0));
                    p_mem += u64::from(cfg.memory_request_mib);
                }
            }
            nodes_needed(
                p_cpu,
                p_mem,
                c_cfg.node_cpu_millis,
                c_cfg.node_memory_mib,
                k8s.ready_nodes,
                k8s.provisioning_nodes,
                max_nodes,
            )
        };
        for _ in 0..count {
            let k8s = self.k8s.as_mut().unwrap();
            let d = provision_time
                .sample_ns(k8s.node_stream.as_mut().expect("cluster opens node stream"));
            let node = k8s.ready_nodes + k8s.provisioning_nodes;
            k8s.provisioning_nodes += 1;
            ctx.schedule_in(d, Event::K8s(crate::k8s::K8sEvent::NodeReady { node }));
        }
    }

    pub(crate) fn node_ready(&mut self, ctx: &mut Ctx<Event>, _node: u32) {
        let k8s = self.k8s.as_mut().unwrap();
        k8s.nodes.add_ready();
        k8s.ready_nodes += 1;
        k8s.provisioning_nodes = k8s.provisioning_nodes.saturating_sub(1);
        self.bind_pending(ctx);
        self.node_gauges(ctx);
    }

    pub(crate) fn pod_phase_done(&mut self, ctx: &mut Ctx<Event>, global_pod: u32, r#gen: u32) {
        let ix = global_pod as usize;
        let next_step = {
            let Some(k8s) = &mut self.k8s else {
                return;
            };
            let pod = &mut k8s.pods[ix];
            if pod.r#gen != r#gen || pod.phase != PodPhase::Starting {
                return;
            }
            match pod.start_step {
                StartStep::Scheduling => {
                    pod.start_step = StartStep::Pull;
                    Some(pod.startup_ns[1])
                }
                StartStep::Pull => {
                    pod.start_step = StartStep::AppInit;
                    Some(pod.startup_ns[2])
                }
                StartStep::AppInit => None,
            }
        };
        if let Some(delay) = next_step {
            ctx.schedule_in(
                delay,
                Event::K8s(crate::k8s::K8sEvent::PodPhaseDone {
                    pod: global_pod,
                    r#gen,
                }),
            );
            if self.k8s.as_ref().unwrap().pods[ix].start_step == StartStep::AppInit {
                self.start_probes(ctx, ix, false);
            }
        } else {
            self.app_listening(ctx, ix);
        }
    }

    pub(crate) fn pod_ready(&mut self, ctx: &mut Ctx<Event>, global_pod: usize) {
        let now = ctx.now().as_ns();
        let (d, local_slot) = {
            let k8s = self.k8s.as_mut().unwrap();
            let pod = &mut k8s.pods[global_pod];
            let d = usize::from(pod.dep);
            let local_slot = (global_pod - k8s.deps[d].first_pod) as u32;
            pod.phase = PodPhase::Ready;
            pod.ready_since_ns = now;
            Self::record_ready_bounds(&mut k8s.deps[d], &k8s.pods);
            (d, local_slot)
        };
        self.endpoint_add(d, local_slot);
        self.emit_pod_event(now, d, local_slot, PodEventKind::Ready);
        if let Workload::Worker(w) = self.topo.k8s.deployments[d].workload {
            self.worker_online(ctx, w, local_slot as usize);
        }
        self.pod_gauges(ctx, d);
        self.maybe_reconcile_rollout(ctx, d);
    }

    pub(crate) fn pod_not_ready(&mut self, ctx: &mut Ctx<Event>, global_pod: usize) {
        let now = ctx.now().as_ns();
        let (d, local_slot, r#gen, lag_ms) = {
            let k8s = self.k8s.as_mut().unwrap();
            let pod = &mut k8s.pods[global_pod];
            let d = usize::from(pod.dep);
            let local_slot = (global_pod - k8s.deps[d].first_pod) as u32;
            pod.phase = PodPhase::NotReady;
            let r#gen = pod.r#gen;
            Self::record_ready_bounds(&mut k8s.deps[d], &k8s.pods);
            let lag_ms = self.topo.k8s.deployments[d].cfg.termination.endpoint_lag_ms;
            (d, local_slot, r#gen, lag_ms)
        };
        self.emit_pod_event(now, d, local_slot, PodEventKind::NotReady);
        if lag_ms == 0 {
            self.endpoint_remove(d, local_slot);
        } else {
            ctx.schedule_in(
                u64::from(lag_ms) * MS,
                Event::K8s(crate::k8s::K8sEvent::EndpointRemove {
                    pod: global_pod as u32,
                    r#gen,
                }),
            );
        }
        self.pod_gauges(ctx, d);
        self.maybe_reconcile_rollout(ctx, d);
    }

    pub(crate) fn endpoint_add(&mut self, d: usize, local_slot: u32) {
        let k8s = self.k8s.as_mut().unwrap();
        let preview = k8s.pods[k8s.deps[d].first_pod + local_slot as usize].preview;
        let eps = &mut k8s.deps[d].endpoints;
        if !preview && !eps.contains(&local_slot) {
            eps.push(local_slot);
        }
    }

    pub(crate) fn endpoint_remove(&mut self, d: usize, local_slot: u32) {
        let ds = &mut self.k8s.as_mut().unwrap().deps[d];
        if let Some(pos) = ds.endpoints.iter().position(|&s| s == local_slot) {
            ds.endpoints.remove(pos);
            if pos < ds.rr {
                ds.rr -= 1;
            }
            if !ds.endpoints.is_empty() {
                ds.rr %= ds.endpoints.len();
            } else {
                ds.rr = 0;
            }
        }
    }

    pub(crate) fn pick_endpoint(
        &mut self,
        checkout: usize,
        alg: LbAlgorithm,
        lb_ix: Option<usize>,
        now: u64,
    ) -> Option<usize> {
        let d = self.topo.k8s.managing(checkout)?;
        let state = self.k8s.as_ref().unwrap();
        let ds = &state.deps[d];
        let filtered = self.topo.k8s.deployments[d].mesh.map(|_| {
            ds.endpoints
                .iter()
                .copied()
                .filter(|&s| state.pods[ds.first_pod + s as usize].ejected_until <= now)
                .collect::<Vec<_>>()
        });
        let endpoints = filtered.as_deref().unwrap_or(&ds.endpoints);
        let n = endpoints.len();
        if n == 0 {
            return None;
        }
        let first_rep = self.checkouts[checkout].first_replica;
        let slot = match alg {
            // shortcut: on managed pods ring_hash falls back to round-robin and the EWMA
            // algorithms to power-of-two-choices on in-flight count
            LbAlgorithm::RoundRobin | LbAlgorithm::RingHash => {
                let ix = self.k8s.as_ref().unwrap().deps[d].rr % n;
                let slot = endpoints[ix];
                self.k8s.as_mut().unwrap().deps[d].rr = (ix + 1) % n;
                slot
            }
            LbAlgorithm::LeastConn => *endpoints
                .iter()
                .min_by_key(|&&s| self.replicas[first_rep + s as usize].inflight)
                .expect("non-empty endpoints"),
            LbAlgorithm::P2c | LbAlgorithm::Ewma | LbAlgorithm::PeakEwma if n == 1 => endpoints[0],
            LbAlgorithm::P2c | LbAlgorithm::Ewma | LbAlgorithm::PeakEwma => {
                use failcraft_engine_core::rand_core::Rng;
                let lb = lb_ix.expect("p2c requires lb");
                let rng = &mut self.lbs[lb].stream;
                let x = (rng.next_u64() % n as u64) as usize;
                let y = (rng.next_u64() % n as u64) as usize;
                let (lo, hi) = (x.min(y), x.max(y));
                let s_lo = endpoints[lo];
                let s_hi = endpoints[hi];
                if self.replicas[first_rep + s_hi as usize].inflight
                    < self.replicas[first_rep + s_lo as usize].inflight
                {
                    s_hi
                } else {
                    s_lo
                }
            }
        };
        Some(first_rep + slot as usize)
    }

    pub(crate) fn set_desired(&mut self, ctx: &mut Ctx<Event>, d: usize, n: u32) {
        let now_ms = ctx.now().as_ns() / MS;
        // a drain's fault cut rolled an Argo rollout back: no new-version pods from then on
        let extra = if ctx.now().as_ns() >= self.fault_cut_ns {
            0
        } else {
            surge_pods(&self.topo.k8s.deployments[d].cfg.rollout, n, now_ms)
        };
        let (first_pod, slot_count, rollout_active, mut active) = {
            let k8s = self.k8s.as_mut().unwrap();
            let ds = &mut k8s.deps[d];
            ds.desired = n;
            ds.extra = extra;
            let active = (0..ds.slot_count as usize)
                .filter(|&i| {
                    !matches!(
                        k8s.pods[ds.first_pod + i].phase,
                        PodPhase::None | PodPhase::Terminating
                    )
                })
                .count() as u32;
            (ds.first_pod, ds.slot_count, ds.rollout_active, active)
        };
        if rollout_active {
            self.reconcile_rollout(ctx, d);
            self.pod_gauges(ctx, d);
            return;
        }
        let n = n + extra;
        while active < n {
            self.create_pod(ctx, d);
            active += 1;
        }
        while active > n {
            // K2 deletion order: Pending first, then not-Ready, then highest creation sequence.
            let victim = {
                let k8s = self.k8s.as_ref().unwrap();
                (0..slot_count as usize)
                    .map(|i| first_pod + i)
                    .filter(|&ix| {
                        !matches!(k8s.pods[ix].phase, PodPhase::None | PodPhase::Terminating)
                    })
                    .max_by_key(|&ix| {
                        let p = &k8s.pods[ix];
                        let tier = match p.phase {
                            PodPhase::Pending => 2u8,
                            PodPhase::Ready => 0,
                            _ => 1,
                        };
                        (p.preview, tier, p.seq)
                    })
            };
            let Some(slot) = victim else { break };
            self.delete_pod(ctx, slot);
            active -= 1;
        }
        self.pod_gauges(ctx, d);
    }

    pub(crate) fn start_rollout(&mut self, ctx: &mut Ctx<Event>, d: usize) {
        let set_replicas = match self.topo.k8s.deployments[d].cfg.rollout {
            Rollout::RollingUpdate { set_replicas, .. } => set_replicas,
            Rollout::Canary { .. } | Rollout::BlueGreen { .. } => {
                // a canary or blue-green step boundary: resize the new version's pod set
                let desired = self.k8s.as_ref().unwrap().deps[d].desired;
                return self.set_desired(ctx, d, desired);
            }
            _ => return,
        };
        let partition_cap = self.topo.k8s.deployments[d].autoscaler.and_then(|a| {
            matches!(
                self.topo.k8s.autoscalers[a].1.metric,
                failcraft_schema::ScaleMetric::QueueLag { .. }
            )
            .then(|| self.keda_max(a))
        });
        {
            let k8s = self.k8s.as_mut().unwrap();
            let ds = &mut k8s.deps[d];
            ds.rev += 1;
            ds.rollout_active = true;
            if let Some(n) = set_replicas {
                ds.desired = n.clamp(1, partition_cap.unwrap_or(ds.max_pods));
            }
            Self::record_ready_bounds(ds, &k8s.pods);
        }
        self.reconcile_rollout(ctx, d);
        self.pod_gauges(ctx, d);
    }

    fn maybe_reconcile_rollout(&mut self, ctx: &mut Ctx<Event>, d: usize) {
        if self.k8s.as_ref().is_some_and(|k| k.deps[d].rollout_active) {
            self.reconcile_rollout(ctx, d);
        }
    }

    fn reconcile_rollout(&mut self, ctx: &mut Ctx<Event>, d: usize) {
        let (surge_pct, unavail_pct) = match self.topo.k8s.deployments[d].cfg.rollout {
            Rollout::RollingUpdate {
                max_surge_pct,
                max_unavailable_pct,
                ..
            } => (max_surge_pct, max_unavailable_pct),
            _ => return,
        };
        // The Deployment controller re-syncs after every ReplicaSet scale, so an old pod scaled
        // down frees surge room for another new pod at once.
        // shortcut: 4 passes a pod event (create, delete, create, settle), a longer chain waits
        // for the next pod event; loop to a fixpoint if a design ever needs one
        for _ in 0..4 {
            let (desired, counts) = {
                let k8s = self.k8s.as_ref().unwrap();
                let ds = &k8s.deps[d];
                let (mut old, mut old_ready, mut new, mut new_ready) = (0u32, 0u32, 0u32, 0u32);
                for i in 0..ds.slot_count as usize {
                    let p = &k8s.pods[ds.first_pod + i];
                    if matches!(p.phase, PodPhase::None | PodPhase::Terminating) {
                        continue;
                    }
                    let ready = p.phase == PodPhase::Ready;
                    if p.rev == ds.rev {
                        new += 1;
                        if ready {
                            new_ready += 1;
                        }
                    } else {
                        old += 1;
                        if ready {
                            old_ready += 1;
                        }
                    }
                }
                (
                    ds.desired,
                    RsCounts {
                        old,
                        old_ready,
                        new,
                        new_ready,
                    },
                )
            };
            let step = reconcile(desired, surge_pct, unavail_pct, counts);
            if step.done {
                let ds = &mut self.k8s.as_mut().unwrap().deps[d];
                ds.rollout_active = false;
                ds.rollout_done_ns = Some(ctx.now().as_ns());
                self.pod_gauges(ctx, d);
                return;
            }
            for _ in 0..step.create_new {
                self.create_pod(ctx, d);
            }
            let mut del_old = |this: &mut FlashSale, want_ready: bool, count: u32| {
                for _ in 0..count {
                    let victim = {
                        let k8s = this.k8s.as_ref().unwrap();
                        let ds = &k8s.deps[d];
                        (0..ds.slot_count as usize)
                            .map(|i| ds.first_pod + i)
                            .filter(|&ix| {
                                let p = &k8s.pods[ix];
                                !matches!(p.phase, PodPhase::None | PodPhase::Terminating)
                                    && p.rev < ds.rev
                                    && (p.phase == PodPhase::Ready) == want_ready
                            })
                            .max_by_key(|&ix| {
                                let p = &k8s.pods[ix];
                                let pending_first = u8::from(p.phase == PodPhase::Pending);
                                (pending_first, p.seq)
                            })
                    };
                    let Some(slot) = victim else { break };
                    this.delete_pod(ctx, slot);
                }
            };
            del_old(self, false, step.delete_old_unready);
            del_old(self, true, step.delete_old_ready);
            self.pod_gauges(ctx, d);
            if step.create_new == 0 && step.delete_old_unready == 0 && step.delete_old_ready == 0 {
                break;
            }
        }
    }

    pub(crate) fn delete_pod(&mut self, ctx: &mut Ctx<Event>, global_pod: usize) {
        let now = ctx.now().as_ns();
        let (was_pending, d, local_slot, r#gen, term) = {
            let k8s = self.k8s.as_mut().unwrap();
            let p = &mut k8s.pods[global_pod];
            if matches!(p.phase, PodPhase::None | PodPhase::Terminating) {
                return;
            }
            let d = usize::from(p.dep);
            let local_slot = (global_pod - k8s.deps[d].first_pod) as u32;
            let was_pending = p.phase == PodPhase::Pending;
            p.r#gen += 1;
            let r#gen = p.r#gen;
            let term = self.topo.k8s.deployments[d].cfg.termination.clone();
            if was_pending {
                p.phase = PodPhase::None;
                p.node = u32::MAX;
                p.accepting = false;
            } else {
                p.phase = PodPhase::Terminating;
                if term.pre_stop_ms == 0 {
                    p.accepting = false;
                }
            }
            Self::record_ready_bounds(&mut k8s.deps[d], &k8s.pods);
            (was_pending, d, local_slot, r#gen, term)
        };
        if was_pending {
            self.emit_pod_event(now, d, local_slot, PodEventKind::Deleted);
            self.pod_gauges(ctx, d);
            return;
        }
        self.emit_pod_event(now, d, local_slot, PodEventKind::Terminating);
        if let Workload::Worker(w) = self.topo.k8s.deployments[d].workload {
            self.worker_offline(ctx, w, local_slot as usize);
        }
        if term.endpoint_lag_ms == 0 {
            self.endpoint_remove(d, local_slot);
        } else {
            ctx.schedule_in(
                u64::from(term.endpoint_lag_ms) * MS,
                Event::K8s(K8sEvent::EndpointRemove {
                    pod: global_pod as u32,
                    r#gen,
                }),
            );
        }
        if term.pre_stop_ms > 0 {
            ctx.schedule_in(
                u64::from(term.pre_stop_ms) * MS,
                Event::K8s(K8sEvent::StopAccepting {
                    pod: global_pod as u32,
                    r#gen,
                }),
            );
        }
        ctx.schedule_in(
            u64::from(term.grace_ms) * MS,
            Event::K8s(K8sEvent::GraceExpired {
                pod: global_pod as u32,
                r#gen,
            }),
        );
        self.pod_gauges(ctx, d);
    }

    pub(crate) fn stop_accepting(&mut self, global_pod: usize, r#gen: u32) {
        let Some(k8s) = &mut self.k8s else {
            return;
        };
        let p = &mut k8s.pods[global_pod];
        if p.r#gen == r#gen && p.phase == PodPhase::Terminating {
            p.accepting = false;
        }
    }

    pub(crate) fn grace_expired(&mut self, ctx: &mut Ctx<Event>, global_pod: usize, r#gen: u32) {
        let active = self.k8s.as_ref().is_some_and(|k| {
            let p = &k.pods[global_pod];
            p.r#gen == r#gen && p.phase == PodPhase::Terminating
        });
        if active {
            self.kill_pod(ctx, global_pod, KillReason::Grace);
        }
    }

    pub(crate) fn kill_pod(&mut self, ctx: &mut Ctx<Event>, global_pod: usize, reason: KillReason) {
        let now = ctx.now().as_ns();
        let Some(info) = self.k8s.as_mut().and_then(|k8s| {
            let p = &mut k8s.pods[global_pod];
            if p.phase == PodPhase::None {
                return None;
            }
            let d = usize::from(p.dep);
            let local_slot = (global_pod - k8s.deps[d].first_pod) as u32;
            let node = p.node;
            if reason == KillReason::Liveness {
                p.phase = PodPhase::Backoff;
            } else {
                p.phase = PodPhase::None;
                p.node = u32::MAX;
            }
            p.r#gen += 1;
            p.accepting = false;
            p.sidecar = None;
            p.consecutive_errors = 0;
            p.ejected_until = 0;
            p.ejection_count = 0;
            let cfg = &self.topo.k8s.deployments[d].cfg;
            let workload = self.topo.k8s.deployments[d].workload;
            let threads_per = match workload {
                Workload::Checkout(c) => self.topo.checkouts[c].cfg.threads_per_replica,
                Workload::Worker(w) => self.topo.workers[w].cfg.concurrency,
            };
            p.cpu_slots = cfg
                .cpu_limit_millis
                .map(|lim| Servers::new(lim.div_ceil(1000), threads_per as usize));
            Self::record_ready_bounds(&mut k8s.deps[d], &k8s.pods);
            Some((
                d,
                workload,
                local_slot,
                node,
                cfg.cpu_request_millis.unwrap_or(0),
                cfg.memory_request_mib,
            ))
        }) else {
            return;
        };
        let (d, workload, local_slot, node, cpu_req, mem_req) = info;
        self.endpoint_remove(d, local_slot);

        let mut killed_work = 0u32;
        if let Workload::Checkout(co_ix) = workload {
            let global_replica = self.checkouts[co_ix].first_replica + local_slot as usize;
            let co_box = self.topo.checkouts[co_ix].box_ix as u16;
            for a in 0..self.attempts.len() {
                let at = &self.attempts[a];
                if at.replica == global_replica as u32 && !at.server_done && !at.killed {
                    killed_work += 1;
                    self.kill_attempt(ctx, a as u32, co_ix, co_box);
                }
            }

            self.replicas[global_replica].threads.clear();
            self.replicas[global_replica].inflight = 0;
            if let Some(p) = self.topo.checkouts[co_ix].pooler {
                self.replicas[global_replica]
                    .pool
                    .close_all(&mut self.poolers[p].client_gate);
                self.pooler_gauges(ctx, p);
            } else {
                let s = self.topo.checkouts[co_ix].store;
                if s < self.gates.len() {
                    self.replicas[global_replica]
                        .pool
                        .close_all(&mut self.gates[s]);
                    self.store_gauges(ctx, s);
                }
            }
        } else if let Workload::Worker(w) = workload {
            self.worker_offline(ctx, w, local_slot as usize);
        }

        if node != u32::MAX && reason != KillReason::Liveness {
            self.k8s
                .as_mut()
                .unwrap()
                .nodes
                .release(node, cpu_req, mem_req);
            self.bind_pending(ctx);
        }
        let ev_kind = match reason {
            KillReason::Grace if killed_work == 0 => PodEventKind::Deleted,
            _ => PodEventKind::Killed,
        };
        if reason != KillReason::Liveness {
            self.emit_pod_event(now, d, local_slot, ev_kind);
        }
        if reason == KillReason::Chaos {
            let desired = self.k8s.as_ref().unwrap().deps[d].desired;
            self.set_desired(ctx, d, desired);
        } else {
            self.pod_gauges(ctx, d);
            self.maybe_reconcile_rollout(ctx, d);
        }
    }
}
