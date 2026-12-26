"use client";

import type { RunRequest } from "@failcraft/schema-ts";
import { SWEEP_METRICS, sweepFields } from "@failcraft/sim-flashsale-ui";
import { Check, OctagonX, TriangleAlert } from "lucide-react";
import { type RefObject, useEffect, useMemo, useState } from "react";
import { type StoreApi, useStore } from "zustand";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { newEngineClient } from "@/lib/engine";
import { createExperimentStore, type ExperimentState } from "@/lib/experiments/store";
import {
  buildPoints,
  defaultDraft,
  parseAxis,
  pickField,
  SweepError,
} from "@/lib/experiments/sweep";
import { sameInputs, toRunRequest } from "@/lib/workspace/doc";
import type { EngineStatus } from "@/lib/workspace/run-controller";
import { AxisEditor } from "./axis-editor";
import { SweepResults } from "./sweep-results";

type Props = {
  checkEngine(): Promise<EngineStatus>;
  onOpenPoint(request: RunRequest, label: string): void;
};

/** The drafts as they would run: `"<n> points"`, or the first problem. */
function usePreview(store: StoreApi<ExperimentState>) {
  const drafts = useStore(store, (s) => s.drafts);
  const request = useWorkspace((s) => s.doc.request);
  const fields = useMemo(() => sweepFields(request), [request]);
  const preview = useMemo(() => {
    if (drafts.length === 0) return null;
    try {
      const n = buildPoints(
        request,
        drafts.map((d) => parseAxis(d, fields)),
      ).length;
      return { ok: true as const, text: `${n} points` };
    } catch (e) {
      if (!(e instanceof SweepError)) throw e;
      return { ok: false as const, text: e.message };
    }
  }, [drafts, fields, request]);
  return { drafts, fields, preview };
}

export function ExperimentsTab({
  store,
  checkEngine,
  onOpenPoint,
}: Props & {
  store: StoreApi<ExperimentState>;
}) {
  const ws = useWorkspaceStore();
  const doc = useWorkspace((s) => s.doc);
  const needsRerun = useWorkspace((s) => s.notice?.action === "rerun-current");
  const { drafts, fields, preview } = usePreview(store);
  const s = useStore(store);
  const [engine, setEngine] = useState<EngineStatus>({ ok: "pending" });
  useEffect(() => {
    let live = true;
    checkEngine().then((e) => live && setEngine(e));
    return () => {
      live = false;
    };
  }, [checkEngine]);

  const running = s.status === "running";
  const reason = needsRerun
    ? "Confirm the engine in the Workspace tab."
    : drafts.length === 0
      ? "Add a parameter to sweep."
      : !preview?.ok
        ? "Fix the parameters above."
        : engine.ok === "pending"
          ? "Starting engine…"
          : engine.ok === false
            ? engine.reason
            : null;
  const finished = s.results.filter(Boolean).length;
  const failed = s.results.filter((r) => r?.status === "error").length;
  const stale = s.base !== undefined && !sameInputs(s.base, doc.request);

  const run = async () => {
    if (ws.getState().notice?.action === "rerun-current") return;
    const status = await checkEngine();
    setEngine(status);
    if (status.ok !== true) return;
    const state = ws.getState();
    if (state.engineVersion !== status.version || state.notice?.action === "rerun-current") return;
    const current = toRunRequest(state.doc);
    store.getState().start(current, sweepFields(current), state.engineVersion);
  };

  return (
    <div className="flex flex-col">
      <h1 className="text-xl font-semibold tracking-[-0.4px]">Experiments</h1>
      <p className="mt-2 max-w-[720px] text-base leading-6 text-gray-900">
        Sweep one or two parameters across a range and chart the results. Every point uses the
        design's seed, so points differ only in the swept values.
      </p>

      <Card className="mt-8 grid gap-4 p-6">
        <h2 className="text-base font-semibold">Parameters</h2>
        {drafts.map((d, i) => (
          <AxisEditor
            // biome-ignore lint/suspicious/noArrayIndexKey: an axis is its position (1 or 2)
            key={i}
            index={i}
            draft={d}
            fields={fields}
            onChange={(patch) => {
              const f = patch.fieldId && fields.find((x) => x.id === patch.fieldId);
              store.getState().setDraft(i, f ? defaultDraft(f) : patch);
            }}
            onRemove={() => store.getState().removeAxis(i)}
          />
        ))}
        <div className="flex flex-wrap items-center gap-3">
          <Button
            variant="outline"
            disabled={drafts.length >= 2 || fields.length === 0}
            onClick={() => {
              const next = pickField(fields, new Set(drafts.map((d) => d.fieldId)));
              if (next) store.getState().addAxis(next);
            }}
          >
            Add parameter
          </Button>
          {preview?.ok && (
            <span className="font-mono text-sm tabular-nums text-gray-900">{preview.text}</span>
          )}
          {preview && !preview.ok && (
            <p role="alert" className="inline-flex items-center gap-1.5 text-sm text-red">
              <OctagonX aria-hidden="true" className="size-4 shrink-0" />
              {preview.text}
            </p>
          )}
        </div>

        <fieldset className="grid gap-2">
          <legend className="mb-2 text-xs font-medium text-gray-900">Metrics</legend>
          <div className="flex flex-wrap gap-2">
            {SWEEP_METRICS.map((m) => {
              const on = s.metrics.includes(m.id);
              return (
                <Button
                  key={m.id}
                  variant="outline"
                  size="sm"
                  aria-pressed={on}
                  className={
                    on
                      ? "bg-accent-bg text-gray-1000 shadow-[0_0_0_1px_var(--accent-line)]"
                      : "text-gray-900"
                  }
                  onClick={() => store.getState().toggleMetric(m.id)}
                >
                  {on && <Check aria-hidden="true" />}
                  {m.label}
                </Button>
              );
            })}
          </div>
        </fieldset>

        <div className="flex flex-wrap items-center gap-3">
          {running ? (
            <Button variant="outline" onClick={() => store.getState().cancel()}>
              Stop
            </Button>
          ) : (
            <Button
              disabled={reason !== null}
              aria-describedby={reason ? "sweep-reason" : undefined}
              onClick={run}
            >
              Run sweep
            </Button>
          )}
          {!running && reason && (
            <span id="sweep-reason" className="text-sm text-gray-900">
              {reason}
            </span>
          )}
          {running && (
            <span className="font-mono text-sm tabular-nums text-gray-900">
              {finished} of {s.points.length} points · {s.workers}{" "}
              {s.workers === 1 ? "worker" : "workers"}
            </span>
          )}
          {s.status === "done" && (
            <p role="status" className="text-sm">
              Sweep finished: {s.points.length} points, {failed} failed
            </p>
          )}
          {s.status === "cancelled" && (
            <p role="status" className="text-sm">
              Sweep stopped: {finished} of {s.points.length} points
            </p>
          )}
          {s.error && (
            <p role="alert" className="inline-flex items-center gap-1.5 text-sm text-red">
              <OctagonX aria-hidden="true" className="size-4 shrink-0" />
              {s.error}
            </p>
          )}
        </div>
      </Card>

      {stale && (
        <p className="mt-6 flex items-center gap-2 rounded-xl bg-bg-100 px-4 py-3 text-sm shadow-[var(--line)]">
          <TriangleAlert aria-hidden="true" className="size-4 shrink-0 text-amber" />
          The design changed after this sweep. These results describe the design as it was.
        </p>
      )}

      {s.base && s.points.length > 0 && (
        <SweepResults
          name={doc.name}
          base={s.base}
          axes={s.axes}
          points={s.points}
          results={s.results}
          metrics={s.metrics}
          running={running}
          onOpenPoint={onOpenPoint}
        />
      )}
    </div>
  );
}

/**
 * The lazily loaded panel (P10-6): the store lives in the workspace's ref, so a sweep keeps
 * running across tab switches, but is created only once this chunk loads.
 */
export default function ExperimentsPanel({
  holder,
  ...props
}: Props & { holder: RefObject<StoreApi<ExperimentState> | null> }) {
  const request = useWorkspace((s) => s.doc.request);
  holder.current ??= createExperimentStore({
    newClient: newEngineClient,
    hardwareConcurrency: () => navigator.hardwareConcurrency,
  });
  const store = holder.current;
  // Start on a parameter that matters instead of an empty form.
  useEffect(() => {
    const first = pickField(sweepFields(request));
    if (first && store.getState().drafts.length === 0) store.getState().addAxis(first);
  }, [request, store]);
  return <ExperimentsTab store={store} {...props} />;
}
