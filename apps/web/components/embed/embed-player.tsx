"use client";

import type { EngineClient } from "@failcraft/engine-client";
import { fmtSeconds, originLabel, type StatId } from "@failcraft/sim-flashsale-ui";
import { CircleCheck, ExternalLink, OctagonX, Pause, Play } from "lucide-react";
import { useEffect, useState } from "react";
import type { StoreApi } from "zustand";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { StatCards } from "@/components/workspace/results/stat-cards";
import {
  useWorkspace,
  useWorkspaceStore,
  WorkspaceProvider,
} from "@/components/workspace/workspace-provider";
import { getEngineClient } from "@/lib/engine";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import { embedHref, embedLoad, embedState } from "@/lib/workspace/embed";
import { withLayout } from "@/lib/workspace/load";
import { frontierNs, usePlaybackClock } from "@/lib/workspace/playback";
import { createRunController } from "@/lib/workspace/run-controller";
import { createWorkspaceStore, type WorkspaceState } from "@/lib/workspace/store";

const LOADING = "Loading player…";
const IDS: StatId[] = ["orders", "oversold", "stock_left", "p99"];

type Ready = {
  store: StoreApi<WorkspaceState>;
  href: string;
  rerunCurrent(): void;
  run(): void;
};

/**
 * A minimal player for `/embed/`: opens a preset or share link (never storage), runs it only when
 * the visitor presses Run, and links back to the workspace. Reduced motion: the controller skips autoplay and lands on the end.
 */
export function EmbedPlayer({
  client = getEngineClient,
}: {
  client?: (version?: string) => EngineClient;
}) {
  const [hydrated, setHydrated] = useState(false);
  const [ready, setReady] = useState<Ready | null>(null);
  const [engineError, setEngineError] = useState<string | null>(null);

  useEffect(() => {
    setHydrated(true);
    let live = true;
    let cancel = () => {};
    const state = embedState(location.hash, location.search);
    (async () => {
      const r = await embedLoad(state);
      if (!live) return;
      const store = createWorkspaceStore(withLayout(r.doc));
      store.setState({
        engineVersion: r.engineVersion ?? ENGINE_VERSION,
        notice: r.notice ?? null,
      });
      const ctl = createRunController(store, {
        client: () => client(store.getState().engineVersion),
      });
      cancel = ctl.cancel;
      const run = async () => {
        const status = await ctl.checkEngine();
        if (!live) return;
        if (status.ok === true) ctl.run();
        else if (status.ok === false && !store.getState().notice?.action)
          setEngineError(status.reason);
      };
      setReady({
        store,
        href: embedHref(state),
        rerunCurrent() {
          store.setState({ engineVersion: ENGINE_VERSION, notice: null });
          setEngineError(null);
          ctl.run();
        },
        run() {
          setEngineError(null);
          void run();
        },
      });
    })();
    return () => {
      live = false;
      cancel();
    };
  }, [client]);

  const player = ready && (
    <WorkspaceProvider store={ready.store}>
      <Player
        href={ready.href}
        onRerun={ready.rerunCurrent}
        onRun={ready.run}
        engineError={engineError}
      />
    </WorkspaceProvider>
  );

  return (
    <div className="noscript:hidden">
      {!ready && (
        <p className="flex min-h-dvh items-center justify-center bg-bg-100 p-4 text-center text-sm text-gray-900">
          {/* Show the text before scripts load, then move it into the existing live region. */}
          {!hydrated && LOADING}
          <span role="status">{hydrated && LOADING}</span>
        </p>
      )}
      <div aria-busy={!ready}>{player}</div>
    </div>
  );
}

function Player({
  href,
  onRerun,
  onRun,
  engineError,
}: {
  href: string;
  onRerun(): void;
  onRun(): void;
  engineError: string | null;
}) {
  const store = useWorkspaceStore();
  const notice = useWorkspace((s) => s.notice);
  usePlaybackClock(store);
  const v = useWorkspace((s) => ({
    name: s.doc.name,
    seed: s.doc.request.seed,
    origin: originLabel(s.run.mode ?? (s.run.request ?? s.doc.request).engine),
    status: s.run.status,
    runError: s.run.error,
    checks: s.run.parsed?.checks,
    t_ns: s.playback.t_ns,
    playing: s.playback.playing,
    frontier: frontierNs(s.run.buckets),
  }));
  const failing = v.checks?.filter((c) => c.status === "fail").length ?? 0;
  const alert = engineError ?? (v.status === "error" ? (v.runError ?? null) : null);

  const toggle = () => {
    const { playback, run, play, pause, seek } = store.getState();
    if (playback.playing) return pause();
    // At the end of a finished run, Play replays from the start.
    if (playback.t_ns >= frontierNs(run.buckets) && run.status !== "running") seek(0);
    play();
  };

  return (
    <div className="flex min-h-dvh flex-col gap-4 bg-bg-100 p-4 sm:p-5">
      <header className="flex flex-wrap items-center gap-x-3 gap-y-2">
        <h1 className="text-base leading-6 font-semibold tracking-[-0.32px] wrap-anywhere">
          {v.name}
        </h1>
        <Badge>{v.origin}</Badge>
        <span className="font-mono text-[13px] text-gray-900 tabular-nums">seed {v.seed}</span>
        <a
          href={href}
          target="_blank"
          rel="noopener"
          className="ml-auto inline-flex items-center gap-1.5 rounded-sm text-sm text-accent hover:underline focus-visible:outline-2 focus-visible:outline-accent"
        >
          Open in Failcraft
          <ExternalLink aria-hidden="true" className="size-4" />
          <span className="sr-only"> (opens in a new tab)</span>
        </a>
      </header>
      {notice && (
        <div
          role={notice.tone === "error" ? "alert" : "status"}
          className={
            notice.tone === "error"
              ? "rounded-xl bg-red-bg px-4 py-3 text-sm text-red shadow-[0_0_0_1px_var(--red-line)]"
              : "rounded-xl px-4 py-3 text-sm text-gray-1000 shadow-[var(--line)]"
          }
        >
          <p>{notice.text}</p>
          {notice.action === "rerun-current" && (
            <Button variant="outline" size="sm" className="mt-2" onClick={onRerun}>
              Re-run with the current engine
            </Button>
          )}
        </div>
      )}
      {alert && (
        <p
          role="alert"
          className="rounded-xl bg-red-bg px-4 py-3 text-sm text-red shadow-[0_0_0_1px_var(--red-line)]"
        >
          {alert}
        </p>
      )}
      <StatCards
        ids={IDS}
        className="grid grid-cols-1 gap-3 min-[280px]:grid-cols-2 sm:grid-cols-4"
      />
      <div className="flex flex-wrap items-center gap-3">
        {v.status === "idle" && (
          <Button onClick={onRun}>
            <Play aria-hidden="true" />
            Run simulation
          </Button>
        )}
        <Button
          variant="outline"
          size="icon"
          aria-label={v.playing ? "Pause" : "Play"}
          disabled={v.frontier === 0}
          onClick={toggle}
        >
          {v.playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
        </Button>
        <span className="font-mono text-sm tabular-nums">
          {`${fmtSeconds(v.t_ns, 3)} / ${fmtSeconds(v.frontier, 3)}`}
        </span>
        <span role="status" className="ml-auto inline-flex items-center gap-1.5 text-sm">
          {v.checks ? (
            failing > 0 ? (
              <>
                <OctagonX aria-hidden="true" className="size-4 text-red" />
                {`${failing} of ${v.checks.length} checks failing`}
              </>
            ) : (
              <>
                <CircleCheck aria-hidden="true" className="size-4 text-green" />
                All checks pass
              </>
            )
          ) : v.status === "running" ? (
            <span className="text-gray-900">Running…</span>
          ) : v.status === "idle" ? (
            <span className="text-gray-900">Nothing has run yet. Press Run to simulate.</span>
          ) : null}
        </span>
      </div>
    </div>
  );
}
