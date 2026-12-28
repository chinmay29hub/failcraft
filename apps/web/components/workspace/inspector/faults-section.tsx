"use client";

import type { Fault, FaultKind } from "@failcraft/schema-ts";
import { type JsonSchema, resolve, SCENARIO_HINTS } from "@failcraft/sim-flashsale-ui";
import { useId } from "react";
import { Button } from "@/components/ui/button";
import { kindBranches, type Path, SchemaField, type SchemaFieldProps } from "./schema-field";
import { NativeSelect } from "./widgets";

type Kind = FaultKind["kind"];
type Base = Pick<SchemaFieldProps, "disabled" | "onChange">;

const STORE_ROLES = ["stock_store", "order_store", "payment_provider", "ratelimit_backend"];
/** Roles each kind may target; mirrors FAULT_TABLE in validate.rs (the engine still validates on Run). */
const ROLES: Record<Kind, string[]> = {
  failover: ["stock_store"],
  partition: ["stock_store"],
  restart: [...STORE_ROLES, "queue_consumer"],
  latency: STORE_ROLES,
  down: STORE_ROLES,
  pause: STORE_ROLES,
  kill: STORE_ROLES,
};
const KIND_DEFAULTS: Record<Kind, object> = {
  failover: {},
  latency: { latency_ms: 200, duration_ms: 5000 },
  down: { duration_ms: 5000 },
  partition: { duration_ms: 5000 },
  pause: { duration_ms: 5000 },
  kill: { duration_ms: 5000 },
  restart: { duration_ms: 5000 },
};

/** The fault's kind with its fresh defaults, and a target that kind can hit. */
export function withKind(f: Fault, kind: Kind): Fault {
  const target = ROLES[kind].includes(f.target) ? f.target : (ROLES[kind][0] as Fault["target"]);
  return { ...f, target, kind: { kind, ...KIND_DEFAULTS[kind] } as FaultKind };
}

export function FaultsSection({
  faults,
  schema,
  base,
}: {
  faults: Fault[];
  schema: JsonSchema;
  base: Base;
}) {
  const id = useId();
  const items = resolve((resolve(schema).items ?? {}) as JsonSchema);
  const props = items.properties as Record<string, JsonSchema>;
  const branches = kindBranches(resolve(props.kind)) ?? [];
  const names = branches.map((b) => (b.properties as Record<string, { const: string }>).kind.const);
  const path: Path = ["params", "scenario", "faults"];
  const put = (next: Fault[]) => base.onChange(path, next);
  const hints = {
    ...SCENARIO_HINTS,
    "faults.0.kind.duration_ms": { label: "Duration", unit: "ms" as const },
    "faults.0.kind.latency_ms": { label: "Added latency", unit: "ms" as const },
    "faults.0.kind.jitter_ms": { label: "Jitter", unit: "ms" as const },
  };
  return (
    <>
      <ol className="flex list-none flex-col gap-3 p-0">
        {faults.map((f, i) => {
          const branch = branches.find(
            (b) =>
              (b.properties as never as Record<string, { const: string }>).kind.const ===
              f.kind.kind,
          );
          const fields = Object.entries(
            (branch?.properties ?? {}) as Record<string, JsonSchema>,
          ).filter(([n]) => n !== "kind");
          return (
            // biome-ignore lint/suspicious/noArrayIndexKey: faults are positional and have no identity
            <li key={i} className="flex flex-col gap-1 rounded-md p-3 shadow-[var(--line)]">
              <div className="flex items-center gap-2">
                <NativeSelect
                  id={`${id}-${i}`}
                  aria-label={`Fault ${i + 1} type`}
                  value={f.kind.kind}
                  options={names.map((k) => ({ value: k, label: k }))}
                  disabled={base.disabled}
                  onChange={(k) =>
                    put(faults.map((x, j) => (j === i ? withKind(x, k as Kind) : x)))
                  }
                />
                <Button
                  variant="outline"
                  disabled={base.disabled}
                  aria-label={`Remove fault ${i + 1}`}
                  onClick={() => put(faults.filter((_, j) => j !== i))}
                >
                  Remove
                </Button>
              </div>
              <SchemaField
                {...base}
                schema={props.at_ms}
                value={f.at_ms}
                path={[...path, i, "at_ms"]}
                hintKey="faults.0.at_ms"
                hints={hints}
              />
              <SchemaField
                {...base}
                schema={props.target}
                value={f.target}
                path={[...path, i, "target"]}
                hintKey="faults.0.target"
                hints={hints}
                filterOptions={(_, o) => o.filter((r) => ROLES[f.kind.kind].includes(r))}
              />
              {fields.map(([name, sub]) => (
                <SchemaField
                  key={name}
                  {...base}
                  schema={sub}
                  value={(f.kind as Record<string, unknown>)[name]}
                  path={[...path, i, "kind", name]}
                  hintKey={`faults.0.kind.${name}`}
                  hints={hints}
                  optional={!((branch?.required as string[] | undefined) ?? []).includes(name)}
                />
              ))}
            </li>
          );
        })}
      </ol>
      <Button
        variant="outline"
        disabled={base.disabled}
        onClick={() =>
          put([
            ...faults,
            withKind(
              { at_ms: 1000, target: "stock_store", kind: { kind: "down" } } as Fault,
              "down",
            ),
          ])
        }
      >
        Add fault
      </Button>
    </>
  );
}
