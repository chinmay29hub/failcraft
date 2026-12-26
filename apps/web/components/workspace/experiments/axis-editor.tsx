"use client";

import { type AxisValue, fmtAxisValue, type SweepField } from "@failcraft/sim-flashsale-ui";
import { useId } from "react";
import { Button } from "@/components/ui/button";
import type { AxisDraft } from "@/lib/experiments/sweep";

const INPUT = "h-10 w-full rounded-md bg-bg-100 px-3 text-sm text-gray-1000 shadow-[var(--line)]";
const LABEL = "text-xs font-medium text-gray-900";

/** One swept parameter: which field, then its range (numbers) or its values (choices). */
export function AxisEditor({
  index,
  draft,
  fields,
  onChange,
  onRemove,
}: {
  index: number;
  draft: AxisDraft;
  fields: SweepField[];
  onChange(patch: Partial<AxisDraft>): void;
  onRemove(): void;
}) {
  const id = useId();
  const field = fields.find((f) => f.id === draft.fieldId);
  const groups = [...new Set(fields.map((f) => f.group))];
  const toggle = (v: AxisValue) =>
    onChange({
      values: draft.values.includes(v) ? draft.values.filter((x) => x !== v) : [...draft.values, v],
    });
  return (
    <div className="grid gap-3 rounded-lg p-4 shadow-[var(--line)] md:grid-cols-[minmax(0,1fr)_minmax(0,1.4fr)_auto] md:items-end">
      <div className="grid gap-1.5">
        <label htmlFor={`${id}-field`} className={LABEL}>
          Parameter {index + 1}
        </label>
        <select
          id={`${id}-field`}
          name={`parameter-${index + 1}`}
          className={INPUT}
          value={draft.fieldId}
          onChange={(e) => onChange({ fieldId: e.target.value })}
        >
          {!field && <option value={draft.fieldId}>Pick a parameter</option>}
          {groups.map((g) => (
            <optgroup key={g} label={g}>
              {fields
                .filter((f) => f.group === g)
                .map((f) => (
                  <option key={f.id} value={f.id}>
                    {f.label}
                  </option>
                ))}
            </optgroup>
          ))}
        </select>
      </div>
      {field?.type === "enum" ? (
        <fieldset className="flex flex-wrap gap-x-4 gap-y-2">
          <legend className={`${LABEL} mb-1.5`}>Values</legend>
          {field.options?.map((o) => (
            <label key={String(o.value)} className="inline-flex items-center gap-2 text-sm">
              <input
                type="checkbox"
                name={`parameter-${index + 1}-values`}
                value={String(o.value)}
                className="size-4 shrink-0 accent-[var(--accent)]"
                checked={draft.values.includes(o.value)}
                onChange={() => toggle(o.value)}
              />
              {fmtAxisValue(field, o.value)}
            </label>
          ))}
          {field.note && <p className="w-full text-xs text-gray-900">Not offered: {field.note}.</p>}
        </fieldset>
      ) : field ? (
        <div className="grid grid-cols-3 gap-3">
          {(["from", "to", "steps"] as const).map((k) => (
            <div key={k} className="grid gap-1.5">
              <label htmlFor={`${id}-${k}`} className={LABEL}>
                {k === "from" ? "From" : k === "to" ? "To" : "Steps"}
              </label>
              <input
                id={`${id}-${k}`}
                name={`parameter-${index + 1}-${k}`}
                autoComplete="off"
                type="number"
                inputMode={k === "steps" || field.type === "int" ? "numeric" : "decimal"}
                step={k === "steps" || field.type === "int" ? 1 : "any"}
                className={`${INPUT} font-mono tabular-nums`}
                value={draft[k]}
                onChange={(e) => onChange({ [k]: e.target.value })}
              />
            </div>
          ))}
        </div>
      ) : (
        <div />
      )}
      <Button
        variant="outline"
        size="sm"
        className="justify-self-start text-red hover:bg-red-bg"
        aria-label={`Remove ${index === 0 ? "first" : "second"} parameter`}
        onClick={onRemove}
      >
        Remove
      </Button>
    </div>
  );
}
