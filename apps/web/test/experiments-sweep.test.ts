// @vitest-environment node
import type { FlashSaleParams, RunRequest } from "@failcraft/schema-ts";
import {
  type AxisValue,
  presetRequest,
  SWEEP_METRICS,
  type SweepField,
  sweepFields,
} from "@failcraft/sim-flashsale-ui";
import { expect, test } from "vitest";
import type { PointResult } from "@/lib/experiments/pool";
import {
  type Axis,
  axisValues,
  buildPoints,
  defaultDraft,
  MAX_POINTS,
  MAX_STEPS,
  parseAxis,
  SweepError,
  toCsv,
} from "@/lib/experiments/sweep";

const base = presetRequest("01-naive-rmw") as RunRequest;
const fields = sweepFields(base);
const byId = (id: string) => fields.find((f) => f.id === id) as SweepField;
const replicas = byId("box:checkout:replicas");
const iso = byId("box:pg:isolation");
const failProb = byId("box:pay:fail_prob");
const rangeAxis = (field: SweepField, from: number, to: number, steps: number): Axis => ({
  field,
  spec: { kind: "range", from, to, steps },
});
const valuesAxis = (field: SweepField, values: AxisValue[]): Axis => ({
  field,
  spec: { kind: "values", values },
});

test("limits", () => expect([MAX_STEPS, MAX_POINTS]).toEqual([20, 100]));

test("defaultDraft brackets the current value", () =>
  expect(defaultDraft(replicas)).toMatchObject({ from: "1", to: "4", steps: "4" }));

test("defaultDraft for floats and enums", () => {
  expect(defaultDraft(failProb)).toMatchObject({ from: "0", to: "1", steps: "5" });
  expect(defaultDraft(iso).values).toEqual(["read_committed", "repeatable_read", "serializable"]);
});

test("axisValues spreads an integer range and drops duplicates", () => {
  expect(axisValues(rangeAxis(replicas, 1, 4, 4))).toEqual([1, 2, 3, 4]);
  expect(axisValues(rangeAxis(replicas, 1, 3, 5))).toEqual([1, 2, 3]);
});

test("axisValues rounds float steps to 6 decimals", () =>
  expect(axisValues(rangeAxis(failProb, 0, 0.3, 4))).toEqual([0, 0.1, 0.2, 0.3]));

test.each([
  [{ from: 4, to: 1, steps: 3 }, "checkout · Replicas: from must be less than to"],
  [{ from: 1, to: 4, steps: 1 }, "checkout · Replicas: steps must be a whole number from 2 to 20"],
  [
    { from: 1, to: 40, steps: 21 },
    "checkout · Replicas: steps must be a whole number from 2 to 20",
  ],
  [
    { from: 1, to: 4, steps: 2.5 },
    "checkout · Replicas: steps must be a whole number from 2 to 20",
  ],
  [{ from: 1.5, to: 4, steps: 3 }, "checkout · Replicas: from and to must be whole numbers"],
  [
    { from: -1, to: 4, steps: 3 },
    "checkout · Replicas: values must be between 0 and 4,294,967,295",
  ],
  [
    { from: 1, to: 5_000_000_000, steps: 3 },
    "checkout · Replicas: values must be between 0 and 4,294,967,295",
  ],
])("axisValues rejects %o", (spec, message) =>
  expect(() => axisValues(rangeAxis(replicas, spec.from, spec.to, spec.steps))).toThrow(
    new SweepError(message),
  ),
);

test("enum axes take chosen options in option order and refuse others", () => {
  expect(axisValues(valuesAxis(iso, ["serializable", "read_committed"]))).toEqual([
    "read_committed",
    "serializable",
  ]);
  expect(() => axisValues(valuesAxis(iso, []))).toThrow(
    "pg · Isolation level: pick at least one value",
  );
  expect(() => axisValues(valuesAxis(iso, ["dirty"]))).toThrow(
    "pg · Isolation level: dirty is not an option",
  );
});

test("an axis kind must match its field", () => {
  expect(() => axisValues(rangeAxis(iso, 1, 2, 2))).toThrow(
    "pg · Isolation level: a range needs a number parameter",
  );
  expect(() => axisValues(valuesAxis(replicas, [1, 2]))).toThrow(
    "checkout · Replicas: pick values from the list",
  );
});

test("parseAxis names the bad input", () => {
  expect(() => parseAxis({ ...defaultDraft(replicas), to: "four" }, fields)).toThrow(
    "checkout · Replicas: from, to and steps must be numbers",
  );
  expect(() => parseAxis({ ...defaultDraft(replicas), steps: " " }, fields)).toThrow(
    "checkout · Replicas: from, to and steps must be numbers",
  );
  expect(() => parseAxis({ ...defaultDraft(replicas), fieldId: "nope" }, fields)).toThrow(
    "pick a parameter",
  );
  expect(parseAxis({ ...defaultDraft(replicas), to: " 8 " }, fields)).toEqual(
    rangeAxis(replicas, 1, 8, 4),
  );
  expect(parseAxis(defaultDraft(iso), fields).spec).toEqual({
    kind: "values",
    values: ["read_committed", "repeatable_read", "serializable"],
  });
});

test("buildPoints makes the row-major product with both values applied", () => {
  const pts = buildPoints(base, [
    rangeAxis(replicas, 1, 2, 2),
    valuesAxis(iso, ["read_committed", "serializable"]),
  ]);
  expect(pts.map((p) => p.index)).toEqual([0, 1, 2, 3]);
  expect(pts.map((p) => p.values)).toEqual([
    [1, "read_committed"],
    [1, "serializable"],
    [2, "read_committed"],
    [2, "serializable"],
  ]);
  const boxes = (pts[3].request.params as FlashSaleParams).design.boxes;
  expect(boxes[3]).toMatchObject({ isolation: "serializable" });
  expect(boxes[2]).toMatchObject({ replicas: 2 });
  expect({ ...pts[3].request, params: null }).toEqual({ ...base, params: null });
  // The base request is not touched.
  expect((base.params as FlashSaleParams).design.boxes[3]).not.toBe(boxes[3]);
});

test("buildPoints refuses more than 100 points, zero or three axes, and a repeated parameter", () => {
  const stock = byId("scenario:skus.0.stock");
  expect(() =>
    buildPoints(base, [rangeAxis(replicas, 1, 11, 11), rangeAxis(stock, 1, 10, 10)]),
  ).toThrow("110 points; the limit is 100");
  expect(
    buildPoints(base, [rangeAxis(replicas, 1, 10, 10), rangeAxis(stock, 1, 10, 10)]),
  ).toHaveLength(100);
  expect(() => buildPoints(base, [])).toThrow("pick one or two parameters");
  const a = rangeAxis(replicas, 1, 2, 2);
  expect(() => buildPoints(base, [a, a, a])).toThrow("pick one or two parameters");
  expect(() => buildPoints(base, [a, rangeAxis(replicas, 3, 4, 2)])).toThrow(
    "pick two different parameters",
  );
});

const done = (hash: string, oversold: number | null): PointResult => ({
  status: "done",
  result_hash: hash,
  engine_version: "0.1.0",
  seed: "000000000000002a",
  metrics: {
    orders: 10,
    oversold,
    duplicate_orders: 0,
    failing_checks: 1,
    fairness: 0.5,
    p50_ns: 1000,
    p99_ns: null,
    events: 42,
  },
});

test("toCsv writes one row per point with RFC 4180 quoting and CRLF", () => {
  const axes = [rangeAxis(replicas, 1, 3, 3)];
  const csv = toCsv({
    axes,
    points: buildPoints(base, axes),
    results: [done("aa", 0), { status: "error", message: 'say "hi", now' }, undefined],
  });
  const ids = SWEEP_METRICS.map((m) => m.id).join(",");
  expect(csv).toBe(
    [
      `checkout · Replicas,status,error,${ids},seed,engine_version,result_hash`,
      "1,done,,10,0,0,1,0.5,1000,,42,000000000000002a,0.1.0,aa",
      `2,error,"say ""hi"", now",,,,,,,,,,,`,
      "3,not run,,,,,,,,,,,,",
      "",
    ].join("\r\n"),
  );
});

test("toCsv quotes line breaks and writes enum and boolean axis values raw", () => {
  const idem = byId("box:checkout:idempotency");
  const axes = [valuesAxis(iso, ["serializable"]), valuesAxis(idem, [true])];
  const csv = toCsv({
    axes,
    points: buildPoints(base, axes),
    results: [{ status: "error", message: "a\nb" }],
  });
  expect(csv.split("\r\n")[1]).toBe('serializable,true,error,"a\nb",,,,,,,,,,,');
});

test("toCsv neutralises spreadsheet formulas", () => {
  const axes = [rangeAxis(replicas, 1, 2, 2)];
  const rows = toCsv({
    axes,
    points: buildPoints(base, axes),
    results: [done("aa", -4), { status: "error", message: "=HYPERLINK(1)" }],
  }).split("\r\n");
  expect(rows[1].split(",")[4]).toBe("-4");
  expect(rows[2].split(",")[2]).toBe("'=HYPERLINK(1)");
  const row = (message: string) =>
    toCsv({
      axes,
      points: buildPoints(base, axes),
      results: [undefined, { status: "error", message }],
    }).split("\r\n")[2];
  expect(["+1", "-1", "@a", "\tx"].map((m) => row(m).split(",")[2])).toEqual([
    "'+1",
    "'-1",
    "'@a",
    "'\tx",
  ]);
  expect(row("=1,2")).toBe(`2,error,"'=1,2",,,,,,,,,,,`);
  expect(row("\rx")).toBe(`2,error,"'\rx",,,,,,,,,,,`);
});
