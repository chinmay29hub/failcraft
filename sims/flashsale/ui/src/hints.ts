import { STRATEGY_LABEL } from "./capabilities";
import type { BoxKind } from "./catalogue";

export interface FieldHint {
  label: string;
  help?: string;
  widget?: "radio-cards" | "segmented" | "select";
  unit?: "ms";
  /** Enum values and union kinds. */
  options?: Record<string, { label: string; help?: string }>;
  /** What picking a union variant writes besides `kind`. */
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
    }),
    variantDefaults: {
      fixed: { ms: 100 },
      exponential: { base_ms: 50, cap_ms: 2000 },
      full_jitter: { base_ms: 50, cap_ms: 2000 },
    },
  },
  [`${prefix}.backoff.ms`]: { label: "Delay" },
  [`${prefix}.backoff.base_ms`]: { label: "Base delay" },
  [`${prefix}.backoff.cap_ms`]: { label: "Max delay" },
});

export const BOX_HINTS: Record<BoxKind, Record<string, FieldHint>> = {
  buyers: {},
  postgres: {
    strategy: {
      label: "Inventory strategy",
      help: "How checkout takes one unit of stock.",
      widget: "radio-cards",
      options: Object.fromEntries(
        Object.entries(STRATEGY_LABEL).map(([k, label]) => [k, { label, help: STRATEGY_HELP[k] }]),
      ),
      variantDefaults: { optimistic: { max_retries: 3 } },
    },
    "strategy.max_retries": { label: "Max retries" },
    isolation: {
      label: "Isolation level",
      widget: "segmented",
      options: opts({
        read_committed: "Read committed",
        repeatable_read: "Repeatable",
        serializable: "Serializable",
      }),
    },
    max_connections: {
      label: "max_connections",
      help: "Connections above this fail with too_many_clients.",
    },
    cpu_cores: { label: "CPU cores" },
    stmt_time: { label: "Statement time" },
    commit_time: { label: "Commit time" },
  },
  load_balancer: {
    algorithm: {
      label: "Algorithm",
      widget: "segmented",
      options: opts({ round_robin: "Round robin", least_conn: "Least-conn", p2c: "Power of two" }),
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
      options: opts({ none: "None", naive: "Naive", unique_constraint: "Unique constraint" }),
    },
    db_timeout_ms: { label: "DB timeout" },
    ...retry("retry", "Retries on DB errors"),
  },
  payment: {
    latency: { label: "Latency" },
    fail_prob: { label: "Failure probability", help: "From 0 to 1." },
    timeout_ms: { label: "Timeout" },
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
  "buyers.arrival.window_ms": { label: "Window" },
  "buyers.arrival.count": { label: "Waves" },
  "buyers.arrival.gap_ms": { label: "Gap" },
  "buyers.double_click_prob": { label: "Double-click probability" },
  "buyers.double_click_delay": { label: "Double-click delay" },
  "buyers.think_time": { label: "Think time" },
  "buyers.timeout_ms": {
    label: "Client timeout",
    help: "How long a buyer waits for a reply before giving up, then retrying if Client retries allow.",
  },
  ...retry("buyers.retry", "Client retries"),
  "skus.0.id": { label: "SKU", hidden: true },
  "skus.0.stock": { label: "Stock" },
  "skus.0.per_user_limit": { label: "Per-user limit" },
  payment_window_ms: { label: "Payment window" },
};

export const RUN_HINTS = {
  duration_ms: {
    label: "Run length",
    unit: "ms",
    help: "Virtual time the engine simulates.",
  },
} as const satisfies Record<string, FieldHint>;
