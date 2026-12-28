import { expect, test } from "vitest";
import {
  boxBranch,
  boxKinds,
  humanError,
  PARAMS_SCHEMA,
  resolve,
  SUMMARY_SCHEMA,
  validateDesignFile,
  validateParams,
  validateRunFile,
} from "../src";
import { sampleParams } from "./fixtures";

test("validateParams accepts the sample params", () =>
  expect(validateParams(sampleParams())).toBeNull());

test("validateParams rejects an unknown field on a box", () => {
  const p = sampleParams();
  (p.design.boxes[2] as Record<string, unknown>).bogus = 1;
  expect(validateParams(p)).not.toBeNull();
});

test('validateParams reports "<location>: <error>"', () => {
  const p = sampleParams();
  (p.scenario as unknown as Record<string, unknown>).payment_window_ms = "x";
  expect(validateParams(p)).toMatch(/^#[^:]*: .+/);
  expect(validateParams(null)).not.toBeNull();
});

test("validateParams rejects a scenario without skus", () => {
  const p = sampleParams();
  p.scenario.skus = [];
  expect(validateParams(p)).toMatch(/^#\/scenario\/skus: /);
});

test("boxKinds lists the kinds in schema order and boxBranch holds their fields", () => {
  expect(boxKinds()).toEqual([
    "buyers",
    "load_balancer",
    "checkout",
    "postgres",
    "payment",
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
    "order_saga",
    "cluster",
    "deployment",
    "autoscaler",
    "health_probes",
    "gateway",
    "service_mesh",
    "chaos",
    "bots",
    "cdn",
    "bot_filter",
    "rate_limiter",
    "waiting_room",
    "lottery",
  ]);
  expect(Object.keys(boxBranch("payment").properties as object)).toContain("fail_prob");
  expect(Object.keys(boxBranch("payment").properties as object)).not.toContain("id");
});

test("resolve follows refs; the generated schema is patched on a copy", () => {
  const defs = PARAMS_SCHEMA.$defs as Record<string, Record<string, unknown>>;
  expect(resolve({ $ref: "#/$defs/BoxSpec" })).toBe(defs.BoxSpec);
  expect(defs.BoxSpec.unevaluatedProperties).toBe(false);
  expect(SUMMARY_SCHEMA.$defs).toBeDefined();
});

test("validateRunFile accepts a valid file and names the first error", () => {
  const file = {
    schema_version: 1,
    mode: "exact",
    request: {
      schema_version: 1,
      sim: "flashsale",
      engine: "exact",
      seed: "000000000000002a",
      duration_ms: 1000,
      options: { bucket_ms: 100, max_events: 1000 },
      params: sampleParams(),
    },
    summary: {
      engine_version: "0.1.0",
      sim: "flashsale",
      seed: "000000000000002a",
      end_time_ns: 0,
      events_processed: 0,
      truncated: false,
      result_hash: "0".repeat(16),
      output_hash: "0".repeat(16),
      sim_summary: null,
    },
    buckets: [],
  };
  expect(validateRunFile(file)).toBeNull();
  expect(validateRunFile({ ...file, mode: "guess" })).toMatch(/^#\/mode: /);
  expect(validateRunFile({ ...file, buckets: [{ start_ns: -1 }] })).toMatch(/^#\/buckets\/0/);
  expect(validateRunFile(null)).not.toBeNull();
});

test("validateDesignFile accepts a valid file and names the first error", () => {
  const file = {
    schema_version: 1,
    name: "n",
    preset: "01-naive",
    request: {
      schema_version: 1,
      sim: "flashsale",
      engine: "exact",
      seed: "000000000000002a",
      duration_ms: 1000,
      params: sampleParams(),
    },
    layout: { a: { x: 1, y: 2 } },
  };
  expect(validateDesignFile(file)).toBeNull();
  expect(validateDesignFile({ ...file, name: 1 })).toMatch(/^#\/name: /);
  expect(validateDesignFile({ ...file, layout: { a: { x: 1 } } })).toMatch(/^#\/layout\/a/);
  expect(validateDesignFile({ ...file, bogus: 1 })).toMatch(/^#\/bogus: /);
  expect(validateDesignFile(null)).not.toBeNull();
});

test("humanError names boxes and drops schema paths", () => {
  const p = { design: { boxes: [{ id: "a" }, { id: "pg" }] } };
  expect(humanError("#/design/boxes/1/stmt_time: False boolean schema.", p)).toBe(
    'box "pg" › stmt time: this setting isn\'t allowed here',
  );
});
