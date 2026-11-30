// @vitest-environment node
import { expect, test } from "vitest";
import { type CompareRun, compareWarnings, toCompareRuns } from "@/lib/workspace/compare";
import { params } from "@/lib/workspace/load";
import { presetDoc, runRecord } from "./fixtures";

interface Over {
  seed?: string;
  duration_ms?: number;
  stock?: number;
  engine_version?: string;
}

function run(label: CompareRun["label"], over: Over = {}): CompareRun {
  const doc = presetDoc();
  doc.request.seed = over.seed ?? doc.request.seed;
  doc.request.duration_ms = over.duration_ms ?? doc.request.duration_ms;
  if (over.stock !== undefined) params(doc).scenario.skus[0].stock = over.stock;
  const rec = runRecord({ id: label, doc });
  if (over.engine_version) rec.summary.engine_version = over.engine_version;
  return { ...toCompareRuns([rec, runRecord({ id: "x", createdAt: 2 })])[0], label };
}

test("compareWarnings names differing seeds, scenarios, engines and run lengths", () => {
  const a = run("A");
  const b = run("B", {
    seed: "00000000000000ff",
    duration_ms: 60_000,
    stock: 5,
    engine_version: "0.2.0",
  });
  expect(a.request.seed).toBe("000000000000002a");
  expect(compareWarnings([a, b])).toEqual([
    "Seeds differ (A 000000000000002a, B 00000000000000ff). Buyer behaviour is not identical, so part of each difference is noise.",
    "Scenarios differ: B uses a different scenario from A. Compare designs on the same scenario.",
    "Engine versions differ (A 0.1.0, B 0.2.0). Results can change between engine versions.",
    "Run lengths differ (A 10s, B 60s). Totals cover different time spans.",
  ]);
});

test("identical inputs give no warnings", () =>
  expect(compareWarnings([run("A"), run("B")])).toEqual([]));

test("fractional run lengths have no trailing zeros", () =>
  expect(compareWarnings([run("A"), run("B", { duration_ms: 1500 })])).toEqual([
    "Run lengths differ (A 10s, B 1.5s). Totals cover different time spans.",
  ]));

test("scenario differences are listed per run", () =>
  expect(compareWarnings([run("A"), run("B", { stock: 5 }), run("C", { stock: 6 })])).toEqual([
    "Scenarios differ: B, C use a different scenario from A. Compare designs on the same scenario.",
  ]));

test("toCompareRuns labels runs A to D, oldest first, and refuses fewer than two or more than four", () => {
  const recs = [3, 1, 2].map((t) => runRecord({ id: `r${t}`, createdAt: t }));
  const runs = toCompareRuns(recs);
  expect(runs.map((r) => [r.label, r.id, r.mode])).toEqual([
    ["A", "r1", "exact"],
    ["B", "r2", "exact"],
    ["C", "r3", "exact"],
  ]);
  expect(() => toCompareRuns(recs.slice(0, 1))).toThrow("compare needs 2 to 4 runs");
  expect(() => toCompareRuns([...recs, ...recs])).toThrow("compare needs 2 to 4 runs");
});

test("runs from different engines get an engines warning, in origin words", () => {
  const flowDoc = presetDoc();
  flowDoc.request.engine = "flow";
  const runs = toCompareRuns([
    runRecord({ id: "a", createdAt: 1 }),
    runRecord({ id: "b", createdAt: 2, doc: flowDoc }), // saved before runs carried a mode
    runRecord({ id: "c", createdAt: 3, mode: "real" }),
  ]);
  expect(runs.map((r) => r.mode)).toEqual(["exact", "flow", "real"]);
  expect(compareWarnings(runs)).toEqual([
    "Engines differ (A exact (modelled), B estimated (flow), C measured (real)). Each engine computes results differently, so part of each difference comes from the engine.",
  ]);
});
