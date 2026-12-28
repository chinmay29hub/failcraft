import { STRATEGY_LABEL } from "./capabilities";
import type { BoxKind } from "./catalogue";
import { ROLE_LABEL } from "./roles";

export interface FieldHint {
  label: string;
  help?: string;
  widget?: "radio-cards" | "segmented" | "select";
  unit?: "ms";
  options?: Record<string, { label: string; help?: string }>;
  variantDefaults?: Record<string, Record<string, unknown>>;
  hidden?: boolean;
}

const opts = (labels: Record<string, string>): FieldHint["options"] =>
  Object.fromEntries(Object.entries(labels).map(([k, label]) => [k, { label }]));

const STRATEGY_HELP: Record<string, string> = {
  naive_rmw: "Fast, but oversells under contention",
  select_for_update: "Correct; buyers queue on one row lock",
  optimistic: "Correct; retries pile up under contention",
  conditional_update: "Correct; simplest atomic decrement",
  group_commit: "Coalesces concurrent stock updates into one batch write",
  row_per_unit: "One row per inventory unit, claimed via SKIP LOCKED",
  bucketed: "Splits SKU stock across N buckets to reduce lock contention",
  lua_reservation: "Atomic Lua check-and-decrement script in cache/KV",
  kv_decr: "Single DECR key operation; negative values restored via INCR",
  redis_lock: "Distributed SET NX PX mutex before reading/updating stock",
  advisory_lock: "Postgres advisory lock keyed by SKU before update",
};

const ISOLATION_HINT: FieldHint = {
  label: "Isolation level",
  widget: "segmented",
  options: opts({
    read_committed: "Read committed",
    repeatable_read: "Repeatable",
    serializable: "Serializable",
  }),
};

const STRATEGY_HINTS: Record<string, FieldHint> = {
  strategy: {
    label: "Inventory strategy",
    help: "How checkout takes one unit of stock.",
    widget: "radio-cards",
    options: Object.fromEntries(
      Object.entries(STRATEGY_LABEL).map(([k, label]) => [k, { label, help: STRATEGY_HELP[k] }]),
    ),
    variantDefaults: {
      optimistic: { max_retries: 3 },
      group_commit: { max_batch: 32, max_wait_us: 500 },
      row_per_unit: { on_empty: "wait_locked" },
      bucketed: { buckets: 8, probes: 1 },
      redis_lock: { ttl_ms: 1000, fencing: false },
      advisory_lock: { scope: "transaction" },
      kv_decr: { on_zero: "success" },
    },
  },
  "strategy.max_retries": { label: "Max retries" },
  "strategy.max_batch": { label: "Max batch size" },
  "strategy.max_wait_us": { label: "Max batch wait (µs)" },
  "strategy.on_empty": {
    label: "When empty",
    widget: "segmented",
    options: opts({ sold_out: "Sold out", wait_locked: "Wait for locks" }),
  },
  "strategy.on_zero": {
    label: "Memcached reply of 0",
    widget: "segmented",
    options: opts({ success: "Sale (oversells)", sold_out: "Sold out (undersells)" }),
  },
  "strategy.buckets": { label: "Buckets" },
  "strategy.probes": { label: "Probes per attempt" },
  "strategy.ttl_ms": { label: "Lock TTL", unit: "ms" },
  "strategy.fencing": { label: "Fencing tokens" },
  "strategy.scope": {
    label: "Advisory lock scope",
    widget: "segmented",
    options: opts({ session: "Session", transaction: "Transaction" }),
  },
};

const REPLICATION_HINTS: Record<string, FieldHint> = {
  replication: {
    label: "Replication",
    widget: "segmented",
    options: opts({ none: "None", async: "Async", sync: "Sync" }),
    variantDefaults: {
      async: { replicas: 1, lag: { kind: "exponential", mean_ns: 1_000_000 } },
      sync: { replicas: 1, lag: { kind: "exponential", mean_ns: 1_000_000 } },
    },
  },
  "replication.replicas": { label: "Read replicas" },
  "replication.lag": { label: "Replication lag" },
};

/** `retry` and its nested fields, keyed under `prefix` (checkout `retry`, buyers `buyers.retry`). */
const retry = (prefix: string, label: string): Record<string, FieldHint> => ({
  [prefix]: { label },
  [`${prefix}.max_attempts`]: { label: "Max attempts" },
  [`${prefix}.backoff`]: {
    label: "Backoff",
    widget: "select",
    options: opts({
      none: "None",
      fixed: "Fixed",
      exponential: "Exponential",
      full_jitter: "Full jitter",
      decorrelated_jitter: "Decorrelated jitter",
    }),
    variantDefaults: {
      fixed: { ms: 100 },
      exponential: { base_ms: 50, cap_ms: 2000 },
      full_jitter: { base_ms: 50, cap_ms: 2000 },
      decorrelated_jitter: { base_ms: 50, cap_ms: 2000 },
    },
  },
  [`${prefix}.backoff.ms`]: { label: "Delay", unit: "ms" },
  [`${prefix}.backoff.base_ms`]: { label: "Base delay", unit: "ms" },
  [`${prefix}.backoff.cap_ms`]: { label: "Max delay", unit: "ms" },
});

const hopRetryHints = (prefix = "retry"): Record<string, FieldHint> => ({
  [prefix]: { label: "HTTP retries", help: "Retry policy per HTTP hop." },
  [`${prefix}.retries`]: { label: "Retries" },
  [`${prefix}.per_try_timeout_ms`]: { label: "Per-try timeout", unit: "ms" },
  [`${prefix}.backoff`]: {
    label: "Backoff",
    widget: "select",
    options: opts({
      none: "None",
      fixed: "Fixed",
      exponential: "Exponential",
      full_jitter: "Full jitter",
      decorrelated_jitter: "Decorrelated jitter",
    }),
    variantDefaults: {
      fixed: { ms: 100 },
      exponential: { base_ms: 50, cap_ms: 2000 },
      full_jitter: { base_ms: 50, cap_ms: 2000 },
      decorrelated_jitter: { base_ms: 50, cap_ms: 2000 },
    },
  },
  [`${prefix}.backoff.ms`]: { label: "Delay", unit: "ms" },
  [`${prefix}.backoff.base_ms`]: { label: "Base delay", unit: "ms" },
  [`${prefix}.backoff.cap_ms`]: { label: "Max delay", unit: "ms" },
});

const probeHints = (prefix: string, label: string): Record<string, FieldHint> => ({
  [prefix]: { label },
  [`${prefix}.enabled`]: { label: "Enabled" },
  [`${prefix}.check`]: {
    label: "Check",
    widget: "segmented",
    options: opts({ process: "Process", database: "Database" }),
  },
  [`${prefix}.initial_delay_ms`]: { label: "Initial delay", unit: "ms" },
  [`${prefix}.period_ms`]: { label: "Period", unit: "ms" },
  [`${prefix}.timeout_ms`]: { label: "Timeout", unit: "ms" },
  [`${prefix}.failure_threshold`]: { label: "Failure threshold" },
});

export const BOX_HINTS: Record<BoxKind, Record<string, FieldHint>> = {
  buyers: {},
  postgres: {
    ...STRATEGY_HINTS,
    isolation: ISOLATION_HINT,
    max_connections: {
      label: "max_connections",
      help: "Connections above this fail with too_many_clients.",
    },
    cpu_cores: { label: "CPU cores" },
    stmt_time: { label: "Statement time" },
    commit_time: { label: "Commit time" },
    ...REPLICATION_HINTS,
  },
  mysql: {
    ...STRATEGY_HINTS,
    isolation: ISOLATION_HINT,
    max_connections: {
      label: "max_connections",
      help: "Connections above this fail with too_many_clients.",
    },
    cpu_cores: { label: "CPU cores" },
    stmt_time: { label: "Statement time" },
    commit_time: { label: "Commit time" },
    deadlock_detect: { label: "Deadlock detection" },
    deadlock_check_ns: { label: "Deadlock check interval (ns)" },
    lock_wait_timeout_ms: { label: "Lock wait timeout", unit: "ms" },
    ...REPLICATION_HINTS,
  },
  distributed_sql: {
    flavor: {
      label: "Engine flavor",
      widget: "segmented",
      options: opts({
        yugabyte: "YugabyteDB",
        tidb: "TiDB",
        vitess: "Vitess",
        cockroachdb: "CockroachDB (opt-in license)",
        aurora: "Aurora (model only)",
        aurora_dsql: "Aurora DSQL (model only)",
        spanner: "Spanner (model only)",
      }),
      variantDefaults: {
        yugabyte: { read_committed_enabled: false },
        tidb: { tso_time: { kind: "constant", ns: 100_000 } },
        vitess: {},
        cockroachdb: {},
        aurora: {},
        aurora_dsql: {},
        spanner: { commit_wait: { kind: "constant", ns: 5_000_000 } },
      },
    },
    "flavor.read_committed_enabled": { label: "READ COMMITTED enabled" },
    "flavor.tso_time": { label: "TSO timestamp fetch" },
    "flavor.commit_wait": { label: "Commit wait" },
    isolation: ISOLATION_HINT,
    max_connections: { label: "max_connections" },
    nodes: { label: "Nodes" },
    cores_per_node: { label: "Cores per node" },
    stmt_time: { label: "Statement time" },
    commit_time: { label: "Commit time" },
    raft_rtt: { label: "Raft / replication RTT" },
    ...STRATEGY_HINTS,
  },
  nosql: {
    flavor: {
      label: "Engine flavor",
      widget: "segmented",
      options: opts({
        dynamodb: "DynamoDB",
        cassandra_lwt: "Cassandra LWT (model only)",
        aerospike_ap: "Aerospike AP (model only)",
      }),
      variantDefaults: {
        dynamodb: { item_wcu: 1000 },
        aerospike_ap: {},
        cassandra_lwt: {
          rounds: 2,
          rtt: { kind: "constant", ns: 2_000_000 },
          cas_timeout_ms: 2000,
        },
      },
    },
    "flavor.item_wcu": { label: "Item WCU" },
    "flavor.rounds": { label: "Paxos rounds" },
    "flavor.rtt": { label: "Paxos RTT" },
    "flavor.cas_timeout_ms": { label: "CAS timeout", unit: "ms" },
    op_time: { label: "Operation time" },
    ...STRATEGY_HINTS,
  },
  connection_pooler: {
    flavor: {
      label: "Pooler",
      widget: "segmented",
      options: opts({
        pgbouncer: "PgBouncer",
        proxysql: "ProxySQL",
        rds_proxy: "RDS Proxy (model only)",
      }),
    },
    mode: {
      label: "Pooling mode",
      widget: "segmented",
      options: opts({ session: "Session", transaction: "Transaction" }),
    },
    pool_size: { label: "Server pool size" },
    max_client_conn: { label: "Max client connections" },
    pin_prob: { label: "Session pin probability" },
  },
  cache_kv: {
    flavor: {
      label: "Engine",
      widget: "segmented",
      options: opts({ valkey: "Valkey", redis: "Redis", memcached: "Memcached" }),
    },
    cmd_time: { label: "Command time" },
    script_time: { label: "Lua script time" },
    ...STRATEGY_HINTS,
    ...REPLICATION_HINTS,
  },
  queue_stream: {
    tech: {
      label: "Real software",
      widget: "select",
      options: opts({
        default: "As the broker",
        redpanda: "Redpanda (Kafka only, opt-in license)",
      }),
    },
    broker: {
      label: "Broker",
      widget: "select",
      options: opts({
        kafka: "Kafka",
        rabbitmq: "RabbitMQ",
        nats: "NATS JetStream",
        redis_streams: "Redis Streams",
        sqs: "Amazon SQS",
      }),
      variantDefaults: {
        kafka: {
          partitions: 8,
          key: "sku",
          rebalance: "consumer",
          rebalance_ms: 3000,
          commit: "after_process",
          consumer: "group",
        },
        rabbitmq: {
          prefetch: 10,
          delivery_limit: 20,
          dead_letter: true,
          memory_alarm_msgs: 100_000,
        },
        nats: { ack_wait_ms: 30_000, max_deliver: 5, max_ack_pending: 1000 },
        redis_streams: { autoclaim_idle_ms: 30_000, autoclaim_interval_ms: 5000 },
        sqs: { visibility_timeout_ms: 30_000, max_receive_count: 5, dead_letter: true },
      },
    },
    "broker.partitions": { label: "Partitions" },
    "broker.key": {
      label: "Partition key",
      widget: "segmented",
      options: opts({ sku: "SKU", order: "Order" }),
    },
    "broker.rebalance": {
      label: "Rebalance protocol",
      widget: "segmented",
      options: opts({ classic: "Classic", consumer: "Consumer" }),
    },
    "broker.rebalance_ms": { label: "Rebalance duration", unit: "ms" },
    "broker.commit": {
      label: "Offset commit",
      widget: "segmented",
      options: opts({ after_process: "After process", before_process: "Before process" }),
    },
    "broker.consumer": {
      label: "Consumer mode",
      widget: "segmented",
      options: opts({ group: "Consumer group", share: "Share group" }),
    },
    "broker.prefetch": { label: "Prefetch" },
    "broker.delivery_limit": { label: "Delivery limit" },
    "broker.dead_letter": { label: "Dead-letter queue" },
    "broker.memory_alarm_msgs": { label: "Memory alarm threshold" },
    "broker.ack_wait_ms": { label: "Ack wait", unit: "ms" },
    "broker.max_deliver": { label: "Max deliveries" },
    "broker.max_ack_pending": { label: "Max ack pending" },
    "broker.autoclaim_idle_ms": { label: "XAUTOCLAIM idle", unit: "ms" },
    "broker.autoclaim_interval_ms": { label: "XAUTOCLAIM interval", unit: "ms" },
    "broker.visibility_timeout_ms": { label: "Visibility timeout", unit: "ms" },
    "broker.max_receive_count": { label: "Max receive count" },
    publish_time: { label: "Publish latency" },
    deliver_time: { label: "Delivery latency" },
  },
  worker: {
    replicas: { label: "Replicas" },
    concurrency: { label: "Concurrency per replica" },
    pool_size: { label: "DB pool per replica" },
    process_time: { label: "Process time" },
    db_timeout_ms: { label: "DB timeout", unit: "ms" },
    reject_before_start: { label: "Reject before sale start" },
    ...retry("retry", "Retries on DB errors"),
    ...retry("payment_retry", "Payment retries"),
    idempotent: { label: "Idempotent consumer" },
    crash_prob: { label: "Crash probability" },
    restart_ms: { label: "Restart delay", unit: "ms" },
    poison_prob: { label: "Poison message probability" },
  },
  outbox_relay: {
    mode: {
      label: "Relay mode",
      widget: "segmented",
      options: opts({ polling: "Polling", cdc: "CDC" }),
      variantDefaults: {
        polling: { interval_ms: 100, batch: 100 },
        cdc: { lag: { kind: "exponential", mean_ns: 50_000_000 } },
      },
    },
    "mode.interval_ms": { label: "Poll interval", unit: "ms" },
    "mode.batch": { label: "Poll batch size" },
    "mode.lag": { label: "CDC lag" },
    crash_prob: { label: "Crash probability" },
    restart_ms: { label: "Restart delay", unit: "ms" },
  },
  reconciler: {
    interval_ms: { label: "Sweep interval", unit: "ms" },
    repair_stock: { label: "Repair stock drift" },
    repair_payments: { label: "Repair pending payments" },
    settle_after_ms: { label: "Settle threshold", unit: "ms" },
  },
  order_saga: {
    // jitter backoffs are rejected by validation: Temporal's retry policy has none
    ...retry("retry", "Payment retries"),
    slots: {
      label: "Activity slots",
      help: "Temporal MaxConcurrentActivityExecutionSize: Pay attempts that run at once. The rest wait in the task queue. Leave empty for unlimited.",
    },
  },
  reservation_expiry: {
    interval_ms: { label: "Sweep interval", unit: "ms" },
    batch: { label: "Batch size" },
  },
  load_balancer: {
    tech: {
      label: "Real software",
      widget: "select",
      options: opts({
        nginx: "nginx / OpenResty",
        haproxy: "HAProxy",
        envoy: "Envoy",
        traefik: "Traefik",
        apisix: "APISIX",
      }),
    },
    max_conn_per_backend: { label: "Max in-flight per backend" },
    algorithm: {
      label: "Algorithm",
      widget: "segmented",
      options: opts({
        round_robin: "Round robin",
        least_conn: "Least-conn",
        p2c: "Power of two",
        ewma: "EWMA latency",
        peak_ewma: "Peak EWMA (model only)",
        ring_hash: "Ring hash",
      }),
    },
  },
  checkout: {
    replicas: { label: "Replicas" },
    threads_per_replica: { label: "Threads per replica" },
    pool_size: { label: "DB pool per replica" },
    app_time: { label: "App time" },
    idempotency: {
      label: "Idempotency keys",
      help: "Repeats with the same key get the first result.",
    },
    per_user_limit_check: {
      label: "Per-user limit check",
      widget: "segmented",
      options: opts({
        none: "None",
        naive: "Naive",
        unique_constraint: "Unique constraint",
        locking_read: "Locking read",
      }),
    },
    stock_check: {
      label: "Stock pre-check",
      widget: "segmented",
      options: opts({ none: "None", primary: "Primary", replica: "Replica" }),
    },
    gc_pause: {
      label: "GC pauses",
      widget: "segmented",
      options: opts({ none: "None", pauses: "Enabled" }),
      variantDefaults: {
        pauses: { prob: 0.01, duration: { kind: "constant", ns: 300_000_000 } },
      },
    },
    "gc_pause.prob": { label: "Pause probability" },
    "gc_pause.duration": { label: "Pause duration" },
    db_timeout_ms: { label: "DB timeout", unit: "ms" },
    reject_before_start: { label: "Reject before sale start" },
    ...retry("retry", "Retries on DB errors"),
    ...retry("payment_retry", "Payment retries"),
  },
  payment: {
    latency: { label: "Latency" },
    fail_prob: { label: "Failure probability", help: "From 0 to 1." },
    error_prob: { label: "HTTP 500 error probability" },
    unknown_outcome_prob: { label: "Timeout / unknown probability" },
    rate_limit_per_s: { label: "Rate limit (req/s)" },
    capture: {
      label: "Capture mode",
      widget: "segmented",
      options: opts({ immediate: "Immediate", delayed: "Delayed" }),
      variantDefaults: { delayed: { after_ms: 500, auto_void_ms: 5000 } },
    },
    "capture.after_ms": { label: "Capture delay", unit: "ms" },
    "capture.auto_void_ms": { label: "Auto-void deadline", unit: "ms" },
    pending: {
      label: "Pending settlements",
      widget: "segmented",
      options: opts({ off: "Off", on: "On" }),
      variantDefaults: {
        on: {
          prob: 0.5,
          settle: { kind: "constant", ns: 200_000_000 },
          settle_fail_prob: 0,
          status_check: { first_after_ms: 100, interval_ms: 100, max_checks: 5 },
        },
      },
    },
    "pending.prob": { label: "Pending probability" },
    "pending.settle": { label: "Settle latency" },
    "pending.settle_fail_prob": { label: "Settle failure probability" },
    "pending.status_check": { label: "Status polling" },
    "pending.status_check.first_after_ms": { label: "First poll delay", unit: "ms" },
    "pending.status_check.interval_ms": { label: "Poll interval", unit: "ms" },
    "pending.status_check.max_checks": { label: "Max status checks" },
    webhooks: {
      label: "Webhooks",
      widget: "segmented",
      options: opts({ off: "Off", on: "On" }),
      variantDefaults: {
        on: {
          delay: { kind: "constant", ns: 50_000_000 },
          duplicate_prob: 0.25,
          late_auth_prob: 0,
          late_auth_delay: { kind: "constant", ns: 100_000_000 },
        },
      },
    },
    "webhooks.delay": { label: "Webhook delay" },
    "webhooks.duplicate_prob": { label: "Duplicate webhook probability" },
    "webhooks.late_auth_prob": { label: "Late auth probability" },
    "webhooks.late_auth_delay": { label: "Late auth delay" },
    timeout_ms: { label: "Timeout", unit: "ms" },
  },
  cluster: {
    nodes: { label: "Initial nodes" },
    node_cpu_millis: { label: "CPU per node (m)" },
    node_memory_mib: { label: "Memory per node (MiB)" },
    node_autoscaler: {
      label: "Node autoscaler",
      widget: "segmented",
      options: opts({
        none: "None",
        karpenter: "Karpenter",
        cluster_autoscaler: "Cluster Autoscaler",
      }),
      variantDefaults: {
        karpenter: {
          max_nodes: 10,
          provision_time: { kind: "uniform", min_ns: 45_000_000_000, max_ns: 90_000_000_000 },
        },
        cluster_autoscaler: {
          max_nodes: 10,
          provision_time: { kind: "uniform", min_ns: 180_000_000_000, max_ns: 300_000_000_000 },
        },
      },
    },
    "node_autoscaler.max_nodes": { label: "Max nodes" },
    "node_autoscaler.provision_time": { label: "Provision time" },
  },
  deployment: {
    cpu_request_millis: { label: "CPU request (m)" },
    cpu_limit_millis: { label: "CPU limit (m)" },
    memory_request_mib: { label: "Memory request (MiB)" },
    startup: { label: "Pod startup" },
    "startup.scheduling": { label: "Scheduling latency" },
    "startup.image_pull": { label: "Image pull latency" },
    "startup.app_init": { label: "App init latency" },
    termination: { label: "Pod termination" },
    "termination.pre_stop_ms": { label: "preStop hook drain", unit: "ms" },
    "termination.grace_ms": { label: "Termination grace period", unit: "ms" },
    "termination.endpoint_lag_ms": {
      label: "Endpoint removal lag",
      unit: "ms",
      help: "Illustrative delay before Service endpoints stop targeting a terminating pod.",
    },
    rollout: {
      label: "Rollout",
      widget: "segmented",
      options: opts({
        none: "None",
        rolling_update: "Rolling update",
        canary: "Canary (Argo Rollouts)",
        blue_green: "Blue-green (Argo Rollouts)",
      }),
      variantDefaults: {
        rolling_update: {
          at_ms: 30_000,
          max_surge_pct: 25,
          max_unavailable_pct: 25,
          set_replicas: null,
        },
        canary: {
          at_ms: 30_000,
          steps: [
            { kind: "set_weight", weight_pct: 20 },
            { kind: "pause", duration_ms: 30_000 },
            { kind: "set_weight", weight_pct: 50 },
            { kind: "pause", duration_ms: 30_000 },
          ],
          error_rate: 0,
          abort_at_ms: null,
        },
        blue_green: {
          at_ms: 30_000,
          auto_promotion_ms: 30_000,
          error_rate: 0,
          abort_at_ms: null,
        },
      },
    },
    "rollout.at_ms": { label: "Trigger time", unit: "ms" },
    "rollout.max_surge_pct": { label: "Max surge (%)" },
    "rollout.max_unavailable_pct": { label: "Max unavailable (%)" },
    "rollout.set_replicas": { label: "Target replicas override" },
    "rollout.steps": {
      label: "Canary steps",
      help: "In order: set_weight (share of traffic the new version serves) and pause (duration_ms, or none to wait for a manual promotion). When the last step finishes the new version takes all traffic. While a weight is held, the new version runs extra pods (weight x stable replicas, rounded up) on top of the stable ones.",
    },
    "rollout.error_rate": {
      label: "New version error rate",
      help: "Share of the new version's requests that fail. 0 is a healthy release; above 0 is a bad one.",
    },
    "rollout.abort_at_ms": {
      label: "Abort time",
      unit: "ms",
      help: "Rolls back (the new version serves nothing) from this time on. Leave empty to never abort.",
    },
    "rollout.auto_promotion_ms": {
      label: "Auto-promotion delay",
      unit: "ms",
      help: "The green preview runs a full second set of pods from the trigger but takes no traffic until this long after it, then takes all of it. Leave empty for a manual promotion that never comes.",
    },
  },
  autoscaler: {
    min_replicas: { label: "Min replicas" },
    max_replicas: { label: "Max replicas" },
    metric: {
      label: "Metric",
      widget: "segmented",
      options: opts({ cpu: "CPU", queue_lag: "Queue lag (KEDA)" }),
      variantDefaults: {
        cpu: { target_pct: 70, source: "resource" },
        queue_lag: {
          lag_threshold: 10,
          activation_lag_threshold: 0,
          allow_idle_consumers: false,
          polling_interval_ms: 30_000,
          cooldown_ms: 300_000,
        },
      },
    },
    "metric.target_pct": { label: "Target CPU (%)" },
    "metric.source": {
      label: "CPU denominator",
      widget: "segmented",
      options: opts({ resource: "Resource", container_resource: "ContainerResource" }),
    },
    "metric.lag_threshold": { label: "Lag threshold per pod" },
    "metric.activation_lag_threshold": { label: "Activation lag threshold" },
    "metric.allow_idle_consumers": { label: "Allow replicas > partitions" },
    "metric.polling_interval_ms": { label: "Polling interval", unit: "ms" },
    "metric.cooldown_ms": { label: "Cooldown period", unit: "ms" },
    scale_down_window_ms: { label: "Scale-down stabilisation", unit: "ms" },
  },
  health_probes: {
    ...probeHints("liveness", "Liveness probe"),
    ...probeHints("readiness", "Readiness probe"),
    ...probeHints("startup", "Startup probe"),
  },
  gateway: {
    tech: {
      label: "Real software",
      widget: "select",
      options: opts({ envoy_gateway: "Envoy Gateway", traefik: "Traefik" }),
    },
    timeout_ms: { label: "Request timeout", unit: "ms", help: "Envoy default gateway timeout." },
    ...hopRetryHints("retry"),
  },
  service_mesh: {
    ...hopRetryHints("retry"),
    retry_budget_pct: {
      label: "Retry budget (%)",
      help: "Envoy default retry budget limiting amplification.",
    },
    outlier: { label: "Outlier ejection" },
    "outlier.enabled": { label: "Enabled" },
    "outlier.consecutive_5xx": { label: "Consecutive 5xx" },
    "outlier.base_ejection_ms": { label: "Base ejection duration", unit: "ms" },
    "outlier.max_ejection_pct": { label: "Max ejected pods (%)" },
    sidecar: { label: "Envoy sidecar", help: "Envoy default sidecar limits and CPU cost." },
    "sidecar.max_concurrency": { label: "Max concurrency" },
    "sidecar.max_pending": { label: "Max pending queue" },
    "sidecar.cpu_request_millis": { label: "Sidecar CPU request (m)" },
    "sidecar.cpu_limit_millis": { label: "Sidecar CPU limit (m)" },
    "sidecar.cpu_per_request": { label: "Sidecar CPU per request" },
  },
  chaos: {
    target: {
      label: "Target role",
      widget: "segmented",
      options: opts({
        checkout: "Checkout",
        stock_store: "Stock store",
        payment_provider: "Payment provider",
      }),
    },
    at_ms: { label: "Start time", unit: "ms" },
    fault: {
      label: "Fault",
      widget: "select",
      options: opts({
        pod_kill: "Pod kill",
        latency: "Latency",
        loss: "Packet loss",
        reset: "TCP reset",
        partition: "Partition",
      }),
      variantDefaults: {
        pod_kill: { count: 1 },
        latency: { duration_ms: 10_000, add: { kind: "constant", ns: 500_000_000 } },
        loss: { duration_ms: 10_000, prob: 0.5 },
        reset: { duration_ms: 10_000, prob: 0.5 },
        partition: { duration_ms: 10_000 },
      },
    },
    "fault.count": { label: "Pods to kill" },
    "fault.duration_ms": { label: "Duration", unit: "ms" },
    "fault.add": { label: "Added latency" },
    "fault.prob": { label: "Probability" },
  },
  bots: {},
  cdn: {
    tech: {
      label: "Real software",
      widget: "select",
      options: opts({ varnish: "Varnish", nginx_cache: "nginx proxy_cache" }),
    },
    edge_time: { label: "Edge latency" },
    ttl_ms: { label: "Cache TTL", unit: "ms" },
    stale_ms: { label: "Stale grace window", unit: "ms" },
    swr: {
      label: "Stale-while-revalidate",
      widget: "segmented",
      options: opts({ none: "None", naive: "Naive", async: "Async" }),
    },
    collapsing: { label: "Request collapsing" },
    cacheable: { label: "Cacheable" },
    hit_for_miss: { label: "Hit for miss" },
    origin_time: { label: "Origin latency" },
    origin_concurrency: { label: "Origin concurrency" },
  },
  bot_filter: {
    tech: {
      label: "Real software",
      widget: "select",
      options: opts({ crowdsec: "CrowdSec", modsecurity: "ModSecurity + CRS" }),
    },
    inspect_time: { label: "Inspect latency" },
    detect_prob: { label: "Bot detect probability" },
    false_positive_prob: { label: "False-positive probability" },
    action: {
      label: "Flagged action",
      widget: "segmented",
      options: opts({ deny: "Deny", challenge: "Challenge", tarpit: "Tarpit" }),
      variantDefaults: {
        deny: {},
        challenge: { abandon_prob: 0.3, solve_time: { kind: "constant", ns: 3_000_000_000 } },
        tarpit: { delay_ms: 500 },
      },
    },
    "action.abandon_prob": { label: "Abandon probability" },
    "action.solve_time": { label: "Solve time" },
    "action.delay_ms": { label: "Tarpit delay", unit: "ms" },
  },
  rate_limiter: {
    tech: {
      label: "Real software",
      widget: "select",
      options: opts({ nginx_envoy: "nginx + Envoy", apisix: "APISIX", haproxy: "HAProxy" }),
    },
    algorithm: {
      label: "Algorithm",
      widget: "select",
      options: opts({
        token_bucket: "Token bucket",
        leaky_bucket: "Leaky bucket",
        fixed_window: "Fixed window",
        sliding_window: "Sliding window",
      }),
    },
    rate_per_s: { label: "Rate (req/s)" },
    burst: { label: "Burst" },
    window_ms: { label: "Window", unit: "ms" },
    scope: {
      label: "Scope",
      widget: "segmented",
      options: opts({ global: "Global", per_instance: "Per instance", per_client: "Per client" }),
      variantDefaults: {
        global: {},
        per_instance: { instances: 4 },
        per_client: {},
      },
    },
    "scope.instances": { label: "Instances" },
    on_backend_down: {
      label: "On backend down",
      widget: "segmented",
      options: opts({ fail_open: "Fail open", fail_closed: "Fail closed" }),
    },
    backend_rtt: { label: "Backend RTT" },
    retry_after_ms: { label: "Retry-After header", unit: "ms" },
  },
  waiting_room: {
    mode: {
      label: "Mode",
      widget: "select",
      options: opts({
        fifo: "FIFO",
        random: "Random polling",
        fair_timestamp: "Fair timestamp",
        shuffled_prequeue: "Shuffled pre-queue",
      }),
    },
    outflow_per_s: { label: "Outflow rate (users/s)" },
    max_active: { label: "Max active sessions" },
    session_ms: { label: "Session TTL", unit: "ms" },
    poll_ms: { label: "Poll interval", unit: "ms" },
    datacenters: { label: "Datacenters" },
    sync_ms: { label: "State sync interval", unit: "ms" },
    verify_at_checkout: { label: "Verify at checkout" },
  },
  lottery: {
    entry_window_ms: {
      label: "Entry window",
      unit: "ms",
      help: "The draw runs when this closes; keep it well before the run ends or no one can buy.",
    },
    tokens: { label: "Invite tokens" },
    dedupe: { label: "Deduplicate entries" },
    token_ttl_ms: { label: "Token TTL", unit: "ms" },
    notify: { label: "Notify delay" },
    verify_at_checkout: { label: "Verify at checkout" },
  },
};

export const SCENARIO_HINTS: Record<string, FieldHint> = {
  "buyers.count": { label: "Buyers" },
  "buyers.arrival": {
    label: "Arrival pattern",
    widget: "segmented",
    options: opts({ spike: "Spike", uniform: "Uniform", waves: "Waves" }),
    variantDefaults: {
      spike: { window_ms: 2000 },
      uniform: { window_ms: 10000 },
      waves: { count: 3, window_ms: 1000, gap_ms: 2000 },
    },
  },
  "buyers.arrival.window_ms": { label: "Window", unit: "ms" },
  "buyers.arrival.count": { label: "Waves" },
  "buyers.arrival.gap_ms": { label: "Gap", unit: "ms" },
  "buyers.double_click_prob": { label: "Double-click probability" },
  "buyers.double_click_delay": { label: "Double-click delay" },
  "buyers.think_time": { label: "Think time" },
  "buyers.timeout_ms": {
    label: "Client timeout",
    unit: "ms",
    help: "How long a buyer waits for a reply before giving up, then retrying if Client retries allow.",
  },
  ...retry("buyers.retry", "Client retries"),
  "buyers.refresh": { label: "Auto-refresh" },
  "buyers.refresh.after_ms": { label: "Refresh after", unit: "ms" },
  "buyers.refresh.max": { label: "Max refreshes" },
  "buyers.patience_ms": { label: "Patience deadline", unit: "ms" },
  sale: { label: "Sale start window" },
  "sale.start_ms": { label: "Sale start", unit: "ms" },
  "sale.clock_skew_max_ms": { label: "Max clock skew", unit: "ms" },
  bots: { label: "Bots" },
  "bots.count": { label: "Bots" },
  "bots.accounts_per_bot": { label: "Accounts per bot" },
  "bots.arrival": {
    label: "Bot arrival",
    widget: "segmented",
    options: opts({ spike: "Spike", uniform: "Uniform", waves: "Waves" }),
    variantDefaults: {
      spike: { window_ms: 1000 },
      uniform: { window_ms: 10000 },
      waves: { count: 3, window_ms: 1000, gap_ms: 2000 },
    },
  },
  "bots.arrival.window_ms": { label: "Window", unit: "ms" },
  "bots.arrival.count": { label: "Waves" },
  "bots.arrival.gap_ms": { label: "Gap", unit: "ms" },
  "bots.attempts_per_account": { label: "Attempts per account" },
  "bots.gap": { label: "Gap between attempts" },
  "bots.solve_prob": { label: "CAPTCHA solve probability" },
  "bots.adapt": { label: "Adapt to filtering" },
  "skus.0.id": { label: "SKU", hidden: true },
  "skus.0.stock": { label: "Stock" },
  "skus.0.per_user_limit": { label: "Per-user limit" },
  payment_window_ms: { label: "Payment window", unit: "ms" },
  faults: { label: "Faults", hidden: true },
  "faults.0.at_ms": { label: "Fault time", unit: "ms" },
  "faults.0.target": {
    label: "Target role",
    widget: "select",
    options: opts(ROLE_LABEL),
  },
};

export const RUN_HINTS = {
  duration_ms: {
    label: "Run length",
    unit: "ms",
    help: "Virtual time the engine simulates.",
  },
} as const satisfies Record<string, FieldHint>;
