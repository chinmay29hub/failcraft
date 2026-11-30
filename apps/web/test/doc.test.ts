// @vitest-environment node
import { describe, expect, test } from "vitest";
import {
  canonical,
  checkName,
  DocError,
  maxDurationMs,
  parseDoc,
  sameInputs,
  toRunRequest,
  type WorkspaceDoc,
} from "@/lib/workspace/doc";

const ok = () => null;
const sampleDoc = (over: Record<string, unknown> = {}): WorkspaceDoc => ({
  v: 1,
  name: "Naive RMW",
  preset: "01-naive-rmw",
  request: {
    schema_version: 1,
    sim: "flashsale",
    engine: "exact",
    seed: "0000000000000001",
    duration_ms: 10_000,
    options: { bucket_ms: 100, max_events: 1_000_000 },
    params: { boxes: [{ id: "a" }], p: 0.5 },
    ...over,
  },
  layout: { a: { x: 1, y: 2 } },
});
// biome-ignore lint/suspicious/noExplicitAny: tests mutate arbitrary nested fields
type Loose = Record<string, any>;
const rejects = (mutate: (d: Loose) => void, re: RegExp, v: (p: unknown) => string | null = ok) => {
  const d = structuredClone(sampleDoc()) as unknown as Loose;
  mutate(d);
  expect(() => parseDoc(d, v)).toThrow(re);
  expect(() => parseDoc(d, v)).toThrow(DocError);
};

describe("doc", () => {
  test("toRunRequest returns an equal but detached copy", () => {
    const d = sampleDoc();
    const r = toRunRequest(d);
    expect(r).toEqual(d.request);
    expect(r).not.toBe(d.request);
    (r.params as { p: number }).p = 9;
    expect((d.request.params as { p: number }).p).toBe(0.5);
  });
  test("canonical sorts keys recursively", () => {
    expect(canonical({ b: 1, a: { d: [{ z: 1, y: 2 }], c: null } })).toBe(
      '{"a":{"c":null,"d":[{"y":2,"z":1}]},"b":1}',
    );
  });
  test("sameInputs ignores key order", () => {
    const a = sampleDoc().request;
    const b = JSON.parse(JSON.stringify(Object.fromEntries(Object.entries(a).reverse())));
    expect(sameInputs(a, b)).toBe(true);
    expect(sameInputs(a, { ...a, seed: "0000000000000002" })).toBe(false);
  });
  test("parseDoc accepts a valid doc unchanged", () => {
    const d = sampleDoc();
    expect(parseDoc(structuredClone(d), ok)).toEqual(d);
    const { preset: _p, ...noPreset } = d;
    expect(parseDoc(noPreset, ok)).toEqual(noPreset);
  });
  test("parseDoc accepts engine flow", () => {
    const d = sampleDoc({ engine: "flow" });
    expect(parseDoc(structuredClone(d), ok).request.engine).toBe("flow");
  });
  test('parseDoc rejects engine "fast"', () => {
    rejects((d) => {
      d.request.engine = "fast";
    }, /request\.engine must be "exact" or "flow"/);
  });
  test("parseDoc rejects unknown fields and never fills defaults", () => {
    rejects((d) => {
      d.foo = 1;
    }, /foo/);
    rejects((d) => {
      d.request.foo = 1;
    }, /foo/);
    rejects((d) => {
      d.request.options = undefined;
    }, /options/);
    rejects((d) => {
      d.request.options = { bucket_ms: 100 };
    }, /max_events/);
  });
  test("parseDoc names the bad field", () => {
    rejects((d) => {
      d.v = 2;
    }, /\bv\b/);
    rejects((d) => {
      d.name = "";
    }, /name/);
    rejects((d) => {
      d.name = "x".repeat(201);
    }, /name/);
    rejects((d) => {
      d.preset = "a/b";
    }, /preset/);
    rejects((d) => {
      d.request.schema_version = 2;
    }, /schema_version/);
    rejects((d) => {
      d.request.sim = 3;
    }, /sim/);
    rejects((d) => {
      d.request.seed = "ABCDEF0123456789";
    }, /seed/);
    rejects((d) => {
      d.request.duration_ms = 0;
    }, /duration_ms/);
    rejects((d) => {
      d.request.duration_ms = 9_007_199_255;
    }, /duration_ms/);
    rejects((d) => {
      d.request.duration_ms = 1.5;
    }, /duration_ms/);
    rejects((d) => {
      d.request.options.bucket_ms = 0;
    }, /bucket_ms/);
    rejects((d) => {
      d.request.options.max_events = 1.5;
    }, /max_events/);
    rejects((d) => {
      d.layout.a = { x: Number.NaN, y: 1 };
    }, /layout/);
    rejects((d) => {
      d.layout.a = { x: 1 };
    }, /layout/);
    rejects((d) => {
      d.layout = null;
    }, /layout/);
  });
  test("parseDoc reports the params validator's message", () => {
    rejects(
      () => {},
      /boxes is required/,
      () => "design: boxes is required",
    );
  });
  test("parseDoc accepts the duration bounds: at most 10,000 buckets", () => {
    expect(parseDoc(sampleDoc({ duration_ms: 1 }), ok).request.duration_ms).toBe(1);
    expect(parseDoc(sampleDoc({ duration_ms: 1_000_000 }), ok).request.duration_ms).toBe(1_000_000);
    const slow = { bucket_ms: 1_000_000_000, max_events: 1 };
    expect(
      parseDoc(sampleDoc({ duration_ms: 9_007_199_254, options: slow }), ok).request.duration_ms,
    ).toBe(9_007_199_254);
    expect(maxDurationMs(100)).toBe(1_000_000);
  });
  test("parseDoc rejects runs that are too large", () => {
    rejects((d) => {
      d.request.duration_ms = 1_000_001;
    }, /duration_ms must be an integer in \[1, 1000000\]/);
    rejects((d) => {
      d.request.options.bucket_ms = 1;
      d.request.duration_ms = 10_001;
    }, /duration_ms/);
    rejects((d) => {
      d.request.options.max_events = 50_000_001;
    }, /max_events/);
  });
  test("parseDoc requires the flashsale sim", () => {
    rejects((d) => {
      d.request.sim = "toy.single-queue";
    }, /sim/);
  });
  test("parseDoc rejects non-objects", () => {
    expect(() => parseDoc(null, ok)).toThrow(DocError);
    expect(() => parseDoc([], ok)).toThrow(DocError);
  });
  test("checkName trims and bounds names", () => {
    expect(checkName("  mine ")).toEqual({ ok: true, name: "mine" });
    expect(checkName("   ")).toEqual({ ok: false, reason: "Name can't be empty." });
    expect(checkName("x".repeat(201))).toEqual({
      ok: false,
      reason: "Name can't be longer than 200 characters.",
    });
    expect(checkName("x".repeat(200))).toEqual({ ok: true, name: "x".repeat(200) });
  });
});
