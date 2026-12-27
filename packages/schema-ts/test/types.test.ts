import { expect, expectTypeOf, test } from "vitest";
import type {
  Environment,
  Fault,
  FlashSaleParams,
  FlashSaleSummary,
  K8sSummary,
  KubeEnvironment,
  LedgerSummary,
  Role,
  RoomMode,
  RunRequest,
  RunUpdate,
  Scenario,
} from "../src/index";

test("seed is a string and updates are a tagged union", () => {
  const r: RunRequest = {
    schema_version: 1,
    sim: "toy.single-queue",
    engine: "exact",
    seed: "000000000000002a",
    duration_ms: 10,
    params: {},
    options: { bucket_ms: 100, max_events: 1 },
  };
  expectTypeOf(r.seed).toEqualTypeOf<string>();
  const u: RunUpdate = { type: "progress", now_ns: 1, events_processed: 1 };
  if (u.type === "progress") expectTypeOf(u.now_ns).toEqualTypeOf<number>();
});

test("flashsale params and summary types", () => {
  const strategy: FlashSaleParams["design"]["boxes"][number] = {
    id: "pg",
    kind: "postgres",
    isolation: "repeatable_read",
    max_connections: 100,
    cpu_cores: 4,
    stmt_time: { kind: "constant", ns: 1 },
    commit_time: { kind: "constant", ns: 1 },
    strategy: { kind: "optimistic", max_retries: 3 },
  };
  expectTypeOf(strategy.id).toEqualTypeOf<string>();
  expectTypeOf<FlashSaleSummary["checks"][number]["status"]>().toEqualTypeOf<
    "pass" | "fail" | "warn"
  >();
  expectTypeOf<FlashSaleSummary["witness_events"][number]["box"]>().toEqualTypeOf<string>();
});

test("p2b, p2d, p6b, and p8 types are exported", () => {
  const kinds: FlashSaleParams["design"]["boxes"][number]["kind"][] = [
    "mysql",
    "distributed_sql",
    "nosql",
    "connection_pooler",
    "cache_kv",
    "queue_stream",
    "worker",
    "outbox_relay",
    "reconciler",
    "reservation_expiry",
    "cluster",
    "deployment",
    "autoscaler",
    "health_probes",
    "gateway",
    "service_mesh",
    "chaos",
  ];
  const roles: Role[] = [
    "order_store",
    "queue_producer",
    "queue_consumer",
    "lock_backend",
    "outbox_source",
    "upstream",
    "manages",
    "scales",
    "probes",
    "sidecar",
  ];
  const f: Fault = { at_ms: 1, target: "stock_store", kind: { kind: "failover" } };
  expectTypeOf<FlashSaleSummary["k8s"]>().toEqualTypeOf<K8sSummary | null | undefined>();
  expectTypeOf<Environment["kubernetes"]>().toEqualTypeOf<KubeEnvironment | null | undefined>();
  expectTypeOf<Environment["own_postgres"]>().toEqualTypeOf<string | null | undefined>();
  expectTypeOf<LedgerSummary["unsettled_payments"]>().toEqualTypeOf<number | undefined>();
  expect([kinds.length, roles.length, f.at_ms]).toEqual([17, 10, 1]);
});

test("flashsale edge and fault types", () => {
  expectTypeOf<Fault["kind"]["kind"]>().toEqualTypeOf<
    "latency" | "down" | "partition" | "pause" | "kill" | "restart" | "failover"
  >();
  expectTypeOf<RoomMode>().toEqualTypeOf<
    "fifo" | "random" | "fair_timestamp" | "shuffled_prequeue"
  >();
  expectTypeOf<NonNullable<Scenario["sale"]>["clock_skew_max_ms"]>().toEqualTypeOf<number>();
});
