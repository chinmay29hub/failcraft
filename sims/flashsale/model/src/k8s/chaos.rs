//! K12: chaos faults on role links (`checkout`, `stock_store`, `payment_provider`) and `pod_kill`.

use failcraft_engine_core::{Ctx, SampleNs, Xoshiro256PlusPlus, rand_core::Rng, unit_f64};
use failcraft_schema::{ChaosFault, ChaosTarget};

use crate::k8s::topo::Workload;
use crate::k8s::{K8sEvent, KillReason, PodPhase};
use crate::model::{Event, FlashSale, MS};

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkHop {
    Checkout = 0,
    StockStore = 1,
    PaymentProvider = 2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LinkVerdict {
    Pass,
    Delay(u64),
    Lost,
    Reset,
}

pub(crate) struct ChaosEntry {
    pub active: bool,
    pub stream: Xoshiro256PlusPlus,
}

impl FlashSale {
    pub(crate) fn init_chaos(&mut self, ctx: &mut Ctx<Event>) {
        for (i, (_, cfg)) in self.topo.k8s.chaos.iter().enumerate() {
            ctx.schedule_in(
                u64::from(cfg.at_ms) * MS,
                Event::K8s(K8sEvent::ChaosStart { chaos: i as u32 }),
            );
        }
    }

    /// A drain's fault cut (`cut_faults`): every chaos window still open closes.
    pub(crate) fn cut_chaos(&mut self, ctx: &mut Ctx<Event>) {
        for i in 0..self.topo.k8s.chaos.len() {
            if self.k8s.as_ref().is_some_and(|k| k.chaos[i].active) {
                self.chaos_end(ctx, i);
            }
        }
    }

    pub(crate) fn chaos_start(&mut self, ctx: &mut Ctx<Event>, ix: usize) {
        let fault = self.topo.k8s.chaos[ix].1.fault.clone();
        match fault {
            ChaosFault::PodKill { count } => self.chaos_pod_kill(ctx, ix, count),
            ChaosFault::Latency { duration_ms, .. }
            | ChaosFault::Loss { duration_ms, .. }
            | ChaosFault::Reset { duration_ms, .. }
            | ChaosFault::Partition { duration_ms } => {
                if let Some(k8s) = &mut self.k8s
                    && !k8s.chaos[ix].active
                {
                    k8s.chaos[ix].active = true;
                    k8s.active_chaos += 1;
                }
                if let Some(g) = self.hd().k8s.as_ref().map(|h| h.chaos_active[ix]) {
                    ctx.metrics.set_gauge(g, 1.0);
                }
                ctx.schedule_in(
                    u64::from(duration_ms) * MS,
                    Event::K8s(K8sEvent::ChaosEnd { chaos: ix as u32 }),
                );
            }
        }
    }

    pub(crate) fn chaos_end(&mut self, ctx: &mut Ctx<Event>, ix: usize) {
        if let Some(k8s) = &mut self.k8s
            && k8s.chaos[ix].active
        {
            k8s.chaos[ix].active = false;
            k8s.active_chaos -= 1;
        }
        if let Some(g) = self.hd().k8s.as_ref().map(|h| h.chaos_active[ix]) {
            ctx.metrics.set_gauge(g, 0.0);
        }
    }

    fn chaos_pod_kill(&mut self, ctx: &mut Ctx<Event>, ix: usize, count: u32) {
        let mut live: Vec<usize> = {
            let Some(k8s) = &self.k8s else {
                return;
            };
            k8s.pods
                .iter()
                .enumerate()
                .filter(|(_, p)| {
                    p.phase == PodPhase::Ready
                        && matches!(
                            self.topo.k8s.deployments[usize::from(p.dep)].workload,
                            Workload::Checkout(_)
                        )
                })
                .map(|(slot, _)| slot)
                .collect()
        };
        for _ in 0..count {
            if live.is_empty() {
                break;
            }
            let pick = {
                let rng = &mut self.k8s.as_mut().unwrap().chaos[ix].stream;
                (rng.next_u64() % live.len() as u64) as usize
            };
            let slot = live.swap_remove(pick);
            self.kill_pod(ctx, slot, KillReason::Chaos);
        }
    }

    /// K12: evaluates active chaos faults on `hop`. Returns `Pass` immediately without drawing when
    /// no chaos window is active.
    pub(crate) fn link_verdict(&mut self, hop: LinkHop, now: u64) -> LinkVerdict {
        let Some(k8s) = self.k8s.as_mut() else {
            return LinkVerdict::Pass;
        };
        if k8s.active_chaos == 0 {
            return LinkVerdict::Pass;
        }
        let target = match hop {
            LinkHop::Checkout => ChaosTarget::Checkout,
            LinkHop::StockStore => ChaosTarget::StockStore,
            LinkHop::PaymentProvider => ChaosTarget::PaymentProvider,
        };
        let mut delay_ns = 0u64;
        for (i, (_, cfg)) in self.topo.k8s.chaos.iter().enumerate() {
            if cfg.target != target || !k8s.chaos[i].active {
                continue;
            }
            // An event at the end of the window can run before ChaosEnd at the same time.
            let duration_ms = match &cfg.fault {
                ChaosFault::Latency { duration_ms, .. }
                | ChaosFault::Loss { duration_ms, .. }
                | ChaosFault::Reset { duration_ms, .. }
                | ChaosFault::Partition { duration_ms } => *duration_ms,
                ChaosFault::PodKill { .. } => continue,
            };
            if now >= (u64::from(cfg.at_ms) + u64::from(duration_ms)) * MS {
                continue;
            }
            let stream = &mut k8s.chaos[i].stream;
            match &cfg.fault {
                ChaosFault::Partition { .. } => return LinkVerdict::Lost,
                ChaosFault::Loss { prob, .. } => {
                    if *prob > 0.0 && unit_f64(stream) < *prob {
                        return LinkVerdict::Lost;
                    }
                }
                ChaosFault::Reset { prob, .. } => {
                    if *prob > 0.0 && unit_f64(stream) < *prob {
                        return LinkVerdict::Reset;
                    }
                }
                ChaosFault::Latency { add, .. } => {
                    delay_ns = delay_ns.saturating_add(add.sample_ns(stream));
                }
                ChaosFault::PodKill { .. } => {}
            }
        }
        if delay_ns > 0 {
            LinkVerdict::Delay(delay_ns)
        } else {
            LinkVerdict::Pass
        }
    }
}
