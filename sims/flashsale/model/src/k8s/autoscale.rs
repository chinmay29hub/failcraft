//! K9: sample pod CPU before applying the horizontal autoscaler's recommendation.

use failcraft_engine_core::{Ctx, GaugeId, Metrics, metric_id};
use failcraft_schema::{Broker, CpuSource, ScaleEvent, ScaleMetric};

use crate::k8s::hpa::{PodSample, SYNC_NS, Stabilizer, decide, recommend, recommend_average};
use crate::k8s::{K8sEvent, PodPhase, SCALE_EVENTS_CAP};
use crate::k8s::{keda, topo::Workload};
use crate::model::{Event, FlashSale, MS};
use crate::validate::Topology;

pub(crate) struct HpaHandles {
    pub(crate) cpu_pct: Vec<GaugeId>,
    pub(crate) desired: GaugeId,
    pub(crate) metric_pct: GaugeId,
    pub(crate) inert: GaugeId,
}

pub(crate) struct HpaState {
    samples: Vec<PodSample>,
    stabilizer: Stabilizer,
    idle_since_ns: Option<u64>,
}

impl HpaState {
    pub(crate) fn new() -> Self {
        Self {
            samples: Vec::new(),
            stabilizer: Stabilizer::new(),
            idle_since_ns: None,
        }
    }
}

impl HpaHandles {
    pub(crate) fn register(m: &mut Metrics, topo: &Topology) -> Vec<Self> {
        topo.k8s
            .autoscalers
            .iter()
            .map(|(ix, cfg, d)| {
                let dep = &topo.k8s.deployments[*d];
                let id = topo.box_ids[*ix].as_str();
                let dep_id = topo.box_ids[dep.box_ix].as_str();
                let slots = if matches!(cfg.metric, ScaleMetric::Cpu { .. }) {
                    dep.pod_slots()
                } else {
                    0
                };
                let cpu_pct = (0..slots)
                    .map(|slot| {
                        m.gauge(&metric_id(
                            "pod_cpu_pct",
                            &[("box", dep_id), ("pod", &slot.to_string())],
                        ))
                    })
                    .collect();
                Self {
                    cpu_pct,
                    desired: m.gauge(&metric_id("hpa_desired", &[("box", id)])),
                    metric_pct: m.gauge(&metric_id("hpa_metric_pct", &[("box", id)])),
                    inert: m.gauge(&metric_id("hpa_inert", &[("box", id)])),
                }
            })
            .collect()
    }
}

impl FlashSale {
    pub(crate) fn init_hpa(&self, ctx: &mut Ctx<Event>) {
        let k8s = self.k8s.as_ref().unwrap();
        let handles = &self.hd().k8s.as_ref().unwrap().hpa;
        let mut has_cpu = false;
        for (a, (_, cfg, d)) in self.topo.k8s.autoscalers.iter().enumerate() {
            let h = &handles[a];
            let inert = match cfg.metric {
                ScaleMetric::Cpu { .. } => {
                    has_cpu = true;
                    self.topo.k8s.deployments[*d]
                        .cfg
                        .cpu_request_millis
                        .is_none()
                }
                ScaleMetric::QueueLag {
                    polling_interval_ms,
                    ..
                } => {
                    ctx.schedule_in(
                        u64::from(polling_interval_ms) * MS,
                        Event::K8s(K8sEvent::KedaPoll {
                            autoscaler: a as u32,
                        }),
                    );
                    ctx.schedule_in(
                        SYNC_NS,
                        Event::K8s(K8sEvent::KedaSync {
                            autoscaler: a as u32,
                        }),
                    );
                    false
                }
            };
            ctx.metrics
                .set_gauge(h.inert, if inert { 1.0 } else { 0.0 });
            ctx.metrics
                .set_gauge(h.desired, f64::from(k8s.deps[*d].desired));
            ctx.metrics.set_gauge(h.metric_pct, 0.0);
            for &gauge in &h.cpu_pct {
                ctx.metrics.set_gauge(gauge, 0.0);
            }
        }
        if has_cpu {
            ctx.schedule_in(SYNC_NS, Event::K8s(K8sEvent::Scrape));
        }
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
            let h = &handles[a];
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
        let (_, cfg, d) = &self.topo.k8s.autoscalers[a];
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
        self.apply_scale(ctx, a, desired);
    }

    fn apply_scale(&mut self, ctx: &mut Ctx<Event>, a: usize, desired: u32) {
        let (ix, _, d) = self.topo.k8s.autoscalers[a];
        let k8s = self.k8s.as_mut().unwrap();
        let current = k8s.deps[d].desired;
        let now = ctx.now().as_ns();
        let h = &self.h.as_ref().unwrap().k8s.as_ref().unwrap().hpa[a];
        ctx.metrics.set_gauge(h.desired, f64::from(desired));
        if desired != current {
            if k8s.scale_events.len() < SCALE_EVENTS_CAP {
                k8s.scale_events.push(ScaleEvent {
                    t_ns: now,
                    box_id: self.topo.box_ids[ix].clone(),
                    from: current,
                    to: desired,
                });
            }
            self.set_desired(ctx, d, desired);
        }
    }

    fn keda_queue(&self, a: usize) -> usize {
        let (_, _, d) = &self.topo.k8s.autoscalers[a];
        let Workload::Worker(w) = self.topo.k8s.deployments[*d].workload else {
            unreachable!("queue_lag requires a worker");
        };
        self.topo.workers[w].queue
    }

    pub(crate) fn keda_max(&self, a: usize) -> u32 {
        let (_, cfg, _) = &self.topo.k8s.autoscalers[a];
        let ScaleMetric::QueueLag {
            allow_idle_consumers,
            ..
        } = cfg.metric
        else {
            return cfg.max_replicas;
        };
        let q = self.keda_queue(a);
        if let Broker::Kafka { partitions, .. } = self.topo.queues[q].cfg.broker {
            keda::cap(cfg.max_replicas, partitions, allow_idle_consumers)
        } else {
            cfg.max_replicas
        }
    }

    fn keda_lag(&self, a: usize) -> u64 {
        let q = self.keda_queue(a);
        self.queues[q].kafka.as_ref().map_or_else(
            || {
                let view = self.queue_view(q);
                u64::from(view.ready) + u64::from(view.inflight)
            },
            |partitions| partitions.lag(),
        )
    }

    pub(crate) fn keda_poll(&mut self, ctx: &mut Ctx<Event>, a: usize) {
        let (_, cfg, d) = &self.topo.k8s.autoscalers[a];
        let ScaleMetric::QueueLag {
            activation_lag_threshold,
            cooldown_ms,
            polling_interval_ms,
            ..
        } = cfg.metric
        else {
            return;
        };
        ctx.schedule_in(
            u64::from(polling_interval_ms) * MS,
            Event::K8s(K8sEvent::KedaPoll {
                autoscaler: a as u32,
            }),
        );
        let lag = self.keda_lag(a);
        let now = ctx.now().as_ns();
        let k8s = self.k8s.as_mut().unwrap();
        let current = k8s.deps[*d].desired;
        let state = &mut k8s.hpa[a];
        if lag == 0 {
            state.idle_since_ns.get_or_insert(now);
        } else {
            state.idle_since_ns = None;
        }
        if let Some(desired) = keda::activation(
            current,
            lag,
            u64::from(activation_lag_threshold),
            state.idle_since_ns,
            now,
            u64::from(cooldown_ms) * MS,
            cfg.min_replicas,
        ) {
            state.stabilizer = Stabilizer::new();
            self.apply_scale(ctx, a, desired);
        }
    }

    pub(crate) fn keda_sync(&mut self, ctx: &mut Ctx<Event>, a: usize) {
        ctx.schedule_in(
            SYNC_NS,
            Event::K8s(K8sEvent::KedaSync {
                autoscaler: a as u32,
            }),
        );
        let (_, cfg, d) = &self.topo.k8s.autoscalers[a];
        let ScaleMetric::QueueLag { lag_threshold, .. } = cfg.metric else {
            return;
        };
        let lag = self.keda_lag(a);
        let max = self.keda_max(a);
        let k8s = self.k8s.as_mut().unwrap();
        let current = k8s.deps[*d].desired;
        let h = &self.h.as_ref().unwrap().k8s.as_ref().unwrap().hpa[a];
        let per_replica = if current > 0 {
            lag as f64 / f64::from(current)
        } else {
            0.0
        };
        ctx.metrics.set_gauge(h.metric_pct, per_replica);
        if current > 0 {
            let desired = decide(
                current,
                recommend_average(current, lag, u64::from(lag_threshold)),
                &mut k8s.hpa[a].stabilizer,
                ctx.now().as_ns(),
                u64::from(cfg.scale_down_window_ms) * MS,
                cfg.min_replicas.max(1).min(max),
                max,
            );
            self.apply_scale(ctx, a, desired);
        }
    }
}
