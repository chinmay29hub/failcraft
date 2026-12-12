//! D16: Redis Streams pending entry list (PEL) and `XAUTOCLAIM`.

use failcraft_engine_core::{Ctx, SampleNs, SimTime};
use failcraft_schema::Broker;

use crate::entities::NONE;
use crate::model::{Event, FlashSale, MS};

pub(crate) struct Pel {
    pub pending: Vec<(
        u32, /*msg*/
        u32, /*consumer*/
        u64, /*delivered_ns*/
    )>,
}

impl Pel {
    pub(crate) fn new(reserve: usize) -> Pel {
        Pel {
            pending: Vec::with_capacity(reserve),
        }
    }

    pub(crate) fn insert(&mut self, msg: u32, consumer: u32, delivered_ns: u64) {
        self.pending.push((msg, consumer, delivered_ns));
    }

    pub(crate) fn remove(&mut self, msg: u32) {
        if let Some(i) = self.pending.iter().position(|&(m, _, _)| m == msg) {
            self.pending.swap_remove(i);
        }
    }
}

impl FlashSale {
    pub(crate) fn streams_autoclaim(&mut self, ctx: &mut Ctx<Event>, q: usize, w: usize) {
        let Broker::RedisStreams {
            autoclaim_idle_ms,
            autoclaim_interval_ms,
        } = self.topo.queues[q].cfg.broker
        else {
            return;
        };
        let now = ctx.now().as_ns();
        let idle_ns = u64::from(autoclaim_idle_ms) * MS;
        let live: Vec<usize> = self.queues[q]
            .consumers
            .iter()
            .enumerate()
            .filter_map(|(c, &(cw, cr))| {
                (usize::from(cw) == w && self.workers[w].up[usize::from(cr)]).then_some(c)
            })
            .collect();
        if !live.is_empty() {
            let redeliveries_h = self.hd().queues[q].redeliveries;
            let mut rr = 0usize;
            let pel_len = self.queues[q].pel.as_ref().map_or(0, |p| p.pending.len());
            for i in 0..pel_len {
                let (msg_id, old_c, delivered_ns) =
                    self.queues[q].pel.as_ref().expect("pel").pending[i];
                if now.saturating_sub(delivered_ns) < idle_ns {
                    continue;
                }
                let new_c = live[rr % live.len()];
                rr += 1;
                let (n, at) = {
                    let qu = &mut self.queues[q];
                    if old_c != NONE {
                        qu.inflight[old_c as usize] = qu.inflight[old_c as usize].saturating_sub(1);
                    }
                    qu.inflight[new_c] += 1;
                    let m = &mut qu.msgs[msg_id as usize];
                    m.owner = new_c as u32;
                    m.deliveries = m.deliveries.saturating_add(1);
                    m.lease_gen = m.lease_gen.wrapping_add(1);
                    let n = u32::from(m.deliveries);
                    qu.redelivered += 1;
                    ctx.metrics.inc(redeliveries_h, 1);
                    let d = self.topo.queues[q]
                        .cfg
                        .deliver_time
                        .sample_ns(&mut qu.deliver_stream);
                    let at = now.saturating_add(d);
                    qu.pel.as_mut().expect("pel").pending[i] = (msg_id, new_c as u32, at);
                    (n, at)
                };
                ctx.schedule_at(
                    SimTime(at),
                    Event::Deliver {
                        queue: q as u16,
                        msg: msg_id,
                        n,
                    },
                );
            }
            self.queue_gauges(ctx, q);
        }
        ctx.schedule_in(
            u64::from(autoclaim_interval_ms) * MS,
            Event::Autoclaim {
                queue: q as u16,
                worker: w as u16,
            },
        );
    }
}
