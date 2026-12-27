import { expect, test } from "vitest";
import { parseSummary, presetRequest, SCENARIO_SETUP, SCENARIOS } from "../src";
import { loadEngine, runToEnd } from "./wasm";

test("flow summary validates against the summary schema", () => {
  const request = presetRequest("01-naive-rmw");
  if (!request) throw new Error("missing naive preset");
  const { summary } = runToEnd(loadEngine(), { ...request, engine: "flow", duration_ms: 10_000 });
  const parsed = parseSummary(summary.sim_summary);

  expect(parsed?.checks.length).toBeGreaterThan(0);
  expect(parsed?.checks.every((check) => check.estimate === true)).toBe(true);
});

test("exact rejects a giant scenario with the flow hint", () => {
  const scenario = "double11-peak";
  const request = presetRequest(
    "04-conditional-update",
    SCENARIOS[scenario],
    SCENARIO_SETUP[scenario],
  );
  if (!request) throw new Error("missing giant preset");
  const engine = loadEngine();

  expect(() => runToEnd(engine, { ...request, engine: "exact" })).toThrow(/use the flow engine/);
});
