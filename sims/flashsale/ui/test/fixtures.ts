import type { FlashSaleParams } from "@failcraft/schema-ts";

// PRESET_SHAPE from schema/src/flashsale/mod.rs tests (P2a accepts this shape).
const SAMPLE = {
  design: {
    boxes: [
      { id: "buyers", kind: "buyers" },
      { id: "lb", kind: "load_balancer", algorithm: "round_robin" },
      {
        id: "checkout",
        kind: "checkout",
        replicas: 2,
        threads_per_replica: 8,
        pool_size: 10,
        app_time: { kind: "constant", ns: 2000000 },
        idempotency: true,
        per_user_limit_check: "unique_constraint",
        db_timeout_ms: 5000,
        retry: {
          max_attempts: 3,
          backoff: { kind: "exponential", base_ms: 50, cap_ms: 500 },
        },
      },
      {
        id: "pg",
        kind: "postgres",
        isolation: "read_committed",
        max_connections: 100,
        cpu_cores: 4,
        stmt_time: { kind: "constant", ns: 300000 },
        commit_time: { kind: "constant", ns: 1000000 },
        strategy: { kind: "optimistic", max_retries: 5 },
      },
      {
        id: "pay",
        kind: "payment",
        latency: { kind: "constant", ns: 1000000 },
        fail_prob: 0.02,
        timeout_ms: 2000,
      },
    ],
    links: [
      { from: "buyers", to: "lb", role: "http" },
      { from: "lb", to: "checkout", role: "http" },
      { from: "checkout", to: "pg", role: "stock_store" },
      { from: "checkout", to: "pay", role: "payment_provider" },
    ],
  },
  scenario: {
    skus: [{ id: "sku-0", stock: 500, per_user_limit: 1 }],
    buyers: {
      count: 2000,
      arrival: { kind: "spike", window_ms: 2000 },
      double_click_prob: 0.05,
      double_click_delay: { kind: "uniform", min_ns: 50000000, max_ns: 300000000 },
      think_time: { kind: "constant", ns: 0 },
      retry: {
        max_attempts: 3,
        backoff: { kind: "full_jitter", base_ms: 200, cap_ms: 2000 },
      },
      timeout_ms: 10000,
    },
    payment_window_ms: 900000,
  },
} as const;

/** A fresh copy of the design and scenario in P2a's PRESET_SHAPE. */
export function sampleParams(): FlashSaleParams {
  return structuredClone(SAMPLE) as unknown as FlashSaleParams;
}
