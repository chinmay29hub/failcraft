"use client";

import type { Scenario } from "@failcraft/schema-ts";
import { ENGINE_LABEL, fmtCount, lede, PRESETS } from "@failcraft/sim-flashsale-ui";
import { Pause, Play, Redo2, Undo2 } from "lucide-react";
import { useEffect, useState } from "react";
import type { StoreApi } from "zustand";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { EngineSwitch } from "@/components/workspace/engine-switch";
import { NativeSelect } from "@/components/workspace/inspector/widgets";
import { PresetRoleNote, strategyOptions } from "@/components/workspace/preset-role";
import { SeedControl } from "@/components/workspace/seed-control";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { PRESETS as CONTENT_PRESETS } from "@/lib/content/presets";
import { fragmentFor } from "@/lib/workspace/fragment";
import { docFromPreset, params, withLayout } from "@/lib/workspace/load";
import { frontierNs } from "@/lib/workspace/playback";
import { type EngineStatus, errorBox, type RunController } from "@/lib/workspace/run-controller";
import { designIssues, isStale, type WorkspaceState } from "@/lib/workspace/store";

/** One click to try another design: load the preset with the current scenario. Never runs: the user presses Run. */
export function openPreset(store: StoreApi<WorkspaceState>, controller: RunController, id: string) {
  // Incidents and the edge presets (09, 10) ship their own scenario: never carry one into or out of them.
  const incident = (x?: string) =>
    CONTENT_PRESETS.some((p) => p.id === x && p.role === "incident") ||
    x === "09-waiting-room" ||
    x === "10-lottery";
  const cur = store.getState().doc;
  const doc = docFromPreset(
    id,
    incident(id) || incident(cur.preset) ? undefined : (params(cur).scenario as Scenario),
  );
  if (!doc) return;
  controller.cancel();
  store.getState().loadDoc(withLayout(doc));
  history.replaceState(history.state, "", fragmentFor({ kind: "preset", id }));
}

/** Strategy-menu tags, so the fixing designs are findable. */
export const STRATEGY_TAG: Record<string, string> = {
  "01-naive-rmw": "oversells",
  "02-select-for-update": "fixes oversell",
  "03-optimistic-retry": "fixes oversell",
  "04-conditional-update": "recommended fix",
};

export function TitleRow({
  controller,
  onShare,
  onDesigns,
}: {
  controller: RunController;
  onShare: (e: React.MouseEvent<HTMLElement>) => void;
  /** Opens the saved-designs dialog (designs live in this browser). */
  onDesigns?: () => void;
}) {
  const store = useWorkspaceStore();
  const version = useWorkspace((s) => s.engineVersion);
  const canUndo = useWorkspace((s) => s.past.length > 0);
  const canRedo = useWorkspace((s) => s.future.length > 0);
  const needsRerun = useWorkspace((s) => s.notice?.action === "rerun-current");
  const [checked, setChecked] = useState<{ version: string; status: EngineStatus }>();
  const engine: EngineStatus = checked?.version === version ? checked.status : { ok: "pending" };
  useEffect(() => {
    let live = true;
    controller.checkEngine(true).then((status) => live && setChecked({ version, status }));
    return () => {
      live = false;
    };
  }, [controller, version]);

  const v = useWorkspace((s) => ({
    name: s.doc.name,
    preset: s.doc.preset,
    scenario: params(s.doc).scenario as Scenario,
    boxIds: params(s.doc)
      .design.boxes.map((b) => b.id)
      .join("\n"),
    engine: s.doc.request.engine,
    runEngine: (s.run.request ?? s.doc.request).engine,
    status: s.run.status,
    error: s.run.error,
    playing: s.playback.playing,
    resumable: s.playback.t_ns < frontierNs(s.run.buckets),
    stale: isStale(s),
    edited:
      s.doc.preset !== undefined &&
      PRESETS.some(
        (p) =>
          p.id === s.doc.preset &&
          JSON.stringify(p.design) !== JSON.stringify(params(s.doc).design),
      ),
    issue: designIssues(s)[0]?.message,
  }));

  const running = v.status === "running";
  // A double-click on Run lands on Cancel once it appears in the same spot: keep it inert briefly.
  const [cancelArmed, setCancelArmed] = useState(false);
  useEffect(() => {
    setCancelArmed(false);
    if (!running) return;
    const id = setTimeout(() => setCancelArmed(true), 450);
    return () => clearTimeout(id);
  }, [running]);
  const failed = v.status === "error" && !v.stale;
  const blocked = needsRerun
    ? "Confirm before re-running on the current engine."
    : engine.ok === "pending"
      ? "Starting engine…"
      : engine.ok === false
        ? engine.reason
        : v.issue;
  // Only a finished run resumes: after a cancel or an error, Resume would only replay the
  // partial buckets, so Run (with its blocked reason) stays.
  const mode = v.playing
    ? "pause"
    : v.resumable && !v.stale && v.status === "done"
      ? "resume"
      : "run";
  const stock = v.scenario.skus.reduce((n, k) => n + k.stock, 0);
  const pick = (id: string) => openPreset(store, controller, id);
  const box = v.error ? errorBox(v.error, v.boxIds.split("\n")) : undefined;

  return (
    <>
      <div className="flex flex-wrap items-start justify-between gap-6">
        <div className="min-w-0 flex-1 basis-[420px]">
          <h1 tabIndex={-1} className="text-[32px] leading-10 font-semibold tracking-[-1.28px]">
            {v.name}
          </h1>
          <p className="mt-2 max-w-[720px] text-base leading-6 text-gray-900">
            {lede(v.scenario, v.preset)}
          </p>
          {v.edited ? (
            <p className="mt-2 flex max-w-[720px] flex-wrap items-center gap-2 text-sm leading-5 text-gray-900">
              <span>Edited from preset {v.preset}.</span>
              <Button
                variant="outline"
                size="sm"
                disabled={running}
                onClick={() => v.preset && pick(v.preset)}
              >
                Reset to preset
              </Button>
            </p>
          ) : (
            <PresetRoleNote id={v.preset} />
          )}
          <div className="mt-4 flex flex-wrap items-center gap-3">
            <label htmlFor="strategy-select" className="text-sm font-medium">
              Strategy
            </label>
            <NativeSelect
              id="strategy-select"
              value={
                !v.edited && v.preset && PRESETS.some((p) => p.id === v.preset) ? v.preset : ""
              }
              disabled={running}
              className="w-auto min-w-[220px] max-w-full"
              options={[
                ...(v.edited
                  ? [
                      {
                        value: "",
                        label: `${PRESETS.find((p) => p.id === v.preset)?.name} (edited)`,
                      },
                    ]
                  : PRESETS.some((p) => p.id === v.preset)
                    ? []
                    : [{ value: "", label: "Custom design" }]),
                ...strategyOptions(
                  PRESETS.map((p) => p.id),
                  (id) => {
                    const name = PRESETS.find((p) => p.id === id)?.name ?? id;
                    return STRATEGY_TAG[id] ? `${name} (${STRATEGY_TAG[id]})` : name;
                  },
                ),
              ]}
              onChange={pick}
            />
            <Button
              variant="outline"
              size="sm"
              disabled={running || !canUndo}
              title="Undo (Ctrl or Cmd + Z)"
              onClick={() => store.getState().undo()}
            >
              <Undo2 aria-hidden="true" />
              Undo
            </Button>
            <Button
              variant="outline"
              size="sm"
              disabled={running || !canRedo}
              title="Redo (Shift + Ctrl or Cmd + Z)"
              onClick={() => store.getState().redo()}
            >
              <Redo2 aria-hidden="true" />
              Redo
            </Button>
          </div>
          <div className="mt-3 flex flex-wrap items-center gap-2 [&>[data-slot=badge]]:h-8">
            {failed ? (
              <Badge variant="red">Error · {v.runEngine} engine</Badge>
            ) : running || v.playing ? (
              // Same label as idle, so starting a run never rewraps the badge row.
              <Badge variant="accent">
                <span
                  aria-hidden="true"
                  className="size-2 rounded-full bg-accent motion-safe:animate-pulse"
                />
                <span className="sr-only">Running · </span>
                {ENGINE_LABEL[v.runEngine]}
              </Badge>
            ) : (
              <Badge>
                {v.stale && v.runEngine !== v.engine
                  ? `${ENGINE_LABEL[v.runEngine]} · previous run`
                  : ENGINE_LABEL[v.engine]}
              </Badge>
            )}
            <EngineSwitch disabled={running} />
            <SeedControl />
            <Badge>Profile: defaults</Badge>
            <Badge>
              {fmtCount(v.scenario.buyers.count)} buyers · {fmtCount(stock)} stock
            </Badge>
          </div>
        </div>
        <div className="flex flex-col items-end gap-2 max-sm:w-full max-sm:items-stretch">
          <div className="flex flex-wrap items-center justify-end gap-2 max-sm:w-full max-sm:justify-start">
            {onDesigns && (
              <Button variant="outline" className="max-sm:flex-1" onClick={onDesigns}>
                Saved designs
              </Button>
            )}
            <Button variant="outline" className="max-sm:flex-1" onClick={onShare}>
              Share
            </Button>
            {mode === "pause" ? (
              <Button
                className="max-sm:order-first max-sm:flex-1"
                onClick={() => store.getState().pause()}
              >
                <Pause aria-hidden="true" />
                Pause
              </Button>
            ) : mode === "resume" ? (
              <Button
                className="max-sm:order-first max-sm:flex-1"
                onClick={() => store.getState().play()}
              >
                <Play aria-hidden="true" />
                Resume
              </Button>
            ) : null}
            {mode === "resume" && (
              <Button
                variant="outline"
                title="Run again from the start (Ctrl or Cmd + Enter)"
                disabled={blocked !== undefined || running}
                onClick={() => controller.run()}
              >
                Run again
              </Button>
            )}
            {mode === "run" && (
              <Button
                className="max-sm:order-first max-sm:flex-1"
                title="Run (Ctrl or Cmd + Enter)"
                disabled={blocked !== undefined || running}
                aria-describedby={blocked && engine.ok !== "pending" ? "run-blocked" : undefined}
                onClick={() => controller.run()}
              >
                <Play aria-hidden="true" />
                Run
              </Button>
            )}
            {running && (
              <Button variant="outline" disabled={!cancelArmed} onClick={() => controller.cancel()}>
                Cancel run
              </Button>
            )}
          </div>
          {blocked && mode === "run" && engine.ok !== "pending" && (
            <p
              id="run-blocked"
              role="status"
              className="max-w-[420px] rounded-xl bg-bg-100 px-4 py-3 text-sm text-gray-1000 shadow-[var(--line)]"
            >
              {blocked}
            </p>
          )}
        </div>
      </div>
      {failed && v.error && (
        <div
          role="alert"
          className="mt-6 flex items-center justify-between gap-4 rounded-xl bg-red-bg px-4 py-3 text-red shadow-[0_0_0_1px_var(--red-line)]"
        >
          <p>{v.error}</p>
          {box && (
            <Button
              variant="outline"
              size="sm"
              className="text-gray-1000"
              onClick={() => store.getState().select({ kind: "box", id: box })}
            >
              Show box
            </Button>
          )}
        </div>
      )}
    </>
  );
}
