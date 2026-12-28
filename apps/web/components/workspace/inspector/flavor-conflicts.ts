import type { BoxSpec } from "@failcraft/schema-ts";
import {
  BOX_HINTS,
  type BoxKind,
  STRATEGY_LABEL,
  supportedIsolationsFor,
  supportedStrategiesFor,
} from "@failcraft/sim-flashsale-ui";

const words = (s: string) => s.replaceAll("_", " ");

/** Options a new flavour rules out: the first valid one replaces each, with a one-line note. */
export function flavorConflicts(
  box: BoxSpec,
  value: string | { kind: string },
): { fixes: [name: "isolation" | "strategy", value: unknown][]; notes: string[] } {
  const flavor = typeof value === "string" ? value : value.kind;
  const next = { ...box, flavor: value } as BoxSpec;
  const name = BOX_HINTS[box.kind as BoxKind].flavor?.options?.[flavor]?.label ?? words(flavor);
  const fixes: [name: "isolation" | "strategy", value: unknown][] = [];
  const notes: string[] = [];
  const iso = "isolation" in box ? (box.isolation as string) : undefined;
  const isos = supportedIsolationsFor(next);
  if (iso && isos.length > 0 && !isos.includes(iso)) {
    fixes.push(["isolation", isos[0]]);
    notes.push(`Isolation reset to ${words(isos[0])}: ${name} doesn't support ${words(iso)}.`);
  }
  const strat = "strategy" in box ? (box.strategy as { kind: string }).kind : undefined;
  const strats = supportedStrategiesFor(next);
  if (strat && strats.length > 0 && !strats.includes(strat)) {
    const k = strats[0];
    const defaults = (
      BOX_HINTS[box.kind as BoxKind].strategy?.variantDefaults as Record<string, object> | undefined
    )?.[k];
    fixes.push(["strategy", { kind: k, ...defaults }]);
    notes.push(
      `Strategy reset to ${STRATEGY_LABEL[k] ?? words(k)}: ${name} doesn't support ${STRATEGY_LABEL[strat] ?? words(strat)}.`,
    );
  }
  return { fixes, notes };
}
