# Tech research: messaging, async, payments, observability, coordination (2026-11-29)

Condensed from research agent report. RAM mostly estimates — measure.

## Shortlist
| Category | Default | Alternatives |
|---|---|---|
| Stream/log | **Kafka 4.4** (KRaft-only since 4.0; `apache/kafka`, `apache/kafka-native` for lite; Strimzi on k8s) | Redpanda (opt-in; source-available, not OSI), Redis Streams; later RocketMQ, Pulsar |
| Work queue | **RabbitMQ 4.4** quorum queues (MPL-2.0; Cluster Operator on k8s) | NATS JetStream 2.15 (Apache-2.0, CNCF graduated 2026-11), ElasticMQ (SQS semantics, ~30MB) |
| Outbox/CDC | **Built-in polling relay** (our own) | Debezium Server 3.7 (no Kafka needed) |
| Payments | **fakepay — our own** stateful fake provider + Toxiproxy | WireMock for non-payment 3rd parties |
| Observability | **OTel Collector → grafana/otel-lgtm 0.41** (dev-only bundle; ~800MiB idle; Grafana/Loki/Tempo AGPL unmodified = fine) | OpenObserve / Jaeger v2 (lite); SigNoz/ClickStack via OTLP (4GB+, don't bundle) |
| Coordination | **Lock strategies on Stock box** (Redis `SET NX PX`, PG advisory / FOR UPDATE) | etcd later; ZooKeeper skip |
| Skip | LocalStack (auth token required since 2026.03), Google Pub/Sub emulator, stripe-mock (stateless, no errors/webhooks), Mockoon, Hoverfly (RCE advisory), Prism, Bitnami charts (moved to bitnamilegacy 2025) | |

## Behaviours worth modelling
- **Kafka**: per-partition ordering; hot partition when keyed by one SKU; classic stop-the-world rebalance vs KIP-848 incremental (GA 4.0, opt-in `group.protocol=consumer`); consumer lag; at-least-once vs idempotent producer/transactions; share groups (queue semantics, GA 4.2; 30s lock, 5 attempts; broker DLQ in 4.4 via KIP-1191); leader failover vs `acks`/`min.insync.replicas`. Walmart: rebalance lag main pain. Uber: DLQ against head-of-line blocking.
- **RabbitMQ**: quorum queue delivery limit 20 then drop unless DLX; consumer_timeout 30 min; prefetch = backpressure; no publisher confirms → silent loss on broker kill; memory alarm blocks publishers; poison-message requeue loops; Raft leader failover.
- **NATS JetStream**: AckWait 30s redelivery; MaxDeliver; MaxAckPending 1000 stalls delivery; no DLQ (advisory only); `Nats-Msg-Id` dedup ~2 min window.
- **Redis Streams**: PEL grows when consumers die; manual XAUTOCLAIM; no DLQ; RAM-bounded retention; async replication loses acked entries on failover.
- **RocketMQ** (Alibaba): transactional half messages; delay messages for unpaid-order cancel; retry → DLQ per consumer group.
- **SQS semantics** (via ElasticMQ): visibility timeout 30s default; FIFO 300 msg/s (3,000 batched); 5-min dedup; redrive DLQ. (⚠ from 3rd-party summaries)
- **Debezium/CDC**: CDC lag; connector down → replication slot retains WAL → DB disk fills (Zalando pain); duplicates after restart; snapshot; per-PK ordering; outbox event router. Shopify: ~150 connectors, p99 <10s.
- **Payments (fakepay)**:
  - Stripe idempotency: first response stored incl. 500s, replayed; ≥24h pruning; key reuse w/ different params errors; concurrent duplicate → retryable conflict.
  - Webhooks: at-least-once, duplicates, unordered; Stripe retries up to 3 days; Adyen 10s timeout, retries up to 30 days (⚠).
  - Async outcomes: Adyen Received/Pending; final result minutes→days.
  - Razorpay: uncaptured auth auto-refunded after 3 days (⚠ some pages say 5); `created` → `failed` after ~10 min without bank response; late authorization up to 3 days (<0.5%); `payment.failed` then `payment.captured` possible.
  - UPI (NPCI): status check API 10s; check ≥60s after start, max 3 times, preferably within 2h; deemed-approved/pending → reconciliation; pay timeout cut 30s → 15s (2025-06-16).
  - Unknown outcome mode: commit then drop response → forces idempotent retry + status query reconciliation.
  - Knobs: latency distribution, decline/5xx/timeout mix, 429s, outage windows.
- **Locks**: Redlock unsafe for correctness (Kleppmann: GC pause + expiry, no fencing token); etcd revision as fencing token; PG session advisory locks leak under PgBouncer transaction pooling. Lesson: keep locks off hot path.

## UI vs Grafana split
- Our UI = the lesson: per-box live metrics, business invariants (oversold, double charge, orphaned payment, reconciliation), fault timeline, modelled-vs-real overlay. Real mode reads fixed PromQL via Prometheus HTTP API; browser sim emits same metric names → one UI renders both.
- Grafana = deep dive: per-box dashboards, traces/logs/profiles, exemplars; our UI deep-links (dashboard + time range + trace ID). Don't rebuild Grafana; don't require it for core lesson.

## Design note
- fakepay ideally one state machine shared by browser model and real-mode container (agent suggested TypeScript + small Node container). Revisit once engine language decided.

## RAM
- Default: Kafka ~1GB + RabbitMQ ~0.3GB + fakepay <0.1GB + otel-lgtm 1–2GB ≈ 2.5–3.5GB before app/DB/Redis.
- Lite: kafka-native/Redpanda ~0.5GB + NATS <0.1GB + OpenObserve 0.2–1GB ≈ 1–1.5GB.
- Heavy add-ons: Pulsar ≥4GB; SigNoz/ClickStack ≥4GB; RocketMQ ~1–1.5GB; Debezium 0.3–1GB.

## Key sources
- Kafka downloads: https://kafka.apache.org/community/downloads/ ; 4.4 release: https://kafka.apache.org/blog/2026/10/22/apache-kafka-4.4.0-release-announcement/
- Walmart Kafka: https://medium.com/walmartglobaltech/reliably-processing-trillions-of-kafka-messages-per-day-23494f553ef9
- Uber uForwarder: https://www.uber.com/us/en/blog/introducing-ufowarder/
- Shopify CDC: https://shopify.engineering/capturing-every-change-shopify-sharded-monolith
- RabbitMQ quorum queues: https://www.rabbitmq.com/docs/quorum-queues
- NATS CNCF graduation: https://www.cncf.io/announcements/2026/11/10/cncf-announces-nats-graduation-solidifying-a-production-ready-foundation-for-messaging-across-cloud-and-edge/
- Debezium releases: https://debezium.io/releases/ ; Zalando Debezium: https://engineering.zalando.com/posts/2025/12/contributing-to-debezium.html
- Stripe idempotency: https://docs.stripe.com/api/idempotent_requests ; webhooks: https://docs.stripe.com/webhooks
- Adyen result codes: https://docs.adyen.com/online-payments/build-your-integration/payment-result-codes/
- Razorpay late auth: https://razorpay.com/docs/payment-gateway/payments/late-authorization/
- NPCI UPI circular: https://www.npci.org.in/uploads/UPI_Consolidated_Circular_f9c023a0ef.pdf
- otel-lgtm: https://github.com/grafana/docker-otel-lgtm
- Kleppmann locks: https://martin.kleppmann.com/2016/02/08/how-to-do-distributed-locking.html
