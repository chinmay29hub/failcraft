//! K10–K11: health probes use pod threads and, for database checks, the normal store path.

use failcraft_engine_core::{Ctx, SampleNs};
use failcraft_schema::{HealthProbesConfig, PodEventKind, Probe, ProbeCheck};

use crate::entities::{NONE, Outcome};
use crate::k8s::cluster::{BACKOFF_RESET_NS, backoff_delay_ns};
use crate::k8s::topo::Workload;
use crate::k8s::{K8sEvent, KillReason, PodPhase, StartStep};
use crate::model::{Event, FlashSale, MS};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProbeKind {
    Startup,
    Liveness,
    Readiness,
}

impl ProbeKind {
    fn config(self, cfg: &HealthProbesConfig) -> &Probe {
        match self {
            Self::Startup => &cfg.startup,
            Self::Liveness => &cfg.liveness,
            Self::Readiness => &cfg.readiness,
        }
    }
}

#[derive(Default)]
pub(crate) struct ProbeState {
    failures: [u32; 3],
    running: [Option<u32>; 3],
    listening: bool,
    startup_passed: bool,
    started_ns: u64,
    restart_no: u32,
}

impl FlashSale {
    fn probe_config(&self, slot: usize) -> Option<&HealthProbesConfig> {
        let pod = &self.k8s.as_ref()?.pods[slot];
        let index = self.topo.k8s.deployments[usize::from(pod.dep)].probes?;
        Some(&self.topo.k8s.probes[index].1)
    }

    pub(crate) fn start_probes(&mut self, ctx: &mut Ctx<Event>, slot: usize, listening: bool) {
        let Some(cfg) = self.probe_config(slot) else {
            return;
        };
        let startup = cfg.startup.enabled;
        let state = &mut self.k8s.as_mut().unwrap().pods[slot].probes;
        state.failures = [0; 3];
        state.running = [None; 3];
        state.started_ns = ctx.now().as_ns();
        state.listening = listening;
        state.startup_passed = !startup;
        if startup {
            self.first_probe(ctx, slot, ProbeKind::Startup);
        } else {
            self.first_probe(ctx, slot, ProbeKind::Liveness);
            self.first_probe(ctx, slot, ProbeKind::Readiness);
        }
    }

    fn first_probe(&self, ctx: &mut Ctx<Event>, slot: usize, kind: ProbeKind) {
        let cfg = kind.config(self.probe_config(slot).unwrap());
        if cfg.enabled {
            self.schedule_probe(ctx, slot, kind, u64::from(cfg.initial_delay_ms) * MS);
        }
    }

    fn schedule_probe(&self, ctx: &mut Ctx<Event>, slot: usize, kind: ProbeKind, delay: u64) {
        let pod = &self.k8s.as_ref().unwrap().pods[slot];
        ctx.schedule_in(
            delay,
            Event::K8s(K8sEvent::ProbeTick {
                pod: slot as u32,
                r#gen: pod.r#gen,
                kind,
            }),
        );
    }

    pub(crate) fn needs_initial_probe(&self, slot: usize) -> bool {
        self.probe_config(slot)
            .is_some_and(|cfg| cfg.startup.enabled || cfg.readiness.enabled)
    }

    pub(crate) fn app_listening(&mut self, ctx: &mut Ctx<Event>, slot: usize) {
        let Some(cfg) = self.probe_config(slot) else {
            self.pod_ready(ctx, slot);
            return;
        };
        let readiness = cfg.readiness.enabled;
        let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
        pod.probes.listening = true;
        pod.accepting = true;
        if pod.probes.startup_passed && !readiness {
            self.pod_ready(ctx, slot);
        } else {
            pod.phase = PodPhase::NotReady;
            self.pod_gauges(ctx, usize::from(self.k8s.as_ref().unwrap().pods[slot].dep));
        }
    }

    pub(crate) fn probe_tick(
        &mut self,
        ctx: &mut Ctx<Event>,
        slot: usize,
        r#gen: u32,
        kind: ProbeKind,
    ) {
        let pod = &self.k8s.as_ref().unwrap().pods[slot];
        if (kind == ProbeKind::Startup && pod.probes.startup_passed)
            || pod.r#gen != r#gen
            || !matches!(
                pod.phase,
                PodPhase::Starting | PodPhase::NotReady | PodPhase::Ready
            )
        {
            return;
        }
        let cfg = kind.config(self.probe_config(slot).unwrap());
        let (period, timeout) = (cfg.period_ms, cfg.timeout_ms);
        let (listening, running) = (pod.probes.listening, pod.probes.running[kind as usize]);
        self.schedule_probe(ctx, slot, kind, u64::from(period) * MS);
        if running.is_some() {
            return;
        }
        if !listening {
            self.probe_result(ctx, slot, r#gen, kind, false);
            return;
        }
        let d = usize::from(pod.dep);
        let Workload::Checkout(c) = self.topo.k8s.deployments[d].workload else {
            unreachable!("validated probes target checkout")
        };
        let g =
            self.checkouts[c].first_replica + slot - self.k8s.as_ref().unwrap().deps[d].first_pod;
        let attempt = self.new_attempt(NONE);
        let at = &mut self.attempts[attempt as usize];
        at.replica = g as u32;
        at.system = true;
        at.client_done = true;
        at.health_probe = Some(kind);
        self.k8s.as_mut().unwrap().pods[slot].probes.running[kind as usize] = Some(attempt);
        ctx.schedule_in(
            u64::from(timeout) * MS,
            Event::K8s(K8sEvent::ProbeTimeout { attempt }),
        );
        let granted = self.replicas[g].threads.acquire(attempt);
        self.checkout_queue_gauge(ctx, c);
        if granted {
            self.probe_thread_granted(ctx, attempt, kind);
        }
    }

    pub(crate) fn probe_thread_granted(
        &mut self,
        ctx: &mut Ctx<Event>,
        attempt: u32,
        kind: ProbeKind,
    ) {
        let slot = self.probe_slot(attempt);
        match kind.config(self.probe_config(slot).unwrap()).check {
            ProbeCheck::Process => self.finish_probe(ctx, attempt, true),
            ProbeCheck::Database => self.connect(ctx, attempt),
        }
    }

    fn probe_slot(&self, attempt: u32) -> usize {
        let g = self.attempts[attempt as usize].replica as usize;
        self.k8s_pod_slot(self.replicas[g].checkout, g).unwrap()
    }

    pub(crate) fn finish_probe(&mut self, ctx: &mut Ctx<Event>, attempt: u32, success: bool) {
        let slot = self.probe_slot(attempt);
        let pod = &self.k8s.as_ref().unwrap().pods[slot];
        let at = &mut self.attempts[attempt as usize];
        let kind = at.health_probe.unwrap();
        let generation = pod.r#gen;
        let report = pod.probes.running[kind as usize] == Some(attempt);
        at.server_done = true;
        self.respond(ctx, attempt, Outcome::Ok);
        if report {
            self.probe_result(ctx, slot, generation, kind, success);
        }
    }

    pub(crate) fn probe_timeout(&mut self, ctx: &mut Ctx<Event>, attempt: u32) {
        let at = &self.attempts[attempt as usize];
        if at.server_done || at.killed {
            return;
        }
        let (g, t, conn, kind) = (
            at.replica as usize,
            at.txn,
            at.conn,
            at.health_probe.unwrap(),
        );
        let queued = self.replicas[g].threads.remove(attempt);
        if queued || (t != NONE && self.probe_stmt_running(t)) {
            if queued {
                self.attempts[attempt as usize].server_done = true;
                self.checkout_queue_gauge(ctx, self.replicas[g].checkout);
            }
            let slot = self.probe_slot(attempt);
            let generation = self.k8s.as_ref().unwrap().pods[slot].r#gen;
            self.probe_result(ctx, slot, generation, kind, false);
            return;
        }
        if t != NONE {
            self.cancel_txn(ctx, t);
            self.attempts[attempt as usize].txn = NONE;
        }
        if conn != NONE {
            self.release_attempt_conn(ctx, attempt);
        } else {
            self.replicas[g].pool.remove(attempt);
        }
        self.attempts[attempt as usize].r#gen += 1;
        self.finish_probe(ctx, attempt, false);
    }

    fn probe_result(
        &mut self,
        ctx: &mut Ctx<Event>,
        slot: usize,
        generation: u32,
        kind: ProbeKind,
        success: bool,
    ) {
        let cfg = self.probe_config(slot).unwrap();
        let (threshold, readiness) = (kind.config(cfg).failure_threshold, cfg.readiness.enabled);
        let pod = &mut self.k8s.as_mut().unwrap().pods[slot];
        if pod.r#gen != generation
            || !matches!(
                pod.phase,
                PodPhase::Starting | PodPhase::NotReady | PodPhase::Ready
            )
        {
            return;
        }
        let idx = kind as usize;
        pod.probes.running[idx] = None;
        if success {
            pod.probes.failures[idx] = 0;
            match kind {
                ProbeKind::Startup => {
                    pod.probes.startup_passed = true;
                    if !readiness && pod.phase != PodPhase::Ready {
                        self.pod_ready(ctx, slot);
                    }
                    self.first_probe(ctx, slot, ProbeKind::Liveness);
                    self.first_probe(ctx, slot, ProbeKind::Readiness);
                }
                ProbeKind::Readiness if pod.phase != PodPhase::Ready => self.pod_ready(ctx, slot),
                _ => {}
            }
        } else {
            pod.probes.failures[idx] += 1;
            if pod.probes.failures[idx] >= threshold {
                if kind == ProbeKind::Readiness {
                    if pod.phase == PodPhase::Ready {
                        self.pod_not_ready(ctx, slot);
                    }
                } else {
                    self.restart_container(ctx, slot);
                }
            }
        }
    }

    fn restart_container(&mut self, ctx: &mut Ctx<Event>, slot: usize) {
        let now = ctx.now().as_ns();
        let k8s = self.k8s.as_mut().unwrap();
        let pod = &mut k8s.pods[slot];
        let d = usize::from(pod.dep);
        let local = (slot - k8s.deps[d].first_pod) as u32;
        if now - pod.probes.started_ns >= BACKOFF_RESET_NS {
            pod.probes.restart_no = 0;
        }
        pod.probes.restart_no += 1;
        let delay = backoff_delay_ns(pod.probes.restart_no);
        k8s.deps[d].restarts += 1;
        self.kill_pod(ctx, slot, KillReason::Liveness);
        ctx.metrics
            .inc(self.hd().k8s.as_ref().unwrap().deps[d].restarts, 1);
        self.emit_pod_event(now, d, local, PodEventKind::Restarted);
        let pod = &self.k8s.as_ref().unwrap().pods[slot];
        ctx.schedule_in(
            delay,
            Event::K8s(K8sEvent::RestartDone {
                pod: slot as u32,
                r#gen: pod.r#gen,
            }),
        );
    }

    pub(crate) fn restart_done(&mut self, ctx: &mut Ctx<Event>, slot: usize, generation: u32) {
        let k8s = self.k8s.as_mut().unwrap();
        let pod = &mut k8s.pods[slot];
        if pod.r#gen != generation || pod.phase != PodPhase::Backoff {
            return;
        }
        let d = usize::from(pod.dep);
        let init_ns = self.topo.k8s.deployments[d]
            .cfg
            .startup
            .app_init
            .sample_ns(&mut k8s.deps[d].pod_stream);
        pod.phase = PodPhase::Starting;
        pod.start_step = StartStep::AppInit;
        ctx.schedule_in(
            init_ns,
            Event::K8s(K8sEvent::PodPhaseDone {
                pod: slot as u32,
                r#gen: generation,
            }),
        );
        self.start_probes(ctx, slot, false);
    }
}
