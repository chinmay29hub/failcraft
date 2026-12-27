"use client";

import type { Dist } from "@failcraft/schema-ts";
import { useId } from "react";
import { formatNsAsMs, type Parsed, parseMsToNs, parseNumberField } from "@/lib/workspace/units";
import { NativeSelect, NumberField } from "./widgets";

const KINDS = [
  { value: "constant", label: "Constant" },
  { value: "uniform", label: "Uniform" },
  { value: "exponential", label: "Exponential" },
  { value: "log_normal", label: "Log-normal" },
];

/** The value a distribution is "about": switching kind starts from it. */
function representative(d: Dist): number {
  switch (d.kind) {
    case "constant":
      return d.ns;
    case "uniform":
      return Math.floor((d.min_ns + d.max_ns) / 2);
    case "exponential":
      return d.mean_ns;
    case "log_normal":
      return d.median_ns;
  }
}

function startOf(kind: string, r: number): Dist {
  switch (kind) {
    case "uniform":
      return { kind, min_ns: r, max_ns: r };
    case "exponential":
      return { kind, mean_ns: r };
    case "log_normal":
      return { kind, median_ns: r, sigma: 0.5 };
    default:
      return { kind: "constant", ns: r };
  }
}

/** Milliseconds text to ns, with `check` rejecting a value the distribution cannot take. */
const ms =
  (check?: (ns: number) => string | undefined) =>
  (text: string): Parsed => {
    if (text.trim() === "") return { error: "Enter a value." };
    const ns = parseMsToNs(text);
    if (ns === null) return { error: "Use milliseconds with up to 6 decimals." };
    const bad = check?.(ns);
    return bad ? { error: bad } : { value: ns };
  };

function MsField(p: {
  label: string;
  ns: number;
  onCommit(ns: number): void;
  check?: (ns: number) => string | undefined;
  disabled?: boolean;
}) {
  return (
    <NumberField
      label={p.label}
      value={p.ns}
      parse={ms(p.check)}
      format={formatNsAsMs}
      unit="ms"
      disabled={p.disabled}
      onCommit={(v) => p.onCommit(v as number)}
    />
  );
}

/** A duration distribution: a kind select and its parameters, entered in milliseconds. */
export function DistField(p: {
  value: Dist;
  onChange(value: Dist): void;
  label: string;
  disabled?: boolean;
}) {
  const kindId = useId();
  const { value: d, disabled } = p;
  return (
    <fieldset className="m-0 min-w-0 border-0 p-0">
      <legend className="mb-2 p-0 text-sm font-medium">{p.label}</legend>
      <label htmlFor={kindId} className="sr-only">
        Kind
      </label>
      <NativeSelect
        id={kindId}
        value={d.kind}
        options={KINDS}
        disabled={disabled}
        onChange={(k) => k !== d.kind && p.onChange(startOf(k, representative(d)))}
      />
      <div className="mt-1">
        {d.kind === "constant" && (
          <MsField
            label="Value"
            ns={d.ns}
            disabled={disabled}
            onCommit={(ns) => p.onChange({ kind: "constant", ns })}
          />
        )}
        {d.kind === "uniform" && (
          <>
            <MsField
              label="Min"
              ns={d.min_ns}
              disabled={disabled}
              check={(ns) => (ns > d.max_ns ? "Min must not exceed max." : undefined)}
              onCommit={(min_ns) => p.onChange({ ...d, min_ns })}
            />
            <MsField
              label="Max"
              ns={d.max_ns}
              disabled={disabled}
              check={(ns) => (ns < d.min_ns ? "Min must not exceed max." : undefined)}
              onCommit={(max_ns) => p.onChange({ ...d, max_ns })}
            />
          </>
        )}
        {d.kind === "exponential" && (
          <MsField
            label="Mean"
            ns={d.mean_ns}
            disabled={disabled}
            onCommit={(mean_ns) => p.onChange({ kind: "exponential", mean_ns })}
          />
        )}
        {d.kind === "log_normal" && (
          <>
            <MsField
              label="Median"
              ns={d.median_ns}
              disabled={disabled}
              onCommit={(median_ns) => p.onChange({ ...d, median_ns })}
            />
            <NumberField
              label="Sigma"
              value={d.sigma}
              parse={(t) => parseNumberField(t, 0)}
              disabled={disabled}
              onCommit={(sigma) => p.onChange({ ...d, sigma: sigma as number })}
            />
          </>
        )}
      </div>
    </fieldset>
  );
}
