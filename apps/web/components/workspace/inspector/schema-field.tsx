"use client";

import type { Dist } from "@failcraft/schema-ts";
import { type FieldHint, type JsonSchema, resolve } from "@failcraft/sim-flashsale-ui";
import { useId } from "react";
import { Button } from "@/components/ui/button";
import { parseIntField, parseNumberField, schemaBounds } from "@/lib/workspace/units";
import { DistField } from "./dist-field";
import { NativeSelect, NumberField, type Opt, RadioCards, Segmented, SwitchField } from "./widgets";

export type Path = (string | number)[];

export interface SchemaFieldProps {
  schema: JsonSchema;
  value: unknown;
  /** Rooted at `doc.request`. */
  path: Path;
  hintKey: string;
  hints: Record<string, FieldHint>;
  onChange(path: Path, value: unknown): void;
  disabled?: boolean;
  /** The options this owner supports; a current option left out is still shown, with an error. */
  filterOptions?(hintKey: string, options: string[]): string[];
  /** Names the owner in the "not supported by" error. */
  ownerLabel?: string;
  /** The schema does not require this field, so an absent value is legal and "No limit" applies. */
  optional?: boolean;
}

const DIST_REF = "#/$defs/Dist";

const kindOf = (branch: JsonSchema): string =>
  ((branch.properties as Record<string, { const: string }>).kind as { const: string }).const;

/** The branches of a union tagged by a `kind` const, or null. */
export function kindBranches(s: JsonSchema): JsonSchema[] | null {
  const one = s.oneOf;
  if (!Array.isArray(one) || one.length === 0) return null;
  const ok = (one as JsonSchema[]).every(
    (b) => (b.properties as Record<string, JsonSchema> | undefined)?.kind?.const !== undefined,
  );
  return ok ? (one as JsonSchema[]) : null;
}

/** A string `enum`, or a `oneOf` of string `const`s (how schemars writes a documented enum). */
const stringEnum = (s: JsonSchema): string[] | null => {
  if (s.type === "string" && Array.isArray(s.enum)) return s.enum as string[];
  const one = s.oneOf;
  if (!Array.isArray(one) || one.length === 0) return null;
  return (one as JsonSchema[]).every((b) => typeof b.const === "string")
    ? (one as JsonSchema[]).map((b) => b.const as string)
    : null;
};

/** True for the fields the inspector gives their own section: choices, unions and objects. */
export function isSectionField(schema: JsonSchema): boolean {
  if (schema.$ref === DIST_REF) return false;
  const u = unwrapNullable(resolve(schema));
  const s = u.s;
  if (u.nullable && s.type === "object") return false;
  return stringEnum(s) !== null || kindBranches(s) !== null || s.type === "object";
}

const hasType = (s: JsonSchema, t: string): boolean =>
  s.type === t || (Array.isArray(s.type) && s.type.includes(t));

/** `anyOf`/`oneOf: [T, {type: "null"}]` is T that may be null. */
export function unwrapNullable(s: JsonSchema): { s: JsonSchema; nullable: boolean } {
  for (const alts of [s.anyOf, s.oneOf]) {
    if (!Array.isArray(alts)) continue;
    const rest = (alts as JsonSchema[]).filter((b) => b.type !== "null");
    if (rest.length === 1 && rest.length < alts.length) {
      return { s: resolve(rest[0]), nullable: true };
    }
  }
  return { s, nullable: hasType(s, "null") };
}

/** Fields that must be > 0 in `validate.rs` though the generated schema allows 0. */
const POSITIVE = new Set([
  "slots",
  "replicas",
  "threads_per_replica",
  "pool_size",
  "max_connections",
  "max_client_conn",
  "max_conn_per_backend",
  "max_concurrency",
  "cpu_cores",
  "cores_per_node",
  "nodes",
  "tokens",
  "max_batch",
  "buckets",
  "probes",
  "partitions",
]);

const lastKey = (key: string): string => key.slice(key.lastIndexOf(".") + 1);

export function SchemaField(props: SchemaFieldProps) {
  const { schema, value, path, hintKey, hints, onChange, disabled } = props;
  const hint = hints[hintKey];
  const label = hint?.label ?? lastKey(hintKey);
  if (hint?.hidden) return null;
  const set = (v: unknown) => onChange(path, v);

  // Before resolving: resolving drops the `Dist` ref name.
  if (schema.$ref === DIST_REF) {
    return <DistField value={value as Dist} onChange={set} label={label} disabled={disabled} />;
  }
  const { s, nullable: nullish } = unwrapNullable(resolve(schema));

  // An optional object (scenario `bots`, `refresh`) has its own editor or none: never half-fill it.
  if (nullish && s.type === "object") return null;

  const choices = stringEnum(s);
  if (choices) {
    return (
      <Choice {...props} hint={hint} label={label} options={choices} current={value as string} />
    );
  }

  const branches = kindBranches(s);
  if (branches) {
    // An omitted tagged union takes its "none" variant (the schema default, e.g. replication):
    // show it selected instead of leaving the segmented control blank.
    const kinds = branches.map(kindOf);
    const current =
      (value as { kind?: string } | undefined)?.kind ??
      (kinds.includes("none") ? "none" : undefined);
    const branch = branches.find((b) => kindOf(b) === current);
    const fields = Object.entries((branch?.properties ?? {}) as Record<string, JsonSchema>).filter(
      ([name]) => name !== "kind",
    );
    return (
      <Choice
        {...props}
        hint={hint}
        label={label}
        options={branches.map(kindOf)}
        current={current}
        pick={(k) => set({ kind: k, ...hint?.variantDefaults?.[k] })}
      >
        {fields.length > 0 && (
          <div className="mt-3 flex flex-col gap-1">
            {fields.map(([name, sub]) => (
              <SchemaField
                key={name}
                {...props}
                schema={sub}
                value={(value as Record<string, unknown> | undefined)?.[name]}
                path={[...path, name]}
                hintKey={`${hintKey}.${name}`}
                optional={!((branch?.required as string[] | undefined) ?? []).includes(name)}
              />
            ))}
          </div>
        )}
      </Choice>
    );
  }

  if (hasType(s, "boolean")) {
    return (
      <SwitchField
        label={label}
        help={hint?.help}
        checked={value === true}
        disabled={disabled}
        onChange={set}
      />
    );
  }

  const integer = hasType(s, "integer");
  if (integer || hasType(s, "number")) {
    const bounds = schemaBounds(s);
    const key = lastKey(hintKey);
    // Probabilities are 0 to 1 whatever the schema says (it types them as plain numbers).
    const prob = /_(prob|probability)$/.test(key);
    const min = POSITIVE.has(key) ? Math.max(bounds.min ?? 0, 1) : prob ? 0 : bounds.min;
    const max = prob ? Math.min(bounds.max ?? 1, 1) : bounds.max;
    const exclusive = typeof s.exclusiveMinimum === "number" ? s.exclusiveMinimum : undefined;
    const nullable = nullish || props.optional === true;
    const base = (t: string) =>
      integer ? parseIntField(t, min, max) : parseNumberField(t, min, max);
    return (
      <NumberField
        label={label}
        help={hint?.help ?? (prob ? "A probability from 0 to 1." : undefined)}
        unit={hint?.unit ?? (key.endsWith("_ms") ? "ms" : undefined)}
        value={typeof value === "number" ? value : null}
        parse={(t) => {
          const r = base(t);
          return exclusive !== undefined && "value" in r && r.value <= exclusive
            ? { error: `Must be greater than ${exclusive}.` }
            : r;
        }}
        nullable={nullable ? { restoreTo: prob ? 0 : Math.max(min ?? 0, 1) } : undefined}
        disabled={disabled}
        onCommit={set}
      />
    );
  }

  if (s.type === "object") {
    const fields = Object.entries((s.properties ?? {}) as Record<string, JsonSchema>);
    return (
      <fieldset className="m-0 min-w-0 border-0 p-0">
        <legend className="mb-2 p-0 text-sm font-medium">{label}</legend>
        <div className="flex flex-col gap-1">
          {fields.map(([name, sub]) => (
            <SchemaField
              key={name}
              {...props}
              schema={sub}
              value={(value as Record<string, unknown> | undefined)?.[name]}
              path={[...path, name]}
              hintKey={`${hintKey}.${name}`}
              optional={!((s.required as string[] | undefined) ?? []).includes(name)}
            />
          ))}
        </div>
      </fieldset>
    );
  }

  const items = hasType(s, "array") && s.items ? resolve(s.items as JsonSchema) : undefined;
  const itemBranches = items ? kindBranches(items) : null;
  if (itemBranches) {
    return <KindList {...props} label={label} help={hint?.help} branches={itemBranches} />;
  }

  // A field the editor has no widget for stays out of the UI rather than showing a dev message.
  return null;
}

/** A choice among `options` (an enum or a union's kinds), shown with the hint's widget. */
function Choice(
  p: SchemaFieldProps & {
    hint: FieldHint | undefined;
    label: string;
    options: string[];
    current: string | undefined;
    /** Writes the picked option; defaults to writing the option itself. */
    pick?: (option: string) => void;
    children?: React.ReactNode;
  },
) {
  const id = useId();
  const labelId = `${id}-label`;
  const helpId = `${id}-help`;
  const errorId = `${id}-error`;
  const { hint, current } = p;
  const labelOf = (o: string) => hint?.options?.[o]?.label ?? o;

  const allowed = p.filterOptions ? p.filterOptions(p.hintKey, p.options) : p.options;
  const shown: Opt[] = p.options
    .filter((o) => allowed.includes(o) || o === current)
    .map((o) => ({ value: o, label: labelOf(o), help: hint?.options?.[o]?.help }));
  const unsupported = current !== undefined && !allowed.includes(current);
  const error = unsupported
    ? `${labelOf(current)} is not supported by ${p.ownerLabel ?? "this box"}.`
    : undefined;

  const widget = hint?.widget ?? (shown.length <= 3 ? "segmented" : "radio-cards");
  const common = {
    options: shown,
    value: current,
    disabled: p.disabled,
    invalid: unsupported,
    describedBy: [hint?.help && helpId, error && errorId].filter(Boolean).join(" ") || undefined,
    onChange: p.pick ?? ((o: string) => p.onChange(p.path, o)),
  };

  return (
    <div>
      {widget === "select" ? (
        <label id={labelId} htmlFor={id} className="text-sm font-medium">
          {p.label}
        </label>
      ) : (
        <div id={labelId} className="text-sm font-medium">
          {p.label}
        </div>
      )}
      {hint?.help && (
        <p id={helpId} className="mt-0.5 text-[13px] text-gray-900">
          {hint.help}
        </p>
      )}
      <div className="mt-3">
        {widget === "select" ? (
          <NativeSelect id={id} {...common} value={current ?? ""} />
        ) : widget === "radio-cards" ? (
          <RadioCards labelledBy={labelId} {...common} />
        ) : (
          <Segmented labelledBy={labelId} {...common} />
        )}
      </div>
      {error && (
        <p id={errorId} className="mt-2 text-[13px] text-red">
          {error}
        </p>
      )}
      {p.children}
    </div>
  );
}

/** Starting values for a newly picked list item, by kind (the schema has no defaults for them). */
const ITEM_DEFAULTS: Record<string, Record<string, unknown>> = {
  set_weight: { weight_pct: 50 },
  pause: { duration_ms: 30_000 },
};
const ITEM_HINTS: Record<string, FieldHint> = {
  weight_pct: { label: "Traffic share (%)" },
  duration_ms: {
    label: "Pause",
    unit: "ms",
    help: "Tick No limit to wait for a manual promotion, which never comes in a run.",
  },
};

/** An ordered list of items tagged by `kind` (canary steps): pick a kind, edit, remove or add. */
function KindList(p: SchemaFieldProps & { label: string; help?: string; branches: JsonSchema[] }) {
  const id = useId();
  const list = (Array.isArray(p.value) ? p.value : []) as { kind?: string }[];
  const kinds = p.branches.map(kindOf);
  const one = p.label.toLowerCase().replace(/s$/, "");
  const hints = {
    ...p.hints,
    ...Object.fromEntries(Object.entries(ITEM_HINTS).map(([k, h]) => [`${p.hintKey}.${k}`, h])),
  };
  const put = (next: unknown[]) => p.onChange(p.path, next);
  const fresh = (kind: string) => ({ kind, ...ITEM_DEFAULTS[kind] });
  return (
    <fieldset
      className="m-0 min-w-0 border-0 p-0"
      aria-describedby={p.help ? `${id}-help` : undefined}
    >
      <legend className="p-0 text-sm font-medium">{p.label}</legend>
      {p.help && (
        <p id={`${id}-help`} className="mt-0.5 text-[13px] text-gray-900">
          {p.help}
        </p>
      )}
      <ol className="mt-3 flex list-none flex-col gap-3 p-0">
        {list.map((item, i) => {
          const branch = p.branches.find((b) => kindOf(b) === item.kind);
          const fields = Object.entries(
            (branch?.properties ?? {}) as Record<string, JsonSchema>,
          ).filter(([name]) => name !== "kind");
          return (
            // biome-ignore lint/suspicious/noArrayIndexKey: steps are positional and have no identity
            <li key={i} className="flex flex-col gap-1 rounded-md p-3 shadow-[var(--line)]">
              <div className="flex items-center gap-2">
                <NativeSelect
                  id={`${id}-${i}`}
                  aria-label={`${p.label.replace(/s$/, "")} ${i + 1} type`}
                  value={item.kind ?? ""}
                  options={kinds.map((k) => ({ value: k, label: k }))}
                  disabled={p.disabled}
                  onChange={(k) => put(list.map((x, j) => (j === i ? fresh(k) : x)))}
                />
                <Button
                  variant="outline"
                  disabled={p.disabled}
                  aria-label={`Remove ${one} ${i + 1}`}
                  onClick={() => put(list.filter((_, j) => j !== i))}
                >
                  Remove
                </Button>
              </div>
              {fields.map(([name, sub]) => (
                <SchemaField
                  key={name}
                  {...p}
                  hints={hints}
                  schema={sub}
                  value={(item as Record<string, unknown>)[name]}
                  path={[...p.path, i, name]}
                  hintKey={`${p.hintKey}.${name}`}
                  optional={!((branch?.required as string[] | undefined) ?? []).includes(name)}
                />
              ))}
            </li>
          );
        })}
      </ol>
      <Button
        className="mt-3"
        variant="outline"
        disabled={p.disabled}
        onClick={() => put([...list, fresh(kinds[0])])}
      >
        Add {one}
      </Button>
    </fieldset>
  );
}
