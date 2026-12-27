import type { RunMode, RunRequest } from "@failcraft/schema-ts";
import { type CompareInput, MODE_LABEL } from "@failcraft/sim-flashsale-ui";
import { canonical } from "./doc";
import { params } from "./load";
import { modeOf, type RunRecord } from "./storage";

export const RUN_LABELS = ["A", "B", "C", "D"] as const;

export interface CompareRun extends CompareInput {
  label: (typeof RUN_LABELS)[number];
  id: string;
  name: string;
  mode: RunMode;
  request: RunRequest;
  createdAt: number;
}

/** Oldest first, labelled A–D; throws Error("compare needs 2 to 4 runs") outside that range. */
export function toCompareRuns(recs: RunRecord[]): CompareRun[] {
  if (recs.length < 2 || recs.length > RUN_LABELS.length)
    throw new Error("compare needs 2 to 4 runs");
  return [...recs]
    .sort((a, b) => a.createdAt - b.createdAt)
    .map((r, i) => ({
      label: RUN_LABELS[i],
      id: r.id,
      name: r.name,
      mode: modeOf(r),
      request: r.doc.request,
      createdAt: r.createdAt,
      params: params(r.doc),
      summary: r.summary,
      buckets: r.buckets,
    }));
}

/** In this order: seeds, scenarios, engines, engine versions, run lengths. */
export function compareWarnings(runs: CompareRun[]): string[] {
  const [first, ...rest] = runs;
  const list = (f: (r: CompareRun) => string) => runs.map((r) => `${r.label} ${f(r)}`).join(", ");
  const differs = (f: (r: CompareRun) => string) => rest.some((r) => f(r) !== f(first));
  const seed = (r: CompareRun) => r.request.seed;
  const scenario = (r: CompareRun) => canonical(r.params.scenario);
  const mode = (r: CompareRun) => MODE_LABEL[r.mode];
  const engine = (r: CompareRun) => r.summary.engine_version;
  const length = (r: CompareRun) => `${r.request.duration_ms / 1000}s`;
  const out: string[] = [];
  if (differs(seed))
    out.push(
      `Seeds differ (${list(seed)}). Buyer behaviour is not identical, so part of each difference is noise.`,
    );
  const other = rest.filter((r) => scenario(r) !== scenario(first)).map((r) => r.label);
  if (other.length)
    out.push(
      `Scenarios differ: ${other.join(", ")} ${other.length === 1 ? "uses" : "use"} a different scenario from ${first.label}. Compare designs on the same scenario.`,
    );
  if (differs(mode))
    out.push(
      `Engines differ (${list(mode)}). Each engine computes results differently, so part of each difference comes from the engine.`,
    );
  if (differs(engine))
    out.push(
      `Engine versions differ (${list(engine)}). Results can change between engine versions.`,
    );
  if (differs(length))
    out.push(`Run lengths differ (${list(length)}). Totals cover different time spans.`);
  return out;
}
