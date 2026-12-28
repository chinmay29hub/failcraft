import { Validator } from "@cfworker/json-schema";
import designFileSchema from "../../../../schema/generated/design-file.schema.json";
import paramsSchema from "../../../../schema/generated/flashsale-params.schema.json";
import summarySchema from "../../../../schema/generated/flashsale-summary.schema.json";
import runFileSchema from "../../../../schema/generated/run-file.schema.json";
import type { BoxKind } from "./catalogue";

export type JsonSchema = Record<string, unknown>;

/**
 * The generated params schema plus `unevaluatedProperties: false` on `BoxSpec`: serde's flatten
 * leaves no branch with `additionalProperties: false`, so unknown box fields would pass (P3a-7).
 * Also `minItems: 1` on `Scenario.skus`.
 */
export const PARAMS_SCHEMA: JsonSchema = structuredClone(paramsSchema) as JsonSchema;
(defs().BoxSpec as JsonSchema).unevaluatedProperties = false;
// `validate.rs` rejects an empty `skus`, and the stat cards need one; the schema doesn't say so.
((defs().Scenario.properties as Record<string, JsonSchema>).skus as JsonSchema).minItems = 1;

/** The generated summary schema, unchanged. */
export const SUMMARY_SCHEMA: JsonSchema = summarySchema as JsonSchema;

/** The generated run-file schema, unchanged. The one schema adapter in the TS tree. */
export const RUN_FILE_SCHEMA: JsonSchema = runFileSchema as JsonSchema;

/** The generated design-file schema, unchanged. */
export const DESIGN_FILE_SCHEMA: JsonSchema = designFileSchema as JsonSchema;

function defs(): Record<string, JsonSchema> {
  return PARAMS_SCHEMA.$defs as Record<string, JsonSchema>;
}

/** Follow `#/$defs/…` refs against `PARAMS_SCHEMA` until there is none. */
export function resolve(node: JsonSchema): JsonSchema {
  let n = node;
  for (let i = 0; typeof n.$ref === "string"; i++) {
    const target = defs()[n.$ref.replace("#/$defs/", "")];
    if (!n.$ref.startsWith("#/$defs/") || !target || i > 32) {
      throw new Error(`unresolvable $ref ${String(n.$ref)}`);
    }
    n = target;
  }
  return n;
}

function branches(): JsonSchema[] {
  return defs().BoxSpec.oneOf as JsonSchema[];
}

function kindOf(branch: JsonSchema): BoxKind {
  const props = branch.properties as Record<string, { const: BoxKind }>;
  return props.kind.const;
}

/** Box kinds in schema order. */
export function boxKinds(): BoxKind[] {
  return branches().map(kindOf);
}

/** The `BoxSpec` branch for a kind: every box field except `id`. */
export function boxBranch(kind: BoxKind): JsonSchema {
  const b = branches().find((x) => kindOf(x) === kind);
  if (!b) throw new Error(`no schema branch for ${kind}`);
  return b;
}

const validator = new Validator(PARAMS_SCHEMA, "2020-12");
const runFileValidator = new Validator(RUN_FILE_SCHEMA, "2020-12");
const designFileValidator = new Validator(DESIGN_FILE_SCHEMA, "2020-12");

/** The deepest schema error (longest location, first on ties) as `"<instanceLocation>: <error>"`, or null when valid. */
function firstError(v: Validator, value: unknown): string | null {
  const r = v.validate(value);
  if (r.valid) return null;
  const e = r.errors.reduce((a, b) =>
    b.instanceLocation.length > a.instanceLocation.length ? b : a,
  );
  return `${e.instanceLocation}: ${e.error}`;
}

/** `firstError` against `PARAMS_SCHEMA`. */
export const validateParams = (p: unknown): string | null => firstError(validator, p);

/** `firstError` against `RUN_FILE_SCHEMA`; `request.params` is checked later, by `parseDoc`. */
export const validateRunFile = (v: unknown): string | null => firstError(runFileValidator, v);

/** `firstError` against `DESIGN_FILE_SCHEMA`; `request.params` is checked later, by `parseDoc`. */
export const validateDesignFile = (v: unknown): string | null => firstError(designFileValidator, v);

/** A `firstError` string for people: `#/design/boxes/3/stmt_time: x` becomes `box "pg" › stmt time: x`. */
export function humanError(err: string, value?: unknown): string {
  const m = /^(#[^:]*): (.*)$/s.exec(err);
  if (!m) return err;
  let node = value;
  let prev = "";
  const parts = m[1]
    .split("/")
    .slice(1)
    .map((seg) => {
      node = (node as Record<string, unknown> | undefined)?.[seg];
      const id = (node as { id?: unknown } | undefined)?.id;
      const out =
        prev === "boxes" && typeof id === "string" ? `box "${id}"` : seg.replaceAll("_", " ");
      prev = seg;
      return out;
    })
    .filter((x) => x !== "design" && x !== "boxes");
  const text = /^False boolean schema/.test(m[2]) ? "this setting isn't allowed here" : m[2];
  return `${parts.join(" › ") || "design"}: ${text}`;
}
