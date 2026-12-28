"use client";

import { RadioGroup } from "radix-ui";
import { useId, useState } from "react";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/utils";
import type { Parsed } from "@/lib/workspace/units";

export interface Opt {
  value: string;
  label: string;
  help?: string;
  /** NativeSelect only: consecutive options with the same group share an <optgroup>. */
  group?: string;
}

interface ChoiceProps {
  /** Id of the element that names the group. */
  labelledBy: string;
  describedBy?: string;
  invalid?: boolean;
  value: string | undefined;
  options: Opt[];
  onChange(value: string): void;
  disabled?: boolean;
}

/** One radio card per option: title and a help line (the mockup's `.radio`). */
export function RadioCards(p: ChoiceProps) {
  return (
    <RadioGroup.Root
      aria-labelledby={p.labelledBy}
      aria-describedby={p.describedBy}
      aria-invalid={p.invalid || undefined}
      value={p.value ?? ""}
      onValueChange={p.onChange}
      disabled={p.disabled}
      className="flex flex-col gap-2"
    >
      {p.options.map((o) => (
        <RadioGroup.Item
          key={o.value}
          value={o.value}
          className={cn(
            "group flex cursor-pointer gap-3 rounded-lg px-3.5 py-3 text-left shadow-[var(--line)] hover:bg-gray-100",
            "data-[state=checked]:bg-accent-bg data-[state=checked]:shadow-[0_0_0_1px_var(--accent-line)]",
            "disabled:cursor-not-allowed disabled:opacity-50",
          )}
        >
          <span
            aria-hidden="true"
            className="relative mt-0.5 size-4 flex-none rounded-full shadow-[0_0_0_1px_var(--gray-600)] group-data-[state=checked]:shadow-[0_0_0_1px_var(--accent)]"
          >
            <span className="absolute inset-1 hidden rounded-full bg-accent group-data-[state=checked]:block" />
          </span>
          <span className="block">
            <span className="block text-sm font-medium">{o.label}</span>
            {o.help && <span className="mt-0.5 block text-[13px] text-gray-900">{o.help}</span>}
          </span>
        </RadioGroup.Item>
      ))}
    </RadioGroup.Root>
  );
}

/** Joined buttons, one per option (the mockup's `.seg`). */
export function Segmented(p: ChoiceProps) {
  return (
    <RadioGroup.Root
      aria-labelledby={p.labelledBy}
      aria-describedby={p.describedBy}
      aria-invalid={p.invalid || undefined}
      value={p.value ?? ""}
      onValueChange={p.onChange}
      disabled={p.disabled}
      className="flex flex-wrap gap-1"
    >
      {p.options.map((o) => (
        <RadioGroup.Item
          key={o.value}
          value={o.value}
          className={cn(
            "min-h-9 flex-1 cursor-pointer rounded-md px-2 py-1 text-center text-sm leading-4 text-gray-900 shadow-[var(--line)] hover:bg-gray-100",
            "data-[state=checked]:bg-gray-200 data-[state=checked]:text-gray-1000",
            "disabled:cursor-not-allowed disabled:opacity-50",
          )}
        >
          {o.label}
        </RadioGroup.Item>
      ))}
    </RadioGroup.Root>
  );
}

/** Options split into runs by `group`, in order (an ungrouped run has group undefined). */
function groupOptions(options: Opt[]): [string | undefined, Opt[]][] {
  const out: [string | undefined, Opt[]][] = [];
  for (const o of options) {
    const last = out[out.length - 1];
    if (last && last[0] === o.group) last[1].push(o);
    else out.push([o.group, [o]]);
  }
  return out;
}

/** A 40px outline `<select>`; the caller supplies the `<label htmlFor={id}>`. */
export function NativeSelect(p: {
  id: string;
  value: string;
  options: Opt[];
  onChange(value: string): void;
  disabled?: boolean;
  invalid?: boolean;
  describedBy?: string;
  "aria-label"?: string;
  className?: string;
}) {
  return (
    <select
      id={p.id}
      value={p.value}
      disabled={p.disabled}
      aria-label={p["aria-label"]}
      aria-invalid={p.invalid || undefined}
      aria-describedby={p.describedBy}
      onChange={(e) => p.onChange(e.target.value)}
      className={cn(
        "h-10 w-full rounded-md bg-bg-100 px-3 text-sm text-gray-1000 shadow-[var(--line)] disabled:cursor-not-allowed disabled:opacity-50",
        p.className,
      )}
    >
      {groupOptions(p.options).map(([group, opts]) => {
        const items = opts.map((o) => (
          <option key={o.value} value={o.value}>
            {o.label}
          </option>
        ));
        return group ? (
          <optgroup key={group} label={group}>
            {items}
          </optgroup>
        ) : (
          items
        );
      })}
    </select>
  );
}

/** A label, optional help and a switch on one row (the mockup's `.sw`). */
export function SwitchField(p: {
  label: string;
  help?: string;
  checked: boolean;
  onChange(on: boolean): void;
  disabled?: boolean;
}) {
  const id = useId();
  const helpId = `${id}-help`;
  return (
    <div>
      <div className="flex min-h-9 items-center justify-between gap-3">
        <label htmlFor={id} className="text-sm">
          {p.label}
        </label>
        <Switch
          id={id}
          checked={p.checked}
          onCheckedChange={p.onChange}
          disabled={p.disabled}
          aria-describedby={p.help ? helpId : undefined}
        />
      </div>
      {p.help && (
        <p id={helpId} className="text-[13px] text-gray-900">
          {p.help}
        </p>
      )}
    </div>
  );
}

/**
 * A text input that keeps what the user typed and commits only a valid parse. A bad entry shows
 * its error and leaves the stored value alone. `value` is the stored value; when it changes from
 * outside, the text follows it unless it already parses to it.
 */
export function NumberField(p: {
  label: string;
  value: number | null;
  onCommit(value: number | null): void;
  parse(text: string): Parsed;
  format?(n: number): string;
  unit?: string;
  help?: string;
  disabled?: boolean;
  /** Adds a "No limit" checkbox that writes `null`; unticking writes `restoreTo`. */
  nullable?: { restoreTo: number };
}) {
  const id = useId();
  const fmt = p.format ?? String;
  const [text, setText] = useState(p.value === null ? "" : fmt(p.value));
  const [error, setError] = useState<string>();
  /** Why the last entry was thrown away on blur; the field shows the kept value, so say what happened. */
  const [reverted, setReverted] = useState<string>();
  const [seen, setSeen] = useState(p.value);
  if (seen !== p.value) {
    setSeen(p.value);
    const parsed = p.parse(text);
    if (p.value !== null && !("value" in parsed && parsed.value === p.value)) {
      setText(fmt(p.value));
      setError(undefined);
    }
  }
  const noLimit = p.value === null;
  const helpId = `${id}-help`;
  const errorId = `${id}-error`;
  const describedBy = [p.help && helpId, error && errorId].filter(Boolean).join(" ") || undefined;

  const edit = (next: string) => {
    setReverted(undefined);
    setText(next);
    const parsed = p.parse(next);
    if ("error" in parsed) {
      setError(parsed.error);
    } else {
      setError(undefined);
      p.onCommit(parsed.value);
    }
  };

  return (
    <div>
      <div className="flex min-h-9 items-center justify-between gap-3">
        <label htmlFor={id} className="text-sm">
          {p.label}
        </label>
        <span className="flex items-center gap-2">
          <input
            id={id}
            type="text"
            inputMode="decimal"
            autoComplete="off"
            spellCheck={false}
            value={noLimit ? "" : text}
            disabled={p.disabled || noLimit}
            aria-invalid={error ? true : undefined}
            aria-describedby={describedBy}
            onChange={(e) => edit(e.target.value)}
            onBlur={() => {
              // Never leave on screen a number the design does not hold.
              if (error && p.value !== null) {
                setReverted(`${error} Kept ${fmt(p.value)}.`);
                setText(fmt(p.value));
                setError(undefined);
              }
            }}
            className={cn(
              "h-9 w-28 rounded-md bg-bg-100 px-2.5 text-right font-mono text-sm tabular-nums shadow-[var(--line)] disabled:cursor-not-allowed disabled:opacity-50",
              error && "shadow-[0_0_0_1px_var(--red-line)]",
            )}
          />
          {p.unit && <span className="w-6 font-mono text-[13px] text-gray-900">{p.unit}</span>}
        </span>
      </div>
      {p.help && (
        <p id={helpId} className="text-[13px] text-gray-900">
          {p.help}
        </p>
      )}
      {p.nullable && (
        <label className="mt-1 flex items-center gap-2 text-[13px] text-gray-900">
          <input
            type="checkbox"
            checked={noLimit}
            disabled={p.disabled}
            onChange={(e) => {
              setError(undefined);
              p.onCommit(e.target.checked ? null : (p.nullable?.restoreTo ?? 1));
            }}
            className="size-4 accent-[var(--accent)]"
          />
          No limit
        </label>
      )}
      {(error ?? reverted) && (
        <p id={errorId} className="mt-1 text-[13px] text-red">
          {error ?? reverted}
        </p>
      )}
    </div>
  );
}
