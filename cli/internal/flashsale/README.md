# flashsale - FlashSale design -> real containers

Parses the FlashSale design JSON (`ParseDesign`: `Design`, `Box`, `Link`) and renders it into target-neutral `stack.Service`s (`Services(d, RenderOptions)`). Renderers register per (kind, technology) in `init()` through `register(KindTech{...})`; `RealSupport()` lists what is real. Unlisted technologies are model-only or opt-in (catalogue: `apps/web/content/docs/real-catalogue.mdx`).

## Rendering (registered technologies in brackets)

| File | What |
| --- | --- |
| `design.go` | `Design`, `Box`, `Link`, `Preset`, `ParseDesign`, `IsAdmissionKind` |
| `registry.go` | `KindTech`, `register`, `RealSupport`, default technology per kind |
| `render.go` | `Services`, `RenderOptions`, `ProxyName`; the core renderer (checkout, fakepay, Postgres, proxies) |
| `render_lb.go` | Load-balancer capability checks and haproxy [haproxy]; `nginx.go` builds nginx.conf |
| `render_envoy.go`, `render_traefik.go`, `render_apisix.go` | Envoy, Traefik and APISIX LBs (no retries, so a POST is never repeated) |
| `render_edge.go` | Admission services (waiting room, lottery, bot filter) and checkout admission |
| `render_modsecurity.go` | Bot filter on ModSecurity/CRS [bot_filter/modsecurity] |
| `render_cdn.go` | [cdn/varnish, cdn/nginx_cache] |
| `render_ratelimit.go` | [rate_limiter/nginx_envoy, apisix, haproxy] |
| `render_kv.go` | [cache_kv/redis, cache_kv/memcached, nosql/dynamodb] |
| `render_async.go` | Valkey topology with replicas, replication proxies |
| `render_queues.go` | [queue_stream/kafka, redpanda, nats, redis_streams, sqs (ElasticMQ)] |
| `render_mysql.go` | [mysql] |
| `render_dsql.go` | [connection_pooler/proxysql, distributed_sql/tidb, vitess, yugabyte, cockroachdb] |
| `render_patroni.go` | Postgres with replicas on Docker: 3 etcd + Patroni nodes |
| `render_debezium.go` | Debezium Server for the outbox relay in CDC mode; replication slot name |
| `cnpg.go`, `kube.go` | Kubernetes target: CloudNativePG replicas; `KubeSpec`, `ClusterSpec`, `GatewaySpec` specs |

## Runtime support (talks to the running stack)

`db.go` (`Migrate`, DSN helpers, auth errors), `mysql.go` (`MySQLClient`, MySQL migrate), `stores.go` (`StockLayout`, `StockLevels`), `kvstores.go` + `valkey.go` (`StockKV`, managed Valkey), `walslot.go` (WAL retained bytes, drop slot), admin/gauge readers `pgbouncer.go`, `proxysql.go`, `rabbit.go`, `queue_gauges.go` (Kafka/NATS/Streams/SQS).

## Own instances (`--postgres`, MySQL)

`own.go` (`ParseOwnPostgres` with a host `Lookup` policy, `InspectOwn`; only schema `failcraft_` + sim id is touched, refusals wrap `ErrOwnRefused`) and `own_mysql.go` (parse, inspect, migrate, purge).

## Subfolders

`migrations/` ([README](migrations/README.md), embedded by `db.go`), `patroni/` ([README](patroni/README.md)), `testdata/` (`compose-preset1|06|08.golden.json`, Compose render goldens).

## Test

```sh
cd cli && go test -race ./internal/flashsale
cd cli && go test -race -tags integration ./internal/flashsale   # db, mysql, own, queue_gauges, stores, walslot; need Docker
```

Gotchas: update a golden only with its renderer change; images come from `internal/images`; `down --purge` drops the own-instance schema.
