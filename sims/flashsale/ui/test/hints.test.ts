import { Validator } from "@cfworker/json-schema";
import { expect, test } from "vitest";
import {
  BOX_HINTS,
  type BoxKind,
  boxBranch,
  boxKinds,
  type FieldHint,
  PARAMS_SCHEMA,
  RUN_HINTS,
  resolve,
  SCENARIO_HINTS,
  STRATEGY_LABEL,
  supportedStrategies,
} from "../src";

type Schema = Record<string, unknown>;
type Visit = { key: string; schema: Schema; hint: FieldHint | undefined };

const hasKindBranches = (s: Schema): s is Schema & { oneOf: Schema[] } =>
  Array.isArray(s.oneOf) &&
  (s.oneOf as Schema[]).every((b) => (b.properties as Schema | undefined)?.kind);
const kindOf = (b: Schema) => ((b.properties as Schema).kind as { const: string }).const;

/** `anyOf: [T, null]` is T. */
const unwrapNull = (s: Schema): Schema => {
  const alts = s.anyOf as Schema[] | undefined;
  const rest = alts?.filter((b) => b.type !== "null");
  return rest?.length === 1 && alts && rest.length < alts.length ? resolve(rest[0]) : s;
};

/** Every field below `node`, as dotted hint keys; `Dist` fields are leaves (DistField owns them). */
function walk(node: Schema, prefix: string, hints: Record<string, FieldHint>, out: Visit[]): void {
  const props = (node.properties ?? {}) as Record<string, Schema>;
  for (const [name, raw] of Object.entries(props)) {
    if (name === "kind") continue;
    const key = prefix ? `${prefix}.${name}` : name;
    out.push({ key, schema: raw, hint: hints[key] });
    if (raw.$ref === "#/$defs/Dist") continue;
    const s = unwrapNull(resolve(raw));
    if (s.type === "array") {
      walkArrayItem(s.items as Schema, key, hints, out);
    } else if (hasKindBranches(s)) {
      for (const b of s.oneOf) walk(b, key, hints, out);
    } else if (s.type === "object") {
      walk(s, key, hints, out);
    }
  }
}
function walkArrayItem(
  items: Schema,
  key: string,
  hints: Record<string, FieldHint>,
  out: Visit[],
): void {
  walk(resolve(items), `${key}.0`, hints, out);
}

function boxFields(kind: BoxKind): Visit[] {
  const out: Visit[] = [];
  walk(boxBranch(kind), "", BOX_HINTS[kind], out);
  return out;
}
function scenarioFields(): Visit[] {
  const out: Visit[] = [];
  walk(resolve({ $ref: "#/$defs/Scenario" }), "", SCENARIO_HINTS, out);
  // `buyers` and `skus` are containers the panel lays out itself; only their fields carry hints.
  return out.filter((v) => v.key !== "buyers" && v.key !== "skus");
}

test("every schema field of every box kind has a hint", () => {
  const missing = boxKinds().flatMap((k) =>
    boxFields(k)
      .filter((v) => !v.hint)
      .map((v) => `${k}.${v.key}`),
  );
  expect(missing).toEqual([]);
  expect(boxFields("checkout").map((v) => v.key)).toContain("retry.backoff.base_ms");
});

test("every scenario field has a hint", () => {
  const fields = scenarioFields();
  expect(fields.filter((v) => !v.hint).map((v) => v.key)).toEqual([]);
  const keys = fields.map((v) => v.key);
  expect(keys).toContain("buyers.timeout_ms"); // added by P2a-1
  expect(keys).toContain("buyers.arrival.gap_ms");
  expect(keys).toContain("skus.0.per_user_limit");
  expect(RUN_HINTS.duration_ms.unit).toBe("ms");
});

test("every enum option and supported strategy has a label", () => {
  const all = [...boxKinds().flatMap(boxFields), ...scenarioFields()];
  let checked = 0;
  for (const { key, schema, hint } of all) {
    if (schema.$ref === "#/$defs/Dist") continue;
    const s = resolve(schema);
    const options = Array.isArray(s.enum)
      ? (s.enum as string[])
      : hasKindBranches(s)
        ? s.oneOf.map(kindOf)
        : [];
    for (const o of options) {
      expect(hint?.options?.[o]?.label, `${key} option ${o}`).toBeTruthy();
      checked++;
    }
  }
  expect(checked).toBeGreaterThan(15);
  for (const s of supportedStrategies("postgres")) {
    expect(STRATEGY_LABEL[s]).toBeTruthy();
    expect(BOX_HINTS.postgres.strategy.options?.[s]?.label).toBe(STRATEGY_LABEL[s]);
  }
  const opts = BOX_HINTS.postgres.strategy.options ?? {};
  for (const s of Object.keys(STRATEGY_LABEL)) expect(opts[s]?.help, s).toBeTruthy();
  expect(BOX_HINTS.deployment["termination.endpoint_lag_ms"].help).toMatch(/illustrative/i);
});

test("every variant with required fields has defaults that validate", () => {
  let checked = 0;
  const all = [...boxKinds().flatMap(boxFields), ...scenarioFields()];
  for (const { key, schema, hint } of all) {
    if (schema.$ref === "#/$defs/Dist") continue;
    const s = resolve(schema);
    if (!hasKindBranches(s)) continue;
    for (const b of s.oneOf) {
      const extra = ((b.required as string[]) ?? []).filter((r) => r !== "kind");
      if (extra.length === 0) continue;
      const kind = kindOf(b);
      const defaults = hint?.variantDefaults?.[kind];
      expect(defaults, `${key}.${kind}`).toBeDefined();
      const v = new Validator({ $defs: PARAMS_SCHEMA.$defs, ...b } as never, "2020-12").validate({
        kind,
        ...defaults,
      });
      expect(v.valid, `${key}.${kind}`).toBe(true);
      checked++;
    }
  }
  // optimistic; group_commit; row_per_unit; bucketed; redis_lock; advisory_lock; replication; payment; outbox; brokers; k8s; retry/arrivals
  expect(checked).toBeGreaterThan(10);
});

test("the hints do not invent fields", () => {
  const known = new Set(boxKinds().flatMap((k) => boxFields(k).map((v) => `${k}.${v.key}`)));
  for (const k of boxKinds()) {
    for (const key of Object.keys(BOX_HINTS[k])) expect(known.has(`${k}.${key}`)).toBe(true);
  }
  const sc = new Set(scenarioFields().map((v) => v.key));
  for (const key of Object.keys(SCENARIO_HINTS)) expect(sc.has(key)).toBe(true);
  expect(PARAMS_SCHEMA).toBeDefined();
});

test("the rollout hints say canary and blue-green run extra pods", () => {
  const h = BOX_HINTS.deployment;
  expect(h["rollout.steps"]?.help).toMatch(/extra pods/);
  expect(h["rollout.auto_promotion_ms"]?.help).toMatch(/second set of pods/);
});
