# mq - broker adapters

`Bus` (`bus.go`) is one broker connection as checkout, relay and worker use it (`Declare`, `Publish`, `ConsumeTracked`, `Ready`, `Purge`, `Close`); each adapter maps `Ack` results (`AckOK`, `NackRequeue`, `NackDrop`, close-unacked) onto the broker's own delivery model.

| File | What |
| --- | --- |
| `bus.go` | `Bus` interface, `Kind`/`Validate` of a `queue_stream.broker` object (no connection), `Open` (URL scheme amqp, kafka, nats, redis or http for SQS), RabbitMQ `Bus` wrapper |
| `mq.go` | Shared types (`Broker`, `Message`, `Delivery`, `Ack`) and the RabbitMQ `Conn` (`Dial`, durable quorum queues with optional dead-letter queue, publisher confirms) |
| `kafka.go` | Kafka via franz-go: acks map to offsets; `Ready` is consumer lag |
| `nats.go` | NATS JetStream pull consumer, `max_ack_pending` as prefetch |
| `redisstreams.go` | Redis/Valkey Streams: consumer groups, autoclaim of stuck entries |
| `sqs.go` | SQS API (against ElasticMQ) with a dead-letter queue |

## Test

```sh
cd services && go test -race ./internal/mq                        # brokers_test.go, mq_test.go
cd services && go test -race -tags integration ./internal/mq      # brokers_integration_test.go, mq_integration_test.go; real brokers
```

## Gotchas

- Acknowledgment may finish after the consumer context is cancelled (a handled delivery is still acked).
- Broker images are pinned in `cli/internal/images`.
