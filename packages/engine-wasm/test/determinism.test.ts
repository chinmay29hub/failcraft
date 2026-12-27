import { readdirSync, readFileSync } from "node:fs";
import { beforeAll, describe, expect, test } from "vitest";
import { engine_info, initSync, Runner, take_last_panic } from "../pkg/failcraft_engine_wasm.js";

interface GoldenCase {
  name: string;
  request: Record<string, unknown>;
  result_hash: string;
  output_hash: string;
  events_processed: number;
  engine_version: string;
}
interface Summary {
  result_hash: string;
  output_hash: string;
  events_processed: number;
}

// Every case of every golden file.
const goldenDir = new URL("../../../testdata/goldens/", import.meta.url);
const goldens: GoldenCase[] = readdirSync(goldenDir)
  .filter((f) => f.endsWith(".json"))
  .sort()
  .flatMap((f) =>
    (JSON.parse(readFileSync(new URL(f, goldenDir), "utf8")) as { cases: GoldenCase[] }).cases.map(
      (c) => ({ ...c, name: `${f}: ${c.name}` }),
    ),
  );

const toyCase = (() => {
  const c = goldens.find((g) => g.request.sim === "toy.single-queue");
  if (!c) throw new Error("no toy.single-queue golden case");
  return c;
})();

function run(request: unknown): Summary {
  const r = new Runner(JSON.stringify(request));
  let summary: Summary | undefined;
  try {
    while (!r.is_done()) {
      const updates = JSON.parse(r.step(100_000)) as { type: string; summary?: Summary }[];
      for (const u of updates) if (u.type === "done") summary = u.summary;
    }
  } finally {
    r.free();
  }
  if (!summary) throw new Error("run finished without a done update");
  return summary;
}

beforeAll(() => {
  initSync({
    module: readFileSync(new URL("../pkg/failcraft_engine_wasm_bg.wasm", import.meta.url)),
  });
});

describe("wasm matches native goldens", () => {
  for (const c of goldens) {
    // The full Flow lottery exercises the draw and all notice probes for SNKRS mini.
    const options =
      c.name === "flashsale-flow.json: flow-preset-10-lottery-seed42" ? { timeout: 60_000 } : {};
    test(c.name, options, () => {
      const s = run(c.request);
      expect(s.result_hash).toBe(c.result_hash);
      expect(s.output_hash).toBe(c.output_hash);
      expect(s.events_processed).toBe(c.events_processed);
    });
  }

  test("same case twice in one process gives the same hashes", () => {
    const c = toyCase;
    const [a, b] = [run(c.request), run(c.request)];
    expect([a.result_hash, a.output_hash]).toEqual([b.result_hash, b.output_hash]);
  });

  test("same async/store golden twice in one process gives the same hashes", () => {
    const c = goldens.find((g) => g.name.startsWith("flashsale-stores-async.json:"));
    if (!c) throw new Error("no flashsale-stores-async golden case");
    const [a, b] = [run(c.request), run(c.request)];
    expect([a.result_hash, a.output_hash]).toEqual([b.result_hash, b.output_hash]);
  });
});

describe("errors", () => {
  const valid = toyCase.request;

  test("unknown sim throws a clear error", () => {
    expect(() => new Runner(JSON.stringify({ ...valid, sim: "nope" }))).toThrow(
      /unknown sim: nope/,
    );
  });

  test("bad json throws and the instance stays usable", () => {
    expect(() => new Runner("{not json")).toThrow(/invalid request/);
    expect(run(valid).result_hash).toBe(toyCase.result_hash);
  });

  test("invalid params throw instead of trapping", () => {
    const bad = { ...valid, params: { arrival_rate_per_s: -1, service_rate_per_s: 0 } };
    expect(() => new Runner(JSON.stringify(bad))).toThrow(Error);
    expect(run(valid).result_hash).toBe(toyCase.result_hash);
  });

  test("unknown request fields are rejected by name", () => {
    expect(() => new Runner(JSON.stringify({ ...valid, durationMs: 5 }))).toThrow(
      /unknown field `durationMs`/,
    );
  });
});

test("engine_info lists the toy sim and versions", () => {
  const info = JSON.parse(engine_info());
  expect(info.sims).toContain("toy.single-queue");
  expect(info.schema_version).toBe(1);
  expect(info.protocol_version).toBe(1);
  expect(info.engine_version).toBe(toyCase.engine_version);
});

test("no panic recorded on the happy path", () => {
  expect(take_last_panic()).toBeUndefined();
});

test("engine_info lists flashsale", () => {
  expect(JSON.parse(engine_info()).sims).toContain("flashsale");
});

test("invalid flashsale design throws and the instance stays usable", () => {
  const flash = goldens.find((c) => c.request.sim === "flashsale");
  if (!flash) throw new Error("no flashsale golden case");
  const bad = structuredClone(flash.request) as {
    params: { design: { boxes: Record<string, unknown>[] } };
  };
  bad.params.design.boxes[3].strategy = { kind: "no_such_strategy" };
  expect(() => new Runner(JSON.stringify(bad))).toThrow(/invalid params/);
  expect(run(flash.request).result_hash).toBe(flash.result_hash);
});

test("invalid queue broker prefetch throws and the instance stays usable", () => {
  const p08 = goldens.find(
    (c) => c.name === "flashsale-stores-async.json: preset-08-redis-queue-seed42",
  );
  if (!p08) throw new Error("no p08 golden case");
  const bad = structuredClone(p08.request) as {
    params: { design: { boxes: Record<string, unknown>[] } };
  };
  (bad.params.design.boxes[6].broker as { prefetch: number }).prefetch = 0;
  expect(() => new Runner(JSON.stringify(bad))).toThrow(/orders: broker\.prefetch must be > 0/);
  expect(run(p08.request).result_hash).toBe(p08.result_hash);
});
