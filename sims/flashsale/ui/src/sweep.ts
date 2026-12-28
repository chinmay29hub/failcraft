import type { BoxSpec, FlashSaleParams, RunRequest, RunSummary } from "@failcraft/schema-ts";
import { supportedAlgorithms, supportedIsolations, supportedStrategies } from "./capabilities";
import type { BoxKind } from "./catalogue";
import { fmtCount, fmtDuration } from "./format";
import { BOX_HINTS, type FieldHint, SCENARIO_HINTS } from "./hints";
import { parseSummary } from "./results";
import { boxBranch, type JsonSchema, PARAMS_SCHEMA, resolve } from "./schema";

export type AxisValue = number | string | boolean;

export interface SweepField {
  /** `"box:<box id>:<dotted path>"` or `"scenario:<dotted path>"`. */
  id: string;
  label: string;
  /** The box id or `"Scenario"`. */
  group: string;
  /** Absolute within the `RunRequest`; array indexes are numbers. */
  path: (string | number)[];
  type: "int" | "float" | "enum";
  min?: number;
  max?: number;
  options?: { value: string | boolean; label: string }[];
  /** Why some values are not offered, e.g. "ewma is not supported by nginx". */
  note?: string;
  union?: true;
  variantDefaults?: Record<string, Record<string, unknown>>;
  current: AxisValue;
}

const UINT_MAX = new Map<unknown, number>([
  ["uint8", 255],
  ["uint16", 65_535],
  ["uint32", 4_294_967_295],
]);

export const intMax = (format: unknown): number => UINT_MAX.get(format) ?? Number.MAX_SAFE_INTEGER;

const ON_OFF = [
  { value: false, label: "Off" },
  { value: true, label: "On" },
];

interface Walk {
  idPrefix: string;
  group: string;
  hints: Record<string, FieldHint>;
  kind?: BoxKind;
  box?: BoxSpec;
  out: SweepField[];
}

/** P10-17: a store's `strategy`/`isolation` and a balancer's `algorithm` offer only what the tech supports. */
function allowed(w: Walk, key: string, values: string[]): { values: string[]; note?: string } {
  const b = w.box;
  const only = !b
    ? []
    : key === "strategy"
      ? supportedStrategies(b.kind)
      : key === "isolation"
        ? supportedIsolations(b.kind)
        : key === "algorithm" && b.kind === "load_balancer"
          ? supportedAlgorithms(b.tech ?? "nginx")
          : [];
  if (!only.length) return { values };
  // A sweep can't add the lock_backend link redis_lock needs, so offer it only when the design has it.
  const hasLock =
    (b as { strategy?: { kind?: string } } | undefined)?.strategy?.kind === "redis_lock";
  const ok = (v: string) =>
    only.includes(v) && (key !== "strategy" || v !== "redis_lock" || hasLock);
  const kept = values.filter(ok);
  const dropped = values.filter((v) => !ok(v));
  const tech = b && "tech" in b && b.tech ? b.tech : b?.kind;
  return {
    values: kept,
    ...(dropped.length && { note: `${dropped.join(", ")} not available for ${tech} here` }),
  };
}

const unionKinds = (n: JsonSchema): string[] | null => {
  const kinds = Array.isArray(n.oneOf)
    ? (n.oneOf as JsonSchema[]).map(
        (b) => (b.properties as Record<string, { const?: unknown }> | undefined)?.kind?.const,
      )
    : [];
  return kinds.length && kinds.every((k) => typeof k === "string") ? (kinds as string[]) : null;
};

function walk(
  node: JsonSchema,
  value: unknown,
  rel: (string | number)[],
  abs: (string | number)[],
  w: Walk,
): void {
  if (value === null || value === undefined || node.$ref === "#/$defs/Dist") return;
  const key = rel.join(".");
  const hint = w.hints[key];
  if (hint?.hidden) return;
  const n = resolve(node);
  const types = [n.type].flat();
  const label = hint?.label ?? String(rel.at(-1)).replaceAll("_", " ");
  const push = (f: Pick<SweepField, "type" | "current"> & Partial<SweepField>) =>
    w.out.push({
      id: `${w.idPrefix}${key}`,
      label: `${w.group} · ${label}`,
      group: w.group,
      path: abs,
      ...f,
      ...(note && { note }),
    });
  let note: string | undefined;
  const optionsOf = (values: string[]) => {
    const a = allowed(w, key, values);
    note = a.note;
    return a.values.map((v) => ({ value: v, label: hint?.options?.[v]?.label ?? v }));
  };

  const kinds = unionKinds(n);
  if (types.includes("integer")) {
    const min = typeof n.minimum === "number" ? { min: n.minimum } : {};
    push({ type: "int", current: value as number, ...min, max: intMax(n.format) });
  } else if (types.includes("number")) {
    push({ type: "float", current: value as number });
  } else if (types.includes("boolean")) {
    push({ type: "enum", current: value as boolean, options: ON_OFF });
  } else if (Array.isArray(n.enum)) {
    push({ type: "enum", current: value as string, options: optionsOf(n.enum as string[]) });
  } else if (kinds) {
    const current = (value as { kind?: unknown }).kind;
    if (typeof current !== "string") return;
    const defaults = hint?.variantDefaults ? { variantDefaults: hint.variantDefaults } : {};
    push({ type: "enum", current, options: optionsOf(kinds), union: true, ...defaults });
  } else if (n.properties) {
    for (const [k, s] of Object.entries(n.properties as Record<string, JsonSchema>)) {
      if (rel.length === 0 && (k === "id" || k === "kind")) continue;
      walk(s, (value as Record<string, unknown>)[k], [...rel, k], [...abs, k], w);
    }
  } else if (n.items && Array.isArray(value)) {
    walk(n.items as JsonSchema, value[0], [...rel, 0], [...abs, 0], w);
  }
}

/** Every field a sweep can vary: boxes in design order, schema property order, then the scenario. */
export function sweepFields(request: RunRequest): SweepField[] {
  const p = request.params as FlashSaleParams;
  const out: SweepField[] = [];
  p.design.boxes.forEach((box, i) => {
    walk(boxBranch(box.kind), box, [], ["params", "design", "boxes", i], {
      idPrefix: `box:${box.id}:`,
      group: box.id,
      hints: BOX_HINTS[box.kind] ?? {},
      kind: box.kind,
      box,
      out,
    });
  });
  const scenario = (PARAMS_SCHEMA.$defs as Record<string, JsonSchema>).Scenario;
  walk(scenario, p.scenario, [], ["params", "scenario"], {
    idPrefix: "scenario:",
    group: "Scenario",
    hints: SCENARIO_HINTS,
    out,
  });
  return out;
}

/** A copy of `request` with `value` at `field.path`. A union's current kind leaves it untouched. */
export function applyField(request: RunRequest, field: SweepField, value: AxisValue): RunRequest {
  const out = structuredClone(request);
  const { path } = field;
  if (path[1] === "design" && path[2] === "boxes") {
    const box = (out.params as FlashSaleParams).design.boxes[path[3] as number];
    if (box?.id !== field.group) throw new Error(`no box "${field.group}"`);
  }
  if (field.union && value === field.current) return out;
  let node = out as unknown as Record<string | number, unknown>;
  for (const k of path.slice(0, -1)) node = node[k] as Record<string | number, unknown>;
  node[path[path.length - 1]] = field.union
    ? { kind: value, ...field.variantDefaults?.[String(value)] }
    : value;
  return out;
}

export type SweepMetricId =
  | "orders"
  | "oversold"
  | "duplicate_orders"
  | "failing_checks"
  | "fairness"
  | "p50_ns"
  | "p99_ns"
  | "events";

export const SWEEP_METRICS: {
  id: SweepMetricId;
  label: string;
  unit: "count" | "ns" | "fraction";
}[] = [
  { id: "orders", label: "Orders confirmed", unit: "count" },
  { id: "oversold", label: "Oversold units", unit: "count" },
  { id: "duplicate_orders", label: "Duplicate orders", unit: "count" },
  { id: "failing_checks", label: "Failing checks", unit: "count" },
  { id: "fairness", label: "Fairness", unit: "fraction" },
  { id: "p50_ns", label: "p50 latency", unit: "ns" },
  { id: "p99_ns", label: "p99 latency", unit: "ns" },
  { id: "events", label: "Events processed", unit: "count" },
];

/** A sweep point's numbers; an unreadable summary keeps only `events`. */
export function pointMetrics(summary: RunSummary): Record<SweepMetricId, number | null> {
  const s = parseSummary(summary.sim_summary);
  const check = (id: string) => s?.checks.find((c) => c.id === id)?.value ?? null;
  return {
    orders: s ? s.skus.reduce((a, k) => a + k.confirmed, 0) : null,
    oversold: check("oversold"),
    duplicate_orders: check("duplicate_orders"),
    failing_checks: s ? s.checks.filter((c) => c.status === "fail").length : null,
    fairness: check("fairness"),
    p50_ns: s?.latency.p50_ns ?? null,
    p99_ns: s?.latency.p99_ns ?? null,
    events: summary.events_processed,
  };
}

export function fmtMetric(id: SweepMetricId, v: number | null): string {
  if (v === null) return "—";
  const unit = SWEEP_METRICS.find((m) => m.id === id)?.unit;
  if (unit === "ns") return fmtDuration(v);
  if (unit === "fraction") return `${Math.round(v * 100)}%`;
  return fmtCount(v);
}

/** Option label for enums; exact `en-US` integers (P10-10); floats as written. */
export function fmtAxisValue(field: SweepField, v: AxisValue): string {
  if (field.type === "enum") return field.options?.find((o) => o.value === v)?.label ?? String(v);
  if (field.type === "int" && typeof v === "number") return v.toLocaleString("en-US");
  return String(v);
}
