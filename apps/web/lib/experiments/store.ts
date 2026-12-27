import type { EngineClient } from "@failcraft/engine-client";
import type { FlashSaleParams, RunRequest } from "@failcraft/schema-ts";
import { SWEEP_METRICS, type SweepField, type SweepMetricId } from "@failcraft/sim-flashsale-ui";
import { createStore, type StoreApi } from "zustand/vanilla";
import { type PointResult, poolSize, runPoints, type SweepRun } from "./pool";
import {
  type Axis,
  type AxisDraft,
  buildPoints,
  defaultDraft,
  type Point,
  parseAxis,
  SweepError,
} from "./sweep";

export type SweepStatus = "idle" | "running" | "done" | "cancelled";

export interface ExperimentState {
  drafts: AxisDraft[];
  metrics: SweepMetricId[];
  status: SweepStatus;
  /** The design the last sweep ran on, taken at Run sweep. */
  base?: RunRequest;
  axes: Axis[];
  points: Point[];
  results: (PointResult | undefined)[];
  workers: number;
  error: string | null;
  addAxis(field: SweepField): void;
  /** A new `fieldId` drops the old draft: the patch then starts from blank inputs. */
  setDraft(i: number, patch: Partial<AxisDraft>): void;
  removeAxis(i: number): void;
  toggleMetric(id: SweepMetricId): void;
  start(base: RunRequest, fields: SweepField[], engineVersion?: string): void;
  cancel(): void;
}

const MAX_AXES = 2;
const BLANK: AxisDraft = { fieldId: "", from: "", to: "", steps: "", values: [] };

/** P10-5: the largest exact buyer count, which caps the pool for heavy scenarios. */
const maxExactBuyers = (points: Point[]): number =>
  Math.max(
    0,
    ...points
      .filter((p) => p.request.engine === "exact")
      .map((p) => (p.request.params as FlashSaleParams).scenario.buyers.count),
  );

export function createExperimentStore(deps: {
  newClient: (version?: string) => EngineClient;
  hardwareConcurrency?: () => number | undefined;
}): StoreApi<ExperimentState> {
  let sweep: SweepRun | undefined;
  /** Bumped before each runPoints call, so its callbacks can tell a superseded sweep, even synchronously. */
  let generation = 0;
  let cancelled = false;
  return createStore<ExperimentState>()((set, get) => ({
    drafts: [],
    metrics: ["oversold", "p99_ns"],
    status: "idle",
    axes: [],
    points: [],
    results: [],
    workers: 0,
    error: null,
    addAxis(field) {
      const { drafts } = get();
      if (drafts.length < MAX_AXES) set({ drafts: [...drafts, defaultDraft(field)] });
    },
    setDraft(i, patch) {
      set({
        drafts: get().drafts.map((d, j) => {
          if (j !== i) return d;
          const fresh = patch.fieldId !== undefined && patch.fieldId !== d.fieldId;
          return { ...(fresh ? BLANK : d), ...patch };
        }),
      });
    },
    removeAxis(i) {
      set({ drafts: get().drafts.filter((_, j) => j !== i) });
    },
    toggleMetric(id) {
      const on = get().metrics;
      const next = on.includes(id) ? on.filter((m) => m !== id) : [...on, id];
      if (next.length === 0) return;
      // Charts follow the list's order, whatever order the toggles were pressed in.
      set({ metrics: SWEEP_METRICS.map((m) => m.id).filter((m) => next.includes(m)) });
    },
    start(base, fields, engineVersion) {
      if (get().status === "running") return;
      let axes: Axis[];
      let points: Point[];
      try {
        axes = get().drafts.map((d) => parseAxis(d, fields));
        points = buildPoints(base, axes);
      } catch (e) {
        if (e instanceof SweepError) return set({ error: e.message });
        throw e;
      }
      const workers = poolSize(points.length, deps.hardwareConcurrency?.(), maxExactBuyers(points));
      cancelled = false;
      set({
        status: "running",
        base,
        axes,
        points,
        results: points.map(() => undefined),
        workers,
        error: null,
      });
      const gen = ++generation;
      const run = runPoints(points, {
        size: workers,
        newClient: () => deps.newClient(engineVersion),
        onResult(i, r) {
          if (gen !== generation) return;
          const results = get().results.slice();
          results[i] = r;
          set({ results });
        },
      });
      sweep = run;
      run.done.then(() => {
        if (gen !== generation) return;
        sweep = undefined;
        set({ status: cancelled ? "cancelled" : "done" });
      });
    },
    cancel() {
      if (!sweep) return;
      cancelled = true;
      sweep.cancel();
    },
  }));
}
