import type { FlashSaleParams } from "@failcraft/schema-ts";
import { parseSummary, STRATEGY_LABEL } from "@failcraft/sim-flashsale-ui";
import type { RunMeta } from "./storage";

/** Oversold count and inventory strategy of a stored run, for list rows; null when unknown. */
export function runFacts(r: RunMeta): { oversold: number | null; strategy: string | null } {
  const s = r.summary.sim_summary == null ? null : parseSummary(r.summary.sim_summary);
  const raw = s?.checks.find((c) => c.id === "oversold")?.value;
  // Flow-engine values are fractional; floor like `fmtCount` so every tab shows the same integer.
  const oversold = raw == null ? null : Math.floor(raw);
  const boxes = (r.doc.request.params as FlashSaleParams).design?.boxes ?? [];
  const kind = boxes
    .map((b) => (b as { strategy?: { kind?: string } }).strategy?.kind)
    .find((k) => k !== undefined);
  return { oversold, strategy: kind ? (STRATEGY_LABEL[kind] ?? kind) : null };
}

/** Row text such as "3 oversold, Naive read-modify-write". */
export function runBlurb(r: RunMeta): string {
  const { oversold, strategy } = runFacts(r);
  return [oversold === null ? null : `${oversold} oversold`, strategy].filter(Boolean).join(", ");
}

/** Newest run plus the newest one with a different strategy (else the second newest). */
export function defaultPair(runs: RunMeta[]): string[] {
  if (runs.length < 2) return runs.map((r) => r.id);
  const first = runFacts(runs[0]).strategy;
  const other = runs.slice(1).find((r) => runFacts(r).strategy !== first) ?? runs[1];
  return [runs[0].id, other.id];
}
