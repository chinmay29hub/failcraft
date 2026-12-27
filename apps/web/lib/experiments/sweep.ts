import type { RunRequest } from "@failcraft/schema-ts";
import {
  type AxisValue,
  applyField,
  SWEEP_METRICS,
  type SweepField,
} from "@failcraft/sim-flashsale-ui";
import type { PointResult } from "./pool";

export const MAX_STEPS = 20;
export const MAX_POINTS = 100;

export class SweepError extends Error {
  override name = "SweepError";
}

export type RangeSpec =
  | { kind: "range"; from: number; to: number; steps: number }
  | { kind: "values"; values: AxisValue[] };

export interface Axis {
  field: SweepField;
  spec: RangeSpec;
}

/** An axis as typed: the numbers are the input text. */
export interface AxisDraft {
  fieldId: string;
  from: string;
  to: string;
  steps: string;
  values: AxisValue[];
}

/** The field a new axis starts on: an inventory strategy, else buyers, since those change overselling. */
export function pickField(
  fields: SweepField[],
  used: Set<string> = new Set(),
): SweepField | undefined {
  const free = fields.filter((f) => !used.has(f.id));
  return (
    free.find((f) => f.id.endsWith(":strategy") && !f.id.includes(":lb")) ??
    free.find((f) => f.id === "scenario:buyers.count") ??
    free[0]
  );
}

export function defaultDraft(field: SweepField): AxisDraft {
  const d = { fieldId: field.id, from: "", to: "", steps: "", values: [] as AxisValue[] };
  if (field.type === "enum") return { ...d, values: field.options?.map((o) => o.value) ?? [] };
  if (field.type === "float") return { ...d, from: "0", to: "1", steps: "5" };
  const from = Math.max(field.min ?? 0, 1);
  const to = Math.max(2 * Number(field.current), from + 1);
  return { ...d, from: String(from), to: String(to), steps: String(Math.min(5, to - from + 1)) };
}

export function parseAxis(draft: AxisDraft, fields: SweepField[]): Axis {
  const field = fields.find((f) => f.id === draft.fieldId);
  if (!field) throw new SweepError("pick a parameter");
  let axis: Axis;
  if (field.type === "enum") {
    axis = { field, spec: { kind: "values", values: draft.values } };
  } else {
    const [from, to, steps] = [draft.from, draft.to, draft.steps].map((s) =>
      s.trim() === "" ? Number.NaN : Number(s.trim()),
    );
    if (![from, to, steps].every(Number.isFinite))
      throw new SweepError(`${field.label}: from, to and steps must be numbers`);
    axis = { field, spec: { kind: "range", from, to, steps } };
  }
  axisValues(axis);
  return axis;
}

/** The axis's values, validated: ranges spread evenly, enums in option order. */
export function axisValues({ field, spec }: Axis): AxisValue[] {
  const fail = (m: string): never => {
    throw new SweepError(`${field.label}: ${m}`);
  };
  if (spec.kind === "values") {
    if (field.type !== "enum") fail("pick values from the list");
    if (spec.values.length === 0) fail("pick at least one value");
    const options = field.options ?? [];
    const bad = spec.values.find((v) => !options.some((o) => o.value === v));
    if (bad !== undefined) fail(`${String(bad)} is not an option`);
    return options.filter((o) => spec.values.includes(o.value)).map((o) => o.value);
  }
  if (field.type === "enum") fail("a range needs a number parameter");
  const { from, to, steps } = spec;
  if (!(from < to)) fail("from must be less than to");
  if (!Number.isInteger(steps) || steps < 2 || steps > MAX_STEPS)
    fail(`steps must be a whole number from 2 to ${MAX_STEPS}`);
  const int = field.type === "int";
  if (int && !(Number.isInteger(from) && Number.isInteger(to)))
    fail("from and to must be whole numbers");
  const { min, max } = field;
  if ((min !== undefined && from < min) || (max !== undefined && to > max))
    // P10-10: exact en-US integers, not fmtCount.
    fail(
      `values must be between ${(min ?? -Infinity).toLocaleString("en-US")} and ${(max ?? Infinity).toLocaleString("en-US")}`,
    );
  const out: number[] = [];
  for (let i = 0; i < steps; i++) {
    const x = from + (i * (to - from)) / (steps - 1);
    const v = int ? Math.round(x) : Math.round(x * 1e6) / 1e6;
    if (!out.includes(v)) out.push(v);
  }
  return out;
}

export interface Point {
  index: number;
  values: AxisValue[];
  request: RunRequest;
}

/** The row-major product of the axes (axis 0 outer); each request is `base` with the values set. */
export function buildPoints(base: RunRequest, axes: Axis[]): Point[] {
  if (axes.length < 1 || axes.length > 2) throw new SweepError("pick one or two parameters");
  if (axes.length === 2 && axes[0].field.id === axes[1].field.id)
    throw new SweepError("pick two different parameters");
  const lists = axes.map(axisValues);
  const n = lists.reduce((a, l) => a * l.length, 1);
  if (n > MAX_POINTS) throw new SweepError(`${n} points; the limit is ${MAX_POINTS}`);
  const combos = lists.reduce<AxisValue[][]>(
    (acc, l) => acc.flatMap((c) => l.map((v) => [...c, v])),
    [[]],
  );
  return combos.map((values, index) => ({
    index,
    values,
    request: values.reduce<RunRequest>((r, v, i) => applyField(r, axes[i].field, v), base),
  }));
}

/** RFC 4180 cell; a string a spreadsheet would run as a formula gets a leading `'`. */
function cell(v: AxisValue | null | undefined): string {
  if (v === null || v === undefined) return "";
  if (typeof v !== "string") return String(v);
  const s = /^[=+\-@\t\r]/.test(v) ? `'${v}` : v;
  return /[",\r\n]/.test(s) ? `"${s.replaceAll('"', '""')}"` : s;
}

export function toCsv(input: {
  axes: Axis[];
  points: Point[];
  results: (PointResult | undefined)[];
}): string {
  const header = [
    ...input.axes.map((a) => a.field.label),
    "status",
    "error",
    ...SWEEP_METRICS.map((m) => m.id),
    "seed",
    "engine_version",
    "result_hash",
  ];
  const rows = input.points.map((p) => {
    const r = input.results[p.index];
    const d = r?.status === "done" ? r : undefined;
    return [
      ...p.values,
      r ? r.status : "not run",
      r?.status === "error" ? r.message : "",
      ...SWEEP_METRICS.map((m) => d?.metrics[m.id]),
      d?.seed,
      d?.engine_version,
      d?.result_hash,
    ];
  });
  return [header, ...rows].map((row) => `${row.map(cell).join(",")}\r\n`).join("");
}
