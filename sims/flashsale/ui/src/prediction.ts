import type { CheckId } from "@failcraft/schema-ts";
import { fmtCount } from "./format";
import { CHECK_LABEL } from "./results";

export const METRIC_LABEL: Record<string, string> = {
  orders_confirmed: "Confirmed orders",
  sell_out_s: "Sold out at",
  ok: "OK replies",
  sold_out: "Sold-out replies",
  limit_exceeded: "Limit-exceeded replies",
  payment_failed: "Payment-failed replies",
  client_failures: "Client errors and timeouts",
  latency_p50_ms: "Latency p50",
  latency_p99_ms: "Latency p99",
  retries_checkout: "Checkout retries",
  errors_40001: "Serialization failures (40001)",
  errors_timeout: "Database timeouts",
  peak_queue_depth: "Peak checkout queue",
  peak_db_connections: "Peak DB connections",
};

export function metricLabel(metric: string): string {
  if (metric.startsWith("check:")) {
    const id = metric.slice("check:".length) as CheckId;
    if (Object.hasOwn(CHECK_LABEL, id)) return `${CHECK_LABEL[id]} (check value)`;
  }
  return Object.hasOwn(METRIC_LABEL, metric) ? METRIC_LABEL[metric] : metric;
}

export function fmtMetricValue(metric: string, v: number): string {
  if (metric.startsWith("check:")) return v.toLocaleString("en-US", { maximumFractionDigits: 3 });
  if (metric.endsWith("_ms")) return `${v.toFixed(1)} ms`;
  if (metric === "sell_out_s") return `${v.toFixed(2)} s`;
  return fmtCount(v);
}

export function fmtAccuracy(accuracy: number): string {
  return `${(accuracy * 100).toFixed(1)}%`;
}
