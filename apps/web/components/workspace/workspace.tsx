"use client";

import { SIM_ID, validateParams } from "@failcraft/sim-flashsale-ui";
import dynamic from "next/dynamic";
import { createContext, useContext, useEffect, useMemo, useRef, useState } from "react";
import type { StoreApi } from "zustand";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Breadcrumb } from "@/components/workspace/breadcrumb";
import { CompareTab } from "@/components/workspace/compare/compare-tab";
import { DesignsDialog } from "@/components/workspace/designs-dialog";
import { Inspector } from "@/components/workspace/inspector/inspector";
import { ChecksPanel } from "@/components/workspace/results/checks-panel";
import { EventsPanel } from "@/components/workspace/results/events-panel";
import { StatCards } from "@/components/workspace/results/stat-cards";
import { Timeline } from "@/components/workspace/results/timeline";
import { RunsTab } from "@/components/workspace/runs-tab";
import { ShareDialog } from "@/components/workspace/share-dialog";
import { TitleRow } from "@/components/workspace/title-row";
import {
  useWorkspace,
  useWorkspaceStore,
  WorkspaceProvider,
} from "@/components/workspace/workspace-provider";
import { getEngineClient } from "@/lib/engine";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import type { ExperimentState } from "@/lib/experiments/store";
import type { ReportSources } from "@/lib/report/sources";
import { useAutosave } from "@/lib/workspace/autosave";
import { parseDoc, type WorkspaceDoc } from "@/lib/workspace/doc";
import { fragmentFor, parseFragment } from "@/lib/workspace/fragment";
import { defaultDoc, loadFromFragment, withLayout } from "@/lib/workspace/load";
import { usePlaybackClock } from "@/lib/workspace/playback";
import { createRunController, type RunController } from "@/lib/workspace/run-controller";
import { getRun, saveRun } from "@/lib/workspace/storage";
import { createWorkspaceStore } from "@/lib/workspace/store";

// React Flow loads only here, in its own chunk, so it stays out of the page's initial JS.
const Canvas = dynamic(() => import("./canvas/canvas"), {
  ssr: false,
  loading: () => (
    <div aria-busy="true" className="grid h-full place-items-center text-sm text-gray-900">
      Loading canvas…
    </div>
  ),
});

// The Experiments tab and its store load only when the tab opens (P10-6).
const ExperimentsPanel = dynamic(() => import("./experiments/experiments-tab"), {
  ssr: false,
  loading: () => (
    <p aria-busy="true" className="text-sm text-gray-900">
      Loading experiments…
    </p>
  ),
});

// The Report tab loads only when it opens.
const ReportPanel = dynamic(() => import("./report/report-tab"), {
  ssr: false,
  loading: () => (
    <p aria-busy="true" className="text-sm text-gray-900">
      Loading report…
    </p>
  ),
});

const CalibrationPanel = dynamic(() => import("./calibration-tab"), {
  ssr: false,
  loading: () => (
    <p aria-busy="true" className="text-sm text-gray-900">
      Loading calibration…
    </p>
  ),
});

const NO_SOURCES: ReportSources = { stories: [], boxes: [] };

export type TabId = "workspace" | "experiments" | "compare" | "runs" | "calibration" | "report";

type TabsContextValue = { tab: TabId; setTab(t: TabId): void };

export const WorkspaceTabsContext = createContext<TabsContextValue | null>(null);

export function useWorkspaceTabs(): TabsContextValue {
  const ctx = useContext(WorkspaceTabsContext);
  if (!ctx) throw new Error("useWorkspaceTabs must be used inside <Workspace>");
  return ctx;
}

const TABS: { id: TabId; label: string }[] = [
  { id: "workspace", label: "Workspace" },
  { id: "experiments", label: "Experiments" },
  { id: "compare", label: "Compare" },
  { id: "runs", label: "Runs" },
  { id: "calibration", label: "Calibration" },
  { id: "report", label: "Report" },
];

export function NoticeBanner({
  className = "",
  onRerun,
}: {
  className?: string;
  onRerun?: () => void;
}) {
  const store = useWorkspaceStore();
  const notice = useWorkspace((s) => s.notice);
  if (!notice) return null;
  const error = notice.tone === "error";
  return (
    <div
      role={error ? "alert" : "status"}
      className={`${className} flex items-center justify-between gap-4 rounded-xl px-4 py-3 ${
        error
          ? "bg-red-bg text-red shadow-[0_0_0_1px_var(--red-line)]"
          : "bg-bg-100 text-gray-1000 shadow-[var(--line)]"
      }`}
    >
      <p>{notice.text}</p>
      {notice.action === "rerun-current" ? (
        onRerun && (
          <Button variant="outline" size="sm" onClick={onRerun}>
            Re-run with the current engine
          </Button>
        )
      ) : (
        <Button variant="outline" size="sm" onClick={() => store.getState().setNotice(null)}>
          Dismiss
        </Button>
      )}
    </div>
  );
}

/**
 * `controller` is for tests; by default the engine client is created lazily, in effects only.
 * `sources` are the content links the report cites, collected at build time.
 */
export function Workspace({
  controller,
  sources = NO_SOURCES,
}: {
  controller?: RunController;
  sources?: ReportSources;
} = {}) {
  const [tab, setTab] = useState<TabId>("workspace");
  const value = useMemo(() => ({ tab, setTab }), [tab]);
  const [store] = useState(() => createWorkspaceStore(defaultDoc()));
  const unavailable = (message: string) =>
    store.getState().setNotice({
      tone: "info",
      text: `Storage is unavailable, so designs and runs aren't saved: ${message}`,
    });
  const [ctl] = useState(
    () =>
      controller ??
      createRunController(store, {
        client: () => getEngineClient(store.getState().engineVersion),
        onDone: ({ runId, doc, summary, buckets }) =>
          saveRun({
            id: runId,
            sim: SIM_ID,
            name: doc.name,
            createdAt: Date.now(),
            doc,
            summary,
            buckets,
            mode: doc.request.engine,
          }).catch((e) => unavailable(e instanceof Error ? e.message : String(e))),
      }),
  );
  const experiments = useRef<StoreApi<ExperimentState> | null>(null);
  const [shareOpen, setShareOpen] = useState(false);
  const [designsOpen, setDesignsOpen] = useState(false);
  useAutosave(store, { onUnavailable: unavailable });
  usePlaybackClock(store);
  const openRun = async (id: string) => {
    ctl.cancel();
    try {
      const r = await getRun(id);
      if (!r) throw new Error("That run is no longer saved.");
      const doc = parseDoc(r.doc, validateParams);
      store.getState().loadRun(doc, r.summary, r.buckets, id, r.mode);
      history.replaceState(null, "", fragmentFor({ kind: "run", id }));
      setTab("workspace");
    } catch (e) {
      const text = e instanceof Error ? e.message : String(e);
      store.getState().setNotice({ tone: "error", text: `Can't open this run: ${text}` });
      setTab("workspace");
    }
  };
  // An imported design opens as an unsaved edit, which autosave then saves as a new design.
  const onOpenDesign = (doc: WorkspaceDoc) => {
    ctl.cancel();
    store.getState().importDoc(withLayout(doc));
    history.replaceState(null, "", location.pathname);
    setTab("workspace");
  };
  // Open what the fragment names on mount and on every `hashchange`; a newer load wins.
  useEffect(() => {
    let latest = 0;
    const open = async () => {
      const mine = ++latest;
      const state = parseFragment(location.hash);
      const r = await loadFromFragment(state);
      if (mine !== latest) return;
      const s = store.getState();
      // On mount, a bare URL with nothing saved keeps the default doc, and an edit made while
      // storage was opening is never replaced.
      if (mine === 1 && (s.dirty || (state.kind === "none" && !r.designId))) return;
      ctl.cancel();
      const doc = withLayout(r.doc);
      if (r.run) s.loadRun(doc, r.run.summary, r.run.buckets, r.run.runId, r.run.mode);
      else s.loadDoc(doc, { designId: r.designId });
      store.setState({
        engineVersion: r.engineVersion ?? ENGINE_VERSION,
        notice: r.notice ?? null,
      });
      if (!r.autoRun) return;
      // Results are recomputed on open (§8.5), once the engine is known to be there.
      const status = await ctl.checkEngine();
      if (mine === latest && status.ok === true) ctl.run();
    };
    open();
    window.addEventListener("hashchange", open);
    return () => {
      latest++;
      window.removeEventListener("hashchange", open);
    };
  }, [ctl, store]);
  // The engine client outlives the page: stop the worker and late store writes on unmount.
  useEffect(() => () => ctl.cancel(), [ctl]);
  useEffect(() => () => experiments.current?.getState().cancel(), []);
  const rerunCurrent = () => {
    store.setState({ engineVersion: ENGINE_VERSION, notice: null });
    ctl.run();
  };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        ctl.run();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [ctl]);
  return (
    <WorkspaceProvider store={store}>
      <WorkspaceTabsContext.Provider value={value}>
        <Breadcrumb
          onOpen={(s) => s.kind !== "none" && location.assign(fragmentFor(s))}
          onManage={() => setDesignsOpen(true)}
        />
        <Tabs value={tab} onValueChange={(t) => setTab(t as TabId)}>
          <TabsList aria-label="Workspace sections">
            {TABS.map((t) => (
              <TabsTrigger key={t.id} value={t.id}>
                {t.label}
              </TabsTrigger>
            ))}
          </TabsList>
          {TABS.map((t) => (
            <TabsContent
              key={t.id}
              value={t.id}
              className="mx-auto w-full max-w-[1440px] px-8 pt-10 pb-20"
            >
              {t.id === "workspace" ? (
                <>
                  <TitleRow controller={ctl} onShare={() => setShareOpen(true)} />
                  <NoticeBanner className="mt-6" onRerun={rerunCurrent} />
                  <Card
                    data-testid="workspace-panel"
                    className="mt-8 grid grid-cols-1 overflow-hidden lg:h-[680px] lg:grid-cols-[1fr_384px]"
                  >
                    <div className="h-[520px] min-w-0 lg:h-auto">
                      <Canvas />
                    </div>
                    <aside
                      aria-label="Inspector"
                      className="min-h-0 overflow-y-auto border-t lg:border-t-0 lg:border-l"
                    >
                      <Inspector />
                    </aside>
                  </Card>
                  <Timeline />
                  <StatCards />
                  <div className="mt-4 grid gap-4 lg:grid-cols-[1.45fr_1fr]">
                    <EventsPanel />
                    <ChecksPanel />
                  </div>
                </>
              ) : t.id === "runs" ? (
                <>
                  <h1 className="sr-only">Runs</h1>
                  <RunsTab onOpen={openRun} onOpenDesign={onOpenDesign} />
                </>
              ) : t.id === "experiments" ? (
                <ExperimentsPanel
                  holder={experiments}
                  checkEngine={ctl.checkEngine}
                  onOpenPoint={(request, label) => {
                    const doc = store.getState().doc;
                    // P10-12: opens as an imported design, so no stale fragment reopens the old one.
                    onOpenDesign({
                      ...doc,
                      name: `${doc.name} · ${label}`.slice(0, 200).trim(),
                      request,
                    });
                  }}
                />
              ) : t.id === "calibration" ? (
                <CalibrationPanel />
              ) : t.id === "report" ? (
                <ReportPanel sources={sources} />
              ) : (
                <>
                  <h1 className="sr-only">Compare runs</h1>
                  <CompareTab />
                </>
              )}
            </TabsContent>
          ))}
        </Tabs>
        <ShareDialog open={shareOpen} onOpenChange={setShareOpen} />
        <DesignsDialog
          open={designsOpen}
          onOpenChange={setDesignsOpen}
          onOpen={(id) => location.assign(fragmentFor({ kind: "design", id }))}
          onOpenDesign={onOpenDesign}
        />
      </WorkspaceTabsContext.Provider>
    </WorkspaceProvider>
  );
}
