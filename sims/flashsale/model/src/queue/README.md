# model/src/queue

Message queues and streams (RabbitMQ, NATS, SQS, Kafka, Redis Streams) feeding workers.

- `mod.rs` - common queue behaviour. `kafka.rs` - partitions, keys, offsets, consumer-group rebalances, share groups. `streams.rs` - Redis Streams pending entry list and `XAUTOCLAIM`.

Consumers: `../worker.rs`, `../outbox.rs`. Tests: `tests/queue.rs`, `tests/delivery.rs`.
