import { expectTypeOf, test } from "vitest";
import type { FlashSaleParams, FlashSaleSummary, RunRequest, RunUpdate } from "../src/index";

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
