import { expect, test } from "vitest";
import s01 from "../../../../testdata/flashsale/presets/01-naive-rmw.json";
import s02 from "../../../../testdata/flashsale/presets/02-select-for-update.json";
import s03 from "../../../../testdata/flashsale/presets/03-optimistic-retry.json";
import s04 from "../../../../testdata/flashsale/presets/04-conditional-update.json";
import scenarioFile from "../../../../testdata/flashsale/scenarios/alibaba-2012-mini.json";
import {
  applyPatch,
  boxDefaults,
  boxKinds,
  DEFAULT_SCENARIO,
  EXACT_MAX_BUYERS,
  GIANT,
  lede,
  newBox,
  PRESETS,
  presetRequest,
  SCENARIO_SETUP,
  SCENARIOS,
  validateParams,
} from "../src";

const presetFiles = [
  ["01-naive-rmw", s01],
  ["02-select-for-update", s02],
  ["03-optimistic-retry", s03],
  ["04-conditional-update", s04],
] as const;

function canonical(v: unknown): string {
  const sort = (x: unknown): unknown =>
    Array.isArray(x)
      ? x.map(sort)
      : x && typeof x === "object"
        ? Object.fromEntries(
            Object.entries(x)
              .sort(([a], [b]) => (a < b ? -1 : 1))
              .map(([k, y]) => [k, sort(y)]),
          )
        : x;
  return JSON.stringify(sort(v));
}

test("validateParams accepts every preset with the default scenario", () => {
  for (const p of PRESETS) {
    expect(validateParams({ design: p.design, scenario: DEFAULT_SCENARIO }), p.id).toBeNull();
  }
});

test("every box kind's defaults validate", () => {
  for (const k of boxKinds()) {
    const design = { boxes: [newBox(k, new Set())], links: [] };
    expect(validateParams({ design, scenario: DEFAULT_SCENARIO }), k).toBeNull();
  }
});

test("newBox picks the smallest free id", () => {
  expect(newBox("postgres", new Set(["postgres-1"])).id).toBe("postgres-2");
  expect(newBox("load_balancer", new Set()).id).toBe("load-balancer-1");
});

test("boxDefaults come from preset 04 and newBox copies them", () => {
  const { id: _id, kind: _kind, ...checkout } = s04.boxes[2];
  expect(boxDefaults("checkout")).toEqual(checkout);
  expect(boxDefaults("buyers")).toEqual({});
  const a = newBox("checkout", new Set()) as unknown as { retry: { max_attempts: number } };
  a.retry.max_attempts = 99;
  expect(boxDefaults("checkout")).toEqual(checkout);
});

test("presets list four ids in order, with scenarios", () => {
  expect(PRESETS.map((p) => p.id)).toEqual(presetFiles.map(([id]) => id));
  expect(PRESETS.map((p) => p.name)).toEqual([
    "naive-checkout",
    "select-for-update",
    "optimistic-retries",
    "conditional-update",
  ]);
  expect(Object.keys(SCENARIOS)).toEqual([
    "alibaba-2012-mini",
    "double11-peak",
    "double11-2012",
    "double11-waves",
  ]);
  expect(presetRequest("nope")).toBeUndefined();
});

test("presetRequest is byte-identical to the preset files", () => {
  for (const [id, file] of presetFiles) {
    const req = presetRequest(id);
    expect(canonical(req?.params), id).toBe(canonical({ design: file, scenario: scenarioFile }));
    expect(req).toMatchObject({
      schema_version: 1,
      sim: "flashsale",
      engine: "exact",
      seed: "000000000000002a",
      duration_ms: 10_000,
      options: { bucket_ms: 100, max_events: 50_000_000 },
    });
  }
});

test("presetRequest deep-copies", () => {
  const a = presetRequest("01-naive-rmw");
  if (!a) throw new Error("missing preset");
  (a.params as { scenario: { skus: { stock: number }[] } }).scenario.skus[0].stock = 1;
  expect(DEFAULT_SCENARIO.skus[0].stock).toBe(500);
});

test("lede counts buyers and stock, then tells the story", () => {
  expect(lede(DEFAULT_SCENARIO, "01-naive-rmw")).toMatch(
    /^2,000 buyers race for 500 units\. Checkout reads stock/,
  );
  expect(lede(DEFAULT_SCENARIO)).toBe("2,000 buyers race for 500 units.");
});

test("presetRequest picks flow above the exact cap", () => {
  const before = canonical(PRESETS[3].design);
  const req = presetRequest(
    "04-conditional-update",
    SCENARIOS["double11-peak"],
    SCENARIO_SETUP["double11-peak"],
  );
  expect(SCENARIOS["double11-peak"].buyers.count).toBeGreaterThan(EXACT_MAX_BUYERS);
  if (!req) throw new Error("missing preset");
  expect(req.engine).toBe("flow");
  expect(req.duration_ms).toBe(900_000);
  expect(req.options?.bucket_ms).toBe(1000);
  const design = (req.params as { design: { boxes: { replicas: number }[] } }).design;
  expect(design.boxes[2].replicas).toBe(2000);
  expect(canonical(PRESETS[3].design)).toBe(before);
});

test("presetRequest stays exact for the default scenario", () => {
  expect(presetRequest("04-conditional-update")?.engine).toBe("exact");
});

test("applyPatch rejects a missing parent", () => {
  expect(() => applyPatch({ boxes: [{}] }, { "/boxes/9/x": 1 })).toThrow(
    "patch: unknown path /boxes/9/x",
  );
  expect(applyPatch({ a: { b: 1 } }, { "/a/b": 2 })).toEqual({ a: { b: 2 } });
});

test("GIANT lists three cases with known presets and scenarios", () => {
  expect(GIANT).toHaveLength(3);
  for (const g of GIANT) {
    expect(
      PRESETS.map((p) => p.id),
      g.id,
    ).toContain(g.preset);
    expect(Object.keys(SCENARIOS), g.id).toContain(g.scenario);
    expect(SCENARIO_SETUP[g.scenario], g.id).toMatchObject({ duration_ms: g.duration_ms });
    expect(presetRequest(g.preset, SCENARIOS[g.scenario], SCENARIO_SETUP[g.scenario])?.engine).toBe(
      "flow",
    );
  }
});
