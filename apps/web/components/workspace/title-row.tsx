"use client";

import type { Scenario } from "@failcraft/schema-ts";
import { ENGINE_LABEL, fmtCount, lede } from "@failcraft/sim-flashsale-ui";
import { Pause, Play } from "lucide-react";
import { useEffect, useState } from "react";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { EngineSwitch } from "@/components/workspace/engine-switch";
import { SeedControl } from "@/components/workspace/seed-control";
import { useWorkspaceTabs } from "@/components/workspace/workspace";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { params } from "@/lib/workspace/load";
import { frontierNs } from "@/lib/workspace/playback";
import { type EngineStatus, errorBox, type RunController } from "@/lib/workspace/run-controller";
import { designIssues, isStale } from "@/lib/workspace/store";

export function TitleRow({
  controller,
  onShare,
}: {
  controller: RunController;
  onShare: () => void;
}) {
  const store = useWorkspaceStore();
  const { setTab } = useWorkspaceTabs();
  const version = useWorkspace((s) => s.engineVersion);
  const needsRerun = useWorkspace((s) => s.notice?.action === "rerun-current");
  const [checked, setChecked] = useState<{ version: string; status: EngineStatus }>();
  const engine: EngineStatus = checked?.version === version ? checked.status : { ok: "pending" };
  useEffect(() => {
    let live = true;
    controller.checkEngine().then((status) => live && setChecked({ version, status }));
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
    issue: designIssues(s)[0]?.message,
  }));

  const running = v.status === "running";
  const failed = v.status === "error";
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
  const box = v.error ? errorBox(v.error, v.boxIds.split("\n")) : undefined;

  return (
    <>
      <div className="flex flex-wrap items-start justify-between gap-6">
        <div>
          <h1 className="text-[32px] leading-10 font-semibold tracking-[-1.28px]">{v.name}</h1>
          <p className="mt-2 max-w-[720px] text-base leading-6 text-gray-900">
            {lede(v.scenario, v.preset)}
          </p>
          <div className="mt-4 flex flex-wrap gap-2">
            {failed ? (
              <Badge variant="red">Error · {v.runEngine} engine</Badge>
            ) : running || v.playing ? (
              <Badge variant="accent">
                <span
                  aria-hidden="true"
                  className="size-2 rounded-full bg-accent motion-safe:animate-pulse"
                />
                Running · {v.runEngine} engine
              </Badge>
            ) : (
              <Badge>{ENGINE_LABEL[v.engine]}</Badge>
            )}
            <EngineSwitch disabled={running} />
            <SeedControl />
            <Badge>Profile: defaults</Badge>
            <Badge>
              {fmtCount(v.scenario.buyers.count)} buyers · {fmtCount(stock)} stock
            </Badge>
          </div>
        </div>
        <div className="flex flex-col items-end gap-2">
          <div className="flex flex-wrap gap-2">
            <Button variant="outline" onClick={onShare}>
              Share
            </Button>
            <Button variant="outline" onClick={() => setTab("compare")}>
              Compare
            </Button>
            <Button variant="outline" onClick={() => setTab("experiments")}>
              Experiment
            </Button>
            {mode === "pause" ? (
              <Button onClick={() => store.getState().pause()}>
                <Pause aria-hidden="true" />
                Pause
              </Button>
            ) : mode === "resume" ? (
              <Button onClick={() => store.getState().play()}>
                <Play aria-hidden="true" />
                Resume
              </Button>
            ) : (
              <Button
                disabled={blocked !== undefined || running}
                aria-describedby={blocked ? "run-blocked" : undefined}
                onClick={() => controller.run()}
              >
                Run
              </Button>
            )}
            {running && (
              <Button variant="outline" onClick={() => controller.cancel()}>
                Cancel run
              </Button>
            )}
          </div>
          {blocked && mode === "run" && (
            <p id="run-blocked" className="max-w-[420px] text-right text-[13px] text-gray-900">
              {blocked}
            </p>
          )}
        </div>
      </div>
      {v.stale && (
        <p
          role="status"
          className="mt-6 rounded-xl bg-amber-bg px-4 py-3 text-amber shadow-[0_0_0_1px_var(--amber-bg)]"
        >
          Results are from an earlier version of this design. Run again to update them.
        </p>
      )}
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
