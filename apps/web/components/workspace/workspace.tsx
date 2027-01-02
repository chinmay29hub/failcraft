"use client";

import { SIM_ID, validateParams } from "@failcraft/sim-flashsale-ui";
import dynamic from "next/dynamic";
import {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { StoreApi } from "zustand";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { Tabs, TabsContent, TabsList, TabsTrigger } from "@/components/ui/tabs";
import { Breadcrumb } from "@/components/workspace/breadcrumb";
import { BoxList } from "@/components/workspace/canvas/box-list";
import { GuideStrip, ResultHeadline } from "@/components/workspace/guide";
import { Inspector } from "@/components/workspace/inspector/inspector";
import { ChecksPanel } from "@/components/workspace/results/checks-panel";
import { EventsPanel } from "@/components/workspace/results/events-panel";
import { StatCards } from "@/components/workspace/results/stat-cards";
import { Timeline } from "@/components/workspace/results/timeline";
import { TabSkeleton } from "@/components/workspace/tab-skeleton";
import { openPreset, TitleRow } from "@/components/workspace/title-row";
import {
  useWorkspace,
  useWorkspaceStore,
  WorkspaceProvider,
} from "@/components/workspace/workspace-provider";
import { getEngineClient } from "@/lib/engine";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import type { ExperimentState } from "@/lib/experiments/store";
import type { ReportSources } from "@/lib/report/sources";
import { useMediaQuery } from "@/lib/use-media";
import { useAutosave } from "@/lib/workspace/autosave";
import { parseDoc, type WorkspaceDoc } from "@/lib/workspace/doc";
import {
  fragmentFor,
  parseFragment,
  parseTab,
  TAB_IDS,
  type TabId,
  withTab,
} from "@/lib/workspace/fragment";
import { defaultDoc, loadFromFragment, withLayout } from "@/lib/workspace/load";
import { usePlaybackClock } from "@/lib/workspace/playback";
import { createRunController, type RunController } from "@/lib/workspace/run-controller";
import { getRun, type RunRecord, saveRun, warmStorage } from "@/lib/workspace/storage";
import { createWorkspaceStore, isStale } from "@/lib/workspace/store";

const RunsTab = dynamic(() => import("./runs-tab").then((m) => m.RunsTab), {
  ssr: false,
  loading: () => <TabSkeleton label="Loading runs" />,
});
const CompareTab = dynamic(() => import("./compare/compare-tab").then((m) => m.CompareTab), {
  ssr: false,
  loading: () => <TabSkeleton label="Loading compare" />,
});

// Dialogs mount on first open: their Radix/cmdk code stays out of the initial JS.
const ShareDialog = dynamic(() => import("./share-dialog").then((m) => m.ShareDialog), {
  ssr: false,
});
const DesignsDialog = dynamic(() => import("./designs-dialog").then((m) => m.DesignsDialog), {
  ssr: false,
});

// React Flow loads only here, in its own chunk, so it stays out of the page's initial JS.
const Canvas = dynamic(() => import("./canvas/canvas"), {
  ssr: false,
  loading: () => <TabSkeleton label="Loading canvas" />,
});

// The Experiments tab and its store load only when the tab opens (P10-6).
const ExperimentsPanel = dynamic(() => import("./experiments/experiments-tab"), {
  ssr: false,
  loading: () => <TabSkeleton label="Loading experiments" />,
});

// The Report tab loads only when it opens.
const ReportPanel = dynamic(() => import("./report/report-tab"), {
  ssr: false,
  loading: () => <TabSkeleton label="Loading report" />,
});

const CalibrationPanel = dynamic(() => import("./calibration-tab"), {
  ssr: false,
  loading: () => <TabSkeleton label="Loading calibration" />,
});

const NO_SOURCES: ReportSources = { stories: [], boxes: [] };

export type { TabId };

/** What the Getting-started strip has seen this visit. It lives here because the strip unmounts on other tabs. */
export type GuideProgress = { ranPresets: string[]; doneRuns: string[] };

type TabsContextValue = {
  tab: TabId;
  setTab(t: TabId): void /** The Compare tab has been opened this visit. */;
  compared?: boolean;
  guide?: GuideProgress;
};

export const WorkspaceTabsContext = createContext<TabsContextValue | null>(null);

export function useWorkspaceTabs(): TabsContextValue {
  const ctx = useContext(WorkspaceTabsContext);
  if (!ctx) throw new Error("useWorkspaceTabs must be used inside <Workspace>");
  return ctx;
}

const LABEL: Record<TabId, string> = {
  workspace: "Workspace",
  experiments: "Experiments",
  compare: "Compare",
  runs: "Runs",
  calibration: "Calibration",
  report: "Report",
};
const TABS = TAB_IDS.map((id) => ({ id, label: LABEL[id] }));

/** Run metrics, greyed once the design is edited: they describe the previous run. */
function Results() {
  const stale = useWorkspace(isStale);
  return (
    <div className={stale ? "opacity-50 grayscale" : undefined} aria-busy={stale || undefined}>
      <StatCards />
    </div>
  );
}

/** Keep keyboard focus in the workspace after a dismissible banner or guide unmounts. */
export function restoreFocusAfterDismiss(from: HTMLElement) {
  const target = from.closest('[role="tabpanel"]')?.querySelector<HTMLElement>("h1[tabindex='-1']");
  target?.focus({ preventScroll: true });
}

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
        <Button
          variant="outline"
          size="sm"
          onClick={(e) => {
            restoreFocusAfterDismiss(e.currentTarget);
            store.getState().setNotice(null);
          }}
        >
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
  const [tab, setTabState] = useState<TabId>("workspace");
  // The tab lives in the hash (`#tab=compare`) so it can be linked; a switch starts at the top.
  const setTab = useCallback((t: TabId) => {
    setTabState(t);
    history.replaceState(
      history.state,
      "",
      `${location.pathname}${location.search}${withTab(location.hash, t)}`,
    );
    window.scrollTo?.(0, 0);
  }, []);
  const [compared, setCompared] = useState(false);
  useEffect(() => {
    if (tab === "compare") setCompared(true);
  }, [tab]);
  const [guide] = useState<GuideProgress>(() => ({ ranPresets: [], doneRuns: [] }));
  const value = useMemo(() => ({ tab, setTab, compared, guide }), [tab, setTab, compared, guide]);
  const wide = useMediaQuery("(min-width: 768px)");
  const [store] = useState(() => createWorkspaceStore(defaultDoc()));
  const unavailable = (message: string) =>
    store.getState().setNotice({
      tone: "info",
      text: `Storage is unavailable, so designs and runs aren't saved: ${message}`,
    });
  /** A finished run whose save hasn't completed: retried if the page is hidden first. */
  const unsaved = useRef<RunRecord>(undefined);
  const [ctl] = useState(
    () =>
      controller ??
      createRunController(store, {
        client: () => getEngineClient(store.getState().engineVersion),
        onStart: warmStorage,
        onDone: ({ runId, doc, summary, buckets }) => {
          const rec: RunRecord = {
            id: runId,
            sim: SIM_ID,
            name: doc.name,
            createdAt: Date.now(),
            doc,
            summary,
            buckets,
            mode: doc.request.engine,
          };
          unsaved.current = rec;
          return saveRun(rec)
            .then(() => {
              if (unsaved.current === rec) unsaved.current = undefined;
            })
            .catch((e) => unavailable(e instanceof Error ? e.message : String(e)));
        },
      }),
  );
  const experiments = useRef<StoreApi<ExperimentState> | null>(null);
  const [shareOpen, setShareOpen] = useState(false);
  // Radix only restores focus to a Trigger; this dialog is mounted on demand, so remember the opener.
  const shareOpener = useRef<HTMLElement | null>(null);
  const openShare = (e: React.MouseEvent<HTMLElement>) => {
    shareOpener.current = e.currentTarget;
    setShareOpen(true);
  };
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
      history.replaceState(history.state, "", fragmentFor({ kind: "run", id }));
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
    history.replaceState(history.state, "", location.pathname);
    setTab("workspace");
  };
  // Open what the fragment names on mount and on every `hashchange`; a newer load wins.
  useEffect(() => {
    let latest = 0;
    const open = async () => {
      const mine = ++latest;
      const state = parseFragment(location.hash);
      const linked = parseTab(location.hash);
      // A back/forward to a design, run or preset link shows the workspace that holds it.
      if (linked) setTabState(linked);
      else if (state.kind !== "none") setTabState("workspace");
      // A tab-only hash change (`#tab=runs`) must not reload the design.
      if (latest > 1 && state.kind === "none" && linked) return;
      const r = await loadFromFragment(state);
      if (mine !== latest) return;
      const s = store.getState();
      // On mount, a bare URL with nothing saved keeps the default doc, and an edit made while
      // storage was opening is never replaced.
      if (mine === 1 && s.dirty) return;
      // A first visit (nothing saved) keeps the default doc. Nothing runs until the visitor clicks Run.
      const fresh = mine === 1 && state.kind === "none" && !r.designId;
      ctl.cancel();
      const doc = withLayout(r.doc);
      if (fresh) store.setState({ notice: null });
      else if (r.run) s.loadRun(doc, r.run.summary, r.run.buckets, r.run.runId, r.run.mode);
      else s.loadDoc(doc, { designId: r.designId });
      if (!fresh)
        store.setState({
          engineVersion: r.engineVersion ?? ENGINE_VERSION,
          notice: r.notice ?? null,
        });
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
  useEffect(() => {
    const flushRun = (e: Event) => {
      const rec = unsaved.current;
      if (rec && (e.type === "pagehide" || document.visibilityState === "hidden"))
        saveRun(rec).catch(() => {});
    };
    document.addEventListener("visibilitychange", flushRun);
    window.addEventListener("pagehide", flushRun);
    return () => {
      document.removeEventListener("visibilitychange", flushRun);
      window.removeEventListener("pagehide", flushRun);
    };
  }, []);
  const rerunCurrent = () => {
    store.setState({ engineVersion: ENGINE_VERSION, notice: null });
    ctl.run();
  };
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if ((e.metaKey || e.ctrlKey) && !e.altKey && tab === "workspace") {
        const k = e.key.toLowerCase();
        const t = e.target as HTMLElement | null;
        // In a text field the browser undoes the typing itself.
        const typing = t?.closest(
          "input:not([type=radio],[type=checkbox],[type=button]),textarea,select,[contenteditable]:not([contenteditable=false])",
        );
        if (!typing && (k === "z" || k === "y") && store.getState().run.status !== "running") {
          e.preventDefault();
          if (k === "z" && !e.shiftKey) store.getState().undo();
          else store.getState().redo();
        }
      }
      if (e.key === "Enter" && (e.metaKey || e.ctrlKey)) {
        e.preventDefault();
        e.stopPropagation(); // capture phase: a focused trigger must not also open
        ctl.run();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [ctl, store, tab]);
  return (
    <WorkspaceProvider store={store}>
      <WorkspaceTabsContext.Provider value={value}>
        <Breadcrumb
          onOpen={(s) => s.kind !== "none" && location.assign(fragmentFor(s))}
          onManage={() => setDesignsOpen(true)}
        />
        <Tabs value={tab} onValueChange={(t) => setTab(t as TabId)}>
          <div className="relative">
            <TabsList aria-label="Workspace sections" className="overflow-x-auto">
              {TABS.map((t) => (
                <TabsTrigger key={t.id} value={t.id} className="shrink-0">
                  {t.label}
                </TabsTrigger>
              ))}
            </TabsList>
            {/* The tab list scrolls sideways on narrow screens: fade its right edge as a hint.
                An overlay, not a mask on the list, so labels stay visible. */}
            <div
              aria-hidden="true"
              className="pointer-events-none absolute inset-y-0 right-0 w-10 bg-linear-to-r from-transparent to-bg-100 md:hidden"
            />
          </div>
          {TABS.map((t) => (
            <TabsContent
              key={t.id}
              value={t.id}
              className="mx-auto w-full min-w-0 max-w-[1440px] px-4 pt-6 pb-20 sm:px-8 sm:pt-10"
            >
              {t.id === "workspace" ? (
                <>
                  <TitleRow
                    controller={ctl}
                    onShare={openShare}
                    onDesigns={() => setDesignsOpen(true)}
                  />
                  <NoticeBanner className="mt-6" onRerun={rerunCurrent} />
                  <div className="mt-6 flex flex-col gap-4">
                    <GuideStrip onRun={() => ctl.run()} />
                    <ResultHeadline
                      onRun={() => ctl.run()}
                      onTryFix={(id) => openPreset(store, ctl, id)}
                    />
                  </div>
                  <Results />
                  <Card
                    data-testid="workspace-panel"
                    className="mt-4 grid grid-cols-1 overflow-hidden min-[900px]:h-[max(640px,60vh)] min-[900px]:grid-cols-[1fr_384px]"
                  >
                    <div className="min-w-0">
                      {!wide && (
                        <p className="border-b border-gray-400 bg-bg-100 px-4 py-3 text-[13px] text-gray-900">
                          Read-only diagram: the design playground (drag, add, connect, edit) needs
                          a wider screen. On mobile you can switch presets, run and tap a box to
                          inspect it.
                        </p>
                      )}
                      <div className="h-[420px] min-[768px]:h-[520px] min-[900px]:h-full">
                        <Canvas />
                      </div>
                      {!wide && <BoxList />}
                    </div>
                    <aside
                      id="inspector-panel"
                      aria-label="Inspector"
                      className="min-h-0 min-w-0 overflow-y-auto border-t min-[900px]:border-t-0 min-[900px]:border-l"
                    >
                      <Inspector />
                    </aside>
                  </Card>
                  <Timeline />
                  <div className="mt-4 grid grid-cols-[minmax(0,1fr)] gap-4 lg:grid-cols-[minmax(0,1.45fr)_minmax(0,1fr)]">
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
                  <CompareTab onShare={openShare} />
                </>
              )}
            </TabsContent>
          ))}
        </Tabs>
        {shareOpen && (
          <ShareDialog
            open
            onOpenChange={(o) => {
              setShareOpen(o);
              if (!o) setTimeout(() => shareOpener.current?.focus());
            }}
          />
        )}
        {designsOpen && (
          <DesignsDialog
            open
            onOpenChange={setDesignsOpen}
            onOpen={(id) => location.assign(fragmentFor({ kind: "design", id }))}
            onOpenDesign={onOpenDesign}
          />
        )}
      </WorkspaceTabsContext.Provider>
    </WorkspaceProvider>
  );
}
