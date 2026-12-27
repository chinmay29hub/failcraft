//! D16: Kafka partitions, keys, offsets, consumer-group rebalances and share groups.

use std::collections::VecDeque;

use failcraft_engine_core::{Ctx, SampleNs, SimTime};
use failcraft_schema::{Broker, KafkaConsumer, OffsetCommit, PartitionKey, Rebalance};

use crate::entities::NONE;
use crate::model::{Event, FlashSale, MS};

/// Fixed Kafka 4.4 share-group limits (D16).
pub(crate) const SHARE_LEASE_MS: u32 = 30_000;
pub(crate) const SHARE_DELIVERY_LIMIT: u32 = 5;

pub(crate) struct Partitions {
    pub logs: Vec<VecDeque<u32>>,
    pub next_offset: Vec<u64>,
    pub committed: Vec<u64>,
    pub end: Vec<u64>,
    pub owner: Vec<u32>,
    pub paused_until: Vec<u64>,
    pub inflight_msg: Vec<Option<u32>>,
    pub earliest_ns: Vec<u64>,
    pub r#gen: u32,
}

impl Partitions {
    pub(crate) fn new(partitions: u32) -> Partitions {
        let n = partitions as usize;
        Partitions {
            logs: vec![VecDeque::new(); n],
            next_offset: vec![0; n],
            committed: vec![0; n],
            end: vec![0; n],
            owner: vec![NONE; n],
            paused_until: vec![0; n],
            inflight_msg: vec![None; n],
            earliest_ns: vec![0; n],
            r#gen: 0,
        }
    }

    pub(crate) fn lag(&self) -> u64 {
        self.end
            .iter()
            .zip(&self.committed)
            .map(|(&e, &c)| e.saturating_sub(c))
            .sum()
    }
}

pub(crate) fn partition_of(key: PartitionKey, sku_hash: u64, order: u32, partitions: u32) -> u32 {
    let p = u64::from(partitions.max(1));
    match key {
        PartitionKey::Sku => (sku_hash % p) as u32,
        PartitionKey::Order => (u64::from(order) % p) as u32,
    }
}

impl FlashSale {
    pub(crate) fn kafka_assign_initial(&mut self, q: usize) {
        let queue = &mut self.queues[q];
        let live = queue
            .consumers
            .iter()
            .enumerate()
            .filter_map(|(i, &(w, r))| {
                self.workers[usize::from(w)].up[usize::from(r)].then_some(i)
            });
        let Some(parts) = &mut queue.kafka else {
            return;
        };
        let n_parts = parts.logs.len();
        assign_range(&mut parts.owner, n_parts, live);
    }

    pub(crate) fn kafka_publish(&mut self, ctx: &mut Ctx<Event>, q: usize, msg_id: u32) {
        let Broker::Kafka {
            partitions, key, ..
        } = self.topo.queues[q].cfg.broker
        else {
            unreachable!("kafka_publish on non-kafka queue");
        };
        let (sku, order, buyer, created_by) = {
            let m = &self.queues[q].msgs[msg_id as usize];
            (m.sku, m.order, m.buyer, m.created_by)
        };
        let ord_key = if order != NONE {
            order
        } else if created_by != NONE {
            created_by
        } else {
            buyer
        };
        let sku_hash = self.sku_hashes[usize::from(sku)];
        let p = partition_of(key, sku_hash, ord_key, partitions) as usize;
        let parts = self.queues[q].kafka.as_mut().expect("kafka partitions");
        let off = parts.end[p];
        parts.end[p] += 1;
        parts.logs[p].push_back(msg_id);
        let m = &mut self.queues[q].msgs[msg_id as usize];
        m.partition = p as u16;
        m.offset = off;
        self.kafka_lag_gauge(ctx, q);
    }

    pub(crate) fn kafka_deliver(&mut self, ctx: &mut Ctx<Event>, q: usize) {
        let Broker::Kafka {
            commit,
            consumer: KafkaConsumer::Group,
            ..
        } = self.topo.queues[q].cfg.broker
        else {
            return;
        };
        let now = ctx.now().as_ns();
        let n_parts = self.queues[q].kafka.as_ref().expect("kafka").logs.len();
        let redeliveries_h = self.hd().queues[q].redeliveries;
        for p in 0..n_parts {
            let (owner, paused_until, inflight_msg, next_off, committed, end, earliest) = {
                let parts = self.queues[q].kafka.as_ref().expect("kafka");
                (
                    parts.owner[p],
                    parts.paused_until[p],
                    parts.inflight_msg[p],
                    parts.next_offset[p],
                    parts.committed[p],
                    parts.end[p],
                    parts.earliest_ns[p],
                )
            };
            if owner == NONE || paused_until > now || inflight_msg.is_some() || next_off >= end {
                continue;
            }
            let (w, r) = self.queues[q].consumers[owner as usize];
            if !self.workers[usize::from(w)].up[usize::from(r)] {
                continue;
            }
            let idx = (next_off - committed) as usize;
            let (msg_id, n, d, earliest_msg) = {
                let qu = &mut self.queues[q];
                let parts = qu.kafka.as_mut().expect("kafka");
                let msg_id = parts.logs[p][idx];
                parts.next_offset[p] += 1;
                parts.inflight_msg[p] = Some(msg_id);
                qu.inflight[owner as usize] += 1;
                let m = &mut qu.msgs[msg_id as usize];
                m.owner = owner;
                m.deliveries = m.deliveries.saturating_add(1);
                m.lease_gen = m.lease_gen.wrapping_add(1);
                let n = u32::from(m.deliveries);
                let earliest_msg = m.earliest_redeliver_ns;
                if n > 1 {
                    qu.redelivered += 1;
                    ctx.metrics.inc(redeliveries_h, 1);
                }
                if commit == OffsetCommit::BeforeProcess {
                    parts.committed[p] = parts.committed[p].max(next_off + 1);
                    parts.logs[p].pop_front();
                }
                let d = self.topo.queues[q]
                    .cfg
                    .deliver_time
                    .sample_ns(&mut qu.deliver_stream);
                (msg_id, n, d, earliest_msg)
            };
            let at = now.saturating_add(d).max(earliest).max(earliest_msg);
            ctx.schedule_at(
                SimTime(at),
                Event::Deliver {
                    queue: q as u16,
                    msg: msg_id,
                    n,
                },
            );
        }
        self.kafka_lag_gauge(ctx, q);
        self.queue_gauges(ctx, q);
    }

    pub(crate) fn kafka_ack(
        &mut self,
        ctx: &mut Ctx<Event>,
        q: usize,
        msg_id: u32,
        lease_gen: u32,
    ) {
        let (owner, part, off, m_gen) = {
            let m = &self.queues[q].msgs[msg_id as usize];
            (m.owner, usize::from(m.partition), m.offset, m.lease_gen)
        };
        if owner == NONE || m_gen != lease_gen {
            return;
        }
        self.queues[q].msgs[msg_id as usize].owner = NONE;
        self.queues[q].inflight[owner as usize] -= 1;
        let parts = self.queues[q].kafka.as_mut().expect("kafka");
        if parts.inflight_msg[part] == Some(msg_id) {
            parts.inflight_msg[part] = None;
        }
        if off >= parts.committed[part] {
            let new_committed = off + 1;
            let drop_n = (new_committed - parts.committed[part]) as usize;
            for _ in 0..drop_n.min(parts.logs[part].len()) {
                parts.logs[part].pop_front();
            }
            parts.committed[part] = new_committed;
        }
        self.kafka_lag_gauge(ctx, q);
        self.queue_gauges(ctx, q);
        self.kafka_deliver(ctx, q);
    }

    pub(crate) fn kafka_nack(
        &mut self,
        ctx: &mut Ctx<Event>,
        q: usize,
        msg_id: u32,
        lease_gen: u32,
    ) {
        let (owner, part, m_gen) = {
            let m = &self.queues[q].msgs[msg_id as usize];
            (m.owner, usize::from(m.partition), m.lease_gen)
        };
        if owner == NONE || m_gen != lease_gen {
            return;
        }
        let now = ctx.now().as_ns();
        {
            let qu = &mut self.queues[q];
            qu.msgs[msg_id as usize].owner = NONE;
            qu.msgs[msg_id as usize].earliest_redeliver_ns = now + MS;
            qu.inflight[owner as usize] -= 1;
            let parts = qu.kafka.as_mut().expect("kafka");
            parts.inflight_msg[part] = None;
            parts.next_offset[part] = parts.committed[part];
            parts.earliest_ns[part] = now + MS;
        }
        self.queue_gauges(ctx, q);
        self.kafka_deliver(ctx, q);
    }

    pub(crate) fn kafka_rebalance(&mut self, ctx: &mut Ctx<Event>, q: usize) {
        let Broker::Kafka {
            rebalance,
            rebalance_ms,
            consumer: KafkaConsumer::Group,
            ..
        } = self.topo.queues[q].cfg.broker
        else {
            return;
        };
        let now = ctx.now().as_ns();
        let pause_until = now.saturating_add(u64::from(rebalance_ms) * MS);
        let live: Vec<usize> = self.queues[q]
            .consumers
            .iter()
            .enumerate()
            .filter_map(|(c, &(w, r))| self.workers[usize::from(w)].up[usize::from(r)].then_some(c))
            .collect();
        let n_parts = self.queues[q].kafka.as_ref().expect("kafka").logs.len();
        let mut new_owners = vec![NONE; n_parts];
        assign_range(&mut new_owners, n_parts, live.into_iter());
        let r#gen = {
            let qu = &mut self.queues[q];
            let parts = qu.kafka.as_mut().expect("kafka");
            parts.r#gen = parts.r#gen.wrapping_add(1);
            for (p, &new_owner) in new_owners.iter().enumerate() {
                let changed = parts.owner[p] != new_owner;
                parts.owner[p] = new_owner;
                if rebalance == Rebalance::Classic || changed {
                    parts.paused_until[p] = pause_until;
                    if let Some(mid) = parts.inflight_msg[p].take() {
                        let old_c = qu.msgs[mid as usize].owner;
                        if old_c != NONE {
                            qu.inflight[old_c as usize] =
                                qu.inflight[old_c as usize].saturating_sub(1);
                            qu.msgs[mid as usize].owner = NONE;
                        }
                    }
                    parts.next_offset[p] = parts.committed[p];
                }
            }
            parts.r#gen
        };
        ctx.metrics.inc(self.hd().queues[q].rebalances, 1);
        ctx.schedule_at(
            SimTime(pause_until),
            Event::RebalanceDone {
                queue: q as u16,
                r#gen,
            },
        );
        self.queue_gauges(ctx, q);
    }

    pub(crate) fn rebalance_done(&mut self, ctx: &mut Ctx<Event>, q: usize, _gen: u32) {
        if self.queues[q].kafka.is_none() {
            return;
        }
        self.kafka_deliver(ctx, q);
    }

    pub(crate) fn kafka_lag_gauge(&self, ctx: &mut Ctx<Event>, q: usize) {
        let Some(g) = self.hd().queues[q].consumer_lag else {
            return;
        };
        let lag = match self.topo.queues[q].cfg.broker {
            Broker::Kafka {
                consumer: KafkaConsumer::Share,
                ..
            } => self.queues[q]
                .published
                .saturating_sub(self.queues[q].share_done),
            Broker::Kafka { .. } => self.queues[q].kafka.as_ref().map_or(0, Partitions::lag),
            _ => 0,
        };
        ctx.metrics.set_gauge(g, lag as f64);
    }
}

fn assign_range(owners: &mut [u32], n_parts: usize, live: impl Iterator<Item = usize>) {
    let live: Vec<usize> = live.collect();
    if live.is_empty() {
        owners.fill(NONE);
        return;
    }
    let m = live.len();
    let base = n_parts / m;
    let rem = n_parts % m;
    let mut p = 0;
    for (i, &c) in live.iter().enumerate() {
        let count = base + usize::from(i < rem);
        for _ in 0..count {
            owners[p] = c as u32;
            p += 1;
        }
    }
}
