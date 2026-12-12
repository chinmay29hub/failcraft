//! K9: sample pod CPU before applying the horizontal autoscaler's recommendation.

use failcraft_engine_core::{Ctx, GaugeId, Metrics, metric_id};
use failcraft_schema::{CpuSource, ScaleEvent, ScaleMetric};

use crate::k8s::hpa::{PodSample, SYNC_NS, Stabilizer, decide, recommend};
use crate::k8s::{K8sEvent, PodPhase, SCALE_EVENTS_CAP};
use crate::model::{Event, FlashSale, MS};
use crate::validate::Topology;

pub(crate) struct HpaHandles {
    cpu_pct: Vec<GaugeId>,
    desired: GaugeId,
    metric_pct: GaugeId,
    inert: GaugeId,
}

pub(crate) struct HpaState {
    samples: Vec<PodSample>,
    stabilizer: Stabilizer,
}

impl HpaState {
    pub(crate) fn new() -> Self {
        Self {
            samples: Vec::new(),
            stabilizer: Stabilizer::new(),
        }
    }
}

impl HpaHandles {
    pub(crate) fn register(m: &mut Metrics, topo: &Topology) -> Vec<Option<Self>> {
        topo.k8s
            .autoscalers
            .iter()
            .map(|(ix, cfg, d)| {
                if !matches!(cfg.metric, ScaleMetric::Cpu { .. }) {
                    return None;
                }
                let dep = &topo.k8s.deployments[*d];
                let id = topo.box_ids[*ix].as_str();
                let dep_id = topo.box_ids[dep.box_ix].as_str();
                let cpu_pct = (0..dep.pod_slots())
                    .map(|slot| {
                        m.gauge(&metric_id(
                            "pod_cpu_pct",
                            &[("box", dep_id), ("pod", &slot.to_string())],
                        ))
                    })
                    .collect();
                Some(Self {
                    cpu_pct,
                    desired: m.gauge(&metric_id("hpa_desired", &[("box", id)])),
                    metric_pct: m.gauge(&metric_id("hpa_metric_pct", &[("box", id)])),
                    inert: m.gauge(&metric_id("hpa_inert", &[("box", id)])),
                })
            })
            .collect()
    }
}

impl FlashSale {
    pub(crate) fn init_hpa(&self, ctx: &mut Ctx<Event>) {
        let k8s = self.k8s.as_ref().unwrap();
        let handles = &self.hd().k8s.as_ref().unwrap().hpa;
        if handles.iter().all(Option::is_none) {
            return;
        }
        for (a, (_, _, d)) in self.topo.k8s.autoscalers.iter().enumerate() {
            if let Some(h) = &handles[a] {
                let inert = self.topo.k8s.deployments[*d]
                    .cfg
                    .cpu_request_millis
                    .is_none();
                ctx.metrics
                    .set_gauge(h.inert, if inert { 1.0 } else { 0.0 });
                ctx.metrics
                    .set_gauge(h.desired, f64::from(k8s.deps[*d].desired));
                ctx.metrics.set_gauge(h.metric_pct, 0.0);
                for &gauge in &h.cpu_pct {
                    ctx.metrics.set_gauge(gauge, 0.0);
                }
            }
        }
        ctx.schedule_in(SYNC_NS, Event::K8s(K8sEvent::Scrape));
    }

    pub(crate) fn scrape(&mut self, ctx: &mut Ctx<Event>) {
        let now = ctx.now().as_ns();
        let k8s = self.k8s.as_mut().unwrap();
        let handles = &self.h.as_ref().unwrap().k8s.as_ref().unwrap().hpa;
        for (a, (_, cfg, d)) in self.topo.k8s.autoscalers.iter().enumerate() {
            let ScaleMetric::Cpu { source, .. } = cfg.metric else {
                continue;
            };
            let dep = &self.topo.k8s.deployments[*d];
            let Some(app_request) = dep.cfg.cpu_request_millis else {
                continue;
            };
            let sidecar_request = dep
                .mesh
                .map_or(0, |i| self.topo.k8s.meshes[i].1.sidecar.cpu_request_millis);
            let resource_request =
                SYNC_NS / 1000 * (u64::from(app_request) + u64::from(sidecar_request));
            let request = match source {
                CpuSource::Resource => resource_request,
                CpuSource::ContainerResource => SYNC_NS / 1000 * u64::from(app_request),
            };
            let ds = &k8s.deps[*d];
            let samples = &mut k8s.hpa[a].samples;
            let h = handles[a].as_ref().unwrap();
            samples.clear();
            let (mut total_usage, mut total_request) = (0u64, 0u64);
            for (pod, &gauge) in k8s.pods[ds.first_pod..ds.first_pod + ds.slot_count as usize]
                .iter_mut()
                .zip(&h.cpu_pct)
            {
                let app = std::mem::take(&mut pod.app_cpu_ns);
                let sidecar = std::mem::take(&mut pod.sidecar_cpu_ns);
                let resource_usage = app.saturating_add(sidecar);
                let usage = match source {
                    CpuSource::Resource => resource_usage,
                    CpuSource::ContainerResource => app,
                };
                let sample = match pod.phase {
                    PodPhase::None | PodPhase::Terminating => None,
                    PodPhase::Ready if pod.ready_since_ns <= now - SYNC_NS => {
                        total_usage = total_usage.saturating_add(usage);
                        total_request = total_request.saturating_add(request);
                        Some(PodSample::Metric { usage, request })
                    }
                    PodPhase::Ready => Some(PodSample::Missing { request }),
                    _ => Some(PodSample::Unready { request }),
                };
                let pct = match sample {
                    Some(PodSample::Metric { .. }) => {
                        resource_usage as f64 * 100.0 / resource_request as f64
                    }
                    _ => 0.0,
                };
                ctx.metrics.set_gauge(gauge, pct);
                samples.extend(sample);
            }
            let pct = if total_request == 0 {
                0.0
            } else {
                total_usage as f64 * 100.0 / total_request as f64
            };
            ctx.metrics.set_gauge(h.metric_pct, pct);
            ctx.schedule_in(
                0,
                Event::K8s(K8sEvent::HpaSync {
                    autoscaler: a as u32,
                }),
            );
        }
        ctx.schedule_in(SYNC_NS, Event::K8s(K8sEvent::Scrape));
    }

    pub(crate) fn hpa_sync(&mut self, ctx: &mut Ctx<Event>, a: usize) {
        let (ix, cfg, d) = &self.topo.k8s.autoscalers[a];
        let ScaleMetric::Cpu { target_pct, .. } = cfg.metric else {
            return;
        };
        let k8s = self.k8s.as_mut().unwrap();
        let current = k8s.deps[*d].desired;
        let hpa = &mut k8s.hpa[a];
        let rec = recommend(current, target_pct, &hpa.samples);
        let now = ctx.now().as_ns();
        let desired = decide(
            current,
            rec,
            &mut hpa.stabilizer,
            now,
            u64::from(cfg.scale_down_window_ms) * MS,
            cfg.min_replicas,
            cfg.max_replicas,
        );
        let h = self.h.as_ref().unwrap().k8s.as_ref().unwrap().hpa[a]
            .as_ref()
            .unwrap();
        ctx.metrics.set_gauge(h.desired, f64::from(desired));
        if desired != current {
            if k8s.scale_events.len() < SCALE_EVENTS_CAP {
                k8s.scale_events.push(ScaleEvent {
                    t_ns: now,
                    box_id: self.topo.box_ids[*ix].clone(),
                    from: current,
                    to: desired,
                });
            }
            self.set_desired(ctx, *d, desired);
        }
    }
}
