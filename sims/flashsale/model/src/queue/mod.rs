//! D16: message queues and streams (RabbitMQ, NATS, SQS, Kafka, Redis Streams).

pub(crate) mod kafka;
pub(crate) mod streams;

use std::collections::VecDeque;

use failcraft_engine_core::{Ctx, SampleNs, SimTime, Xoshiro256PlusPlus};
use failcraft_schema::{Broker, KafkaConsumer};

use crate::entities::NONE;
use crate::model::{Event, FlashSale, MS};
use crate::sql::Effect;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MsgKind {
    OrderRequested,
    OrderCreated,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Producer {
    Attempt(u32),
    Relay(u16),
}

pub(crate) struct Msg {
    pub kind: MsgKind,
    pub order: u32,
    pub claim_row: u32,
    pub sku: u16,
    pub buyer: u32,
    pub deliveries: u16,
    pub poison: bool,
    pub owner: u32,
    pub producer: Producer,
    pub created_by: u32,
    pub earliest_redeliver_ns: u64,
    pub lease_gen: u32,
    pub partition: u16,
    pub offset: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueueView {
    pub ready: u32,
    pub inflight: u32,
    pub published: u64,
    pub redelivered: u64,
    pub dead: u64,
}

pub(crate) struct Queue {
    pub consumers: Vec<(u16, u16)>,
    pub rr: usize,
    pub ready: VecDeque<u32>,
    pub msgs: Vec<Msg>,
    pub inflight: Vec<u32>,
    pub blocked_publishers: VecDeque<u32>,
    pub published: u64,
    pub redelivered: u64,
    pub dead: u64,
    pub share_done: u64,
    pub kafka: Option<kafka::Partitions>,
    pub pel: Option<streams::Pel>,
    pub publish_stream: Xoshiro256PlusPlus,
    pub deliver_stream: Xoshiro256PlusPlus,
}

impl Queue {
    pub(crate) fn new(
        broker: &Broker,
        publish_stream: Xoshiro256PlusPlus,
        deliver_stream: Xoshiro256PlusPlus,
        reserve_msgs: usize,
    ) -> Queue {
        let kafka = match broker {
            Broker::Kafka {
                partitions,
                consumer: KafkaConsumer::Group,
                ..
            } => Some(kafka::Partitions::new(*partitions)),
            _ => None,
        };
        let pel =
            matches!(broker, Broker::RedisStreams { .. }).then(|| streams::Pel::new(reserve_msgs));
        Queue {
            consumers: Vec::new(),
            rr: 0,
            ready: VecDeque::with_capacity(reserve_msgs),
            msgs: Vec::with_capacity(reserve_msgs),
            inflight: Vec::new(),
            blocked_publishers: VecDeque::with_capacity(reserve_msgs),
            published: 0,
            redelivered: 0,
            dead: 0,
            share_done: 0,
            kafka,
            pel,
            publish_stream,
            deliver_stream,
        }
    }

    pub(crate) fn add_consumer(&mut self, worker: u16, replica: u16) {
        self.consumers.push((worker, replica));
        self.inflight.push(0);
    }

    fn ready_count(&self) -> u32 {
        if let Some(parts) = &self.kafka {
            parts
                .end
                .iter()
                .zip(&parts.next_offset)
                .map(|(&e, &o)| e.saturating_sub(o))
                .sum::<u64>() as u32
        } else {
            self.ready.len() as u32
        }
    }
}

impl FlashSale {
    pub fn queue_view(&self, q: usize) -> QueueView {
        let qu = &self.queues[q];
        QueueView {
            ready: qu.ready_count(),
            inflight: qu.inflight.iter().sum(),
            published: qu.published,
            redelivered: qu.redelivered,
            dead: qu.dead,
        }
    }

    pub(crate) fn queue_gauges(&self, ctx: &mut Ctx<Event>, q: usize) {
        let (qu, h) = (&self.queues[q], &self.hd().queues[q]);
        ctx.metrics
            .set_gauge(h.queue_depth, f64::from(qu.ready_count()));
        let inflight: u32 = qu.inflight.iter().sum();
        ctx.metrics.set_gauge(h.inflight, f64::from(inflight));
    }

    /// Starts publishing a message to queue `q`. The broker ack arrives via
    /// `Effect::PublishAck` once `publish_time` elapses and any memory alarm clears.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn publish(
        &mut self,
        ctx: &mut Ctx<Event>,
        q: usize,
        producer: Producer,
        kind: MsgKind,
        order: u32,
        claim_row: u32,
        sku: u16,
        buyer: u32,
        created_by: u32,
    ) -> u32 {
        let qu = &mut self.queues[q];
        let id = qu.msgs.len() as u32;
        qu.msgs.push(Msg {
            kind,
            order,
            claim_row,
            sku,
            buyer,
            deliveries: 0,
            poison: false,
            owner: NONE,
            producer,
            created_by,
            earliest_redeliver_ns: 0,
            lease_gen: 0,
            partition: 0,
            offset: 0,
        });
        let d = self.topo.queues[q]
            .cfg
            .publish_time
            .sample_ns(&mut qu.publish_stream);
        ctx.schedule_in(
            d,
            Event::Published {
                queue: q as u16,
                msg: id,
            },
        );
        id
    }

    fn memory_alarm(&self, q: usize) -> usize {
        match self.topo.queues[q].cfg.broker {
            Broker::Rabbitmq {
                memory_alarm_msgs, ..
            } => memory_alarm_msgs as usize,
            _ => usize::MAX,
        }
    }

    fn prefetch_limit(&self, q: usize) -> u32 {
        match self.topo.queues[q].cfg.broker {
            Broker::Rabbitmq { prefetch, .. } => prefetch,
            _ => u32::MAX,
        }
    }

    fn total_inflight_cap(&self, q: usize) -> u32 {
        match self.topo.queues[q].cfg.broker {
            Broker::Nats {
                max_ack_pending, ..
            } => max_ack_pending,
            _ => u32::MAX,
        }
    }

    fn lease_ms(&self, q: usize) -> Option<u32> {
        match self.topo.queues[q].cfg.broker {
            Broker::Nats { ack_wait_ms, .. } => Some(ack_wait_ms),
            Broker::Sqs {
                visibility_timeout_ms,
                ..
            } => Some(visibility_timeout_ms),
            Broker::Kafka {
                consumer: KafkaConsumer::Share,
                ..
            } => Some(kafka::SHARE_LEASE_MS),
            _ => None,
        }
    }

    pub(crate) fn queue_published(&mut self, ctx: &mut Ctx<Event>, q: usize, msg_id: u32) {
        let alarm = self.memory_alarm(q);
        if self.queues[q].ready.len() >= alarm {
            self.queues[q].blocked_publishers.push_back(msg_id);
            return;
        }
        self.admit_published(ctx, q, msg_id);
        self.deliver(ctx, q);
    }

    fn admit_published(&mut self, ctx: &mut Ctx<Event>, q: usize, msg_id: u32) {
        let producer = self.queues[q].msgs[msg_id as usize].producer;
        let is_kafka_group = matches!(
            self.topo.queues[q].cfg.broker,
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                ..
            }
        );
        {
            let qu = &mut self.queues[q];
            if !is_kafka_group {
                qu.ready.push_back(msg_id);
            }
            qu.published += 1;
        }
        if is_kafka_group {
            self.kafka_publish(ctx, q, msg_id);
        } else {
            self.kafka_lag_gauge(ctx, q);
        }
        ctx.metrics.inc(self.hd().queues[q].published, 1);
        self.queue_gauges(ctx, q);
        self.effects.push_back(Effect::PublishAck {
            producer,
            msg: msg_id,
        });
    }

    fn unblock_publishers(&mut self, ctx: &mut Ctx<Event>, q: usize) {
        let alarm = self.memory_alarm(q);
        while self.queues[q].ready.len() < alarm {
            let Some(msg_id) = self.queues[q].blocked_publishers.pop_front() else {
                break;
            };
            self.admit_published(ctx, q, msg_id);
        }
    }

    pub(crate) fn deliver(&mut self, ctx: &mut Ctx<Event>, q: usize) {
        if matches!(
            self.topo.queues[q].cfg.broker,
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                ..
            }
        ) {
            self.kafka_deliver(ctx, q);
            return;
        }
        let prefetch = self.prefetch_limit(q);
        let cap = self.total_inflight_cap(q);
        let lease_ms = self.lease_ms(q);
        let n_consumers = self.queues[q].consumers.len();
        if n_consumers == 0 {
            return;
        }
        let now = ctx.now().as_ns();
        let redeliveries_h = self.hd().queues[q].redeliveries;
        while !self.queues[q].ready.is_empty() {
            let total_inflight: u32 = self.queues[q].inflight.iter().sum();
            if total_inflight >= cap {
                break;
            }
            let rr = self.queues[q].rr;
            let chosen = (0..n_consumers).find_map(|off| {
                let c = (rr + off) % n_consumers;
                let (w, r) = self.queues[q].consumers[c];
                let up = self.workers[usize::from(w)].up[usize::from(r)];
                (up && self.queues[q].inflight[c] < prefetch).then_some(c)
            });
            let Some(c) = chosen else {
                break;
            };
            let (msg_id, n, lease_gen, d, earliest) = {
                let qu = &mut self.queues[q];
                qu.rr = (c + 1) % n_consumers;
                let msg_id = qu.ready.pop_front().expect("ready is non-empty");
                qu.inflight[c] += 1;
                let m = &mut qu.msgs[msg_id as usize];
                m.owner = c as u32;
                m.deliveries = m.deliveries.saturating_add(1);
                m.lease_gen = m.lease_gen.wrapping_add(1);
                let n = u32::from(m.deliveries);
                let lease_gen = m.lease_gen;
                let earliest = m.earliest_redeliver_ns;
                if n > 1 {
                    qu.redelivered += 1;
                    ctx.metrics.inc(redeliveries_h, 1);
                }
                let d = self.topo.queues[q]
                    .cfg
                    .deliver_time
                    .sample_ns(&mut qu.deliver_stream);
                (msg_id, n, lease_gen, d, earliest)
            };
            let at = now.saturating_add(d).max(earliest);
            if let Some(pel) = &mut self.queues[q].pel {
                pel.insert(msg_id, c as u32, at);
            }
            ctx.schedule_at(
                SimTime(at),
                Event::Deliver {
                    queue: q as u16,
                    msg: msg_id,
                    n,
                },
            );
            if let Some(ms) = lease_ms {
                ctx.schedule_at(
                    SimTime(at.saturating_add(u64::from(ms) * MS)),
                    Event::LeaseExpire {
                        queue: q as u16,
                        msg: msg_id,
                        n: lease_gen,
                    },
                );
            }
            self.unblock_publishers(ctx, q);
        }
        self.queue_gauges(ctx, q);
    }

    pub(crate) fn queue_deliver_done(
        &mut self,
        ctx: &mut Ctx<Event>,
        q: usize,
        msg_id: u32,
        n: u32,
    ) {
        let m = &self.queues[q].msgs[msg_id as usize];
        if m.owner == NONE || u32::from(m.deliveries) != n {
            return;
        }
        let (w, r) = self.queues[q].consumers[m.owner as usize];
        let (w, r) = (usize::from(w), usize::from(r));
        if !self.workers[w].up[r] {
            return;
        }
        self.worker_deliver(ctx, w, r, msg_id);
    }

    pub(crate) fn ack(&mut self, ctx: &mut Ctx<Event>, q: usize, msg_id: u32, lease_gen: u32) {
        if matches!(
            self.topo.queues[q].cfg.broker,
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                ..
            }
        ) {
            self.kafka_ack(ctx, q, msg_id, lease_gen);
            return;
        }
        let m = &self.queues[q].msgs[msg_id as usize];
        let owner = m.owner;
        if owner == NONE || m.lease_gen != lease_gen {
            return;
        }
        self.queues[q].msgs[msg_id as usize].owner = NONE;
        self.queues[q].inflight[owner as usize] -= 1;
        if let Some(pel) = &mut self.queues[q].pel {
            pel.remove(msg_id);
        }
        if matches!(
            self.topo.queues[q].cfg.broker,
            Broker::Kafka {
                consumer: KafkaConsumer::Share,
                ..
            }
        ) {
            self.queues[q].share_done += 1;
            self.kafka_lag_gauge(ctx, q);
        }
        self.queue_gauges(ctx, q);
        self.deliver(ctx, q);
    }

    pub(crate) fn nack(&mut self, ctx: &mut Ctx<Event>, q: usize, msg_id: u32, lease_gen: u32) {
        if matches!(
            self.topo.queues[q].cfg.broker,
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                ..
            }
        ) {
            self.kafka_nack(ctx, q, msg_id, lease_gen);
            return;
        }
        let m = &self.queues[q].msgs[msg_id as usize];
        let owner = m.owner;
        if owner == NONE || m.lease_gen != lease_gen {
            return;
        }
        self.queues[q].msgs[msg_id as usize].owner = NONE;
        self.queues[q].inflight[owner as usize] -= 1;
        if let Some(pel) = &mut self.queues[q].pel {
            pel.remove(msg_id);
        }
        self.requeue_or_dlq(ctx, q, msg_id);
        self.queue_gauges(ctx, q);
        self.deliver(ctx, q);
    }

    pub(crate) fn lease_expire(
        &mut self,
        ctx: &mut Ctx<Event>,
        q: usize,
        msg_id: u32,
        lease_gen: u32,
    ) {
        let m = &self.queues[q].msgs[msg_id as usize];
        let owner = m.owner;
        if owner == NONE || m.lease_gen != lease_gen {
            return;
        }
        self.queues[q].msgs[msg_id as usize].owner = NONE;
        self.queues[q].inflight[owner as usize] -= 1;
        self.requeue_or_dlq(ctx, q, msg_id);
        self.queue_gauges(ctx, q);
        self.deliver(ctx, q);
    }

    /// D16: a crashed worker replica's unacked messages follow the broker's crash rule.
    pub(crate) fn queue_consumer_down(
        &mut self,
        ctx: &mut Ctx<Event>,
        q: usize,
        w: usize,
        r: usize,
    ) {
        match self.topo.queues[q].cfg.broker {
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                ..
            } => {
                self.kafka_rebalance(ctx, q);
                return;
            }
            Broker::Rabbitmq { .. } => {}
            _ => return,
        }
        let Some(c) = self.queues[q]
            .consumers
            .iter()
            .position(|&(cw, cr)| usize::from(cw) == w && usize::from(cr) == r)
        else {
            return;
        };
        let c_u32 = c as u32;
        self.queues[q].inflight[c] = 0;
        let n = self.queues[q].msgs.len();
        for id in 0..n {
            if self.queues[q].msgs[id].owner == c_u32 {
                self.queues[q].msgs[id].owner = NONE;
                self.requeue_or_dlq(ctx, q, id as u32);
            }
        }
        self.queue_gauges(ctx, q);
        self.deliver(ctx, q);
    }

    pub(crate) fn queue_consumer_up(&mut self, ctx: &mut Ctx<Event>, q: usize) {
        if matches!(
            self.topo.queues[q].cfg.broker,
            Broker::Kafka {
                consumer: KafkaConsumer::Group,
                ..
            }
        ) {
            self.kafka_rebalance(ctx, q);
        } else {
            self.deliver(ctx, q);
        }
    }

    fn requeue_or_dlq(&mut self, ctx: &mut Ctx<Event>, q: usize, msg_id: u32) {
        let deliveries = u32::from(self.queues[q].msgs[msg_id as usize].deliveries);
        enum Limit {
            Requeue,
            Drop,
            DeadLetter,
        }
        let action = match self.topo.queues[q].cfg.broker {
            Broker::Rabbitmq {
                delivery_limit,
                dead_letter,
                ..
            } if deliveries >= delivery_limit => {
                if dead_letter {
                    Limit::DeadLetter
                } else {
                    Limit::Drop
                }
            }
            Broker::Nats { max_deliver, .. } if deliveries >= max_deliver => Limit::Drop,
            Broker::Sqs {
                max_receive_count,
                dead_letter: true,
                ..
            } if deliveries >= max_receive_count => Limit::DeadLetter,
            Broker::Kafka {
                consumer: KafkaConsumer::Share,
                ..
            } if deliveries >= kafka::SHARE_DELIVERY_LIMIT => Limit::DeadLetter,
            _ => Limit::Requeue,
        };
        match action {
            Limit::DeadLetter => {
                self.queues[q].dead += 1;
                if matches!(
                    self.topo.queues[q].cfg.broker,
                    Broker::Kafka {
                        consumer: KafkaConsumer::Share,
                        ..
                    }
                ) {
                    self.queues[q].share_done += 1;
                    self.kafka_lag_gauge(ctx, q);
                }
                ctx.metrics.inc(self.hd().queues[q].dead_letters, 1);
            }
            Limit::Drop => {}
            Limit::Requeue => {
                let m = &mut self.queues[q].msgs[msg_id as usize];
                m.earliest_redeliver_ns = ctx.now().as_ns() + MS;
                self.queues[q].ready.push_back(msg_id);
            }
        }
    }
}
