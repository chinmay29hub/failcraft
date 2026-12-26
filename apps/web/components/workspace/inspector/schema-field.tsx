"use client";

import type { Dist } from "@failcraft/schema-ts";
import { type FieldHint, type JsonSchema, resolve } from "@failcraft/sim-flashsale-ui";
import { useId } from "react";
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

const stringEnum = (s: JsonSchema): string[] | null =>
  s.type === "string" && Array.isArray(s.enum) ? (s.enum as string[]) : null;

/** True for the fields the inspector gives their own section: choices, unions and objects. */
export function isSectionField(schema: JsonSchema): boolean {
  if (schema.$ref === DIST_REF) return false;
  const s = resolve(schema);
  return stringEnum(s) !== null || kindBranches(s) !== null || s.type === "object";
}

const hasType = (s: JsonSchema, t: string): boolean =>
  s.type === t || (Array.isArray(s.type) && s.type.includes(t));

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
  const s = resolve(schema);

  const choices = stringEnum(s);
  if (choices) {
    return (
      <Choice {...props} hint={hint} label={label} options={choices} current={value as string} />
    );
  }

  const branches = kindBranches(s);
  if (branches) {
    const current = (value as { kind?: string } | undefined)?.kind;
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
    const { min, max } = schemaBounds(s);
    const nullable = hasType(s, "null");
    return (
      <NumberField
        label={label}
        help={hint?.help}
        unit={hint?.unit ?? (lastKey(hintKey).endsWith("_ms") ? "ms" : undefined)}
        value={typeof value === "number" ? value : null}
        parse={(t) => (integer ? parseIntField(t, min, max) : parseNumberField(t, min, max))}
        nullable={nullable ? { restoreTo: Math.max(min ?? 0, 1) } : undefined}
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
            />
          ))}
        </div>
      </fieldset>
    );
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
