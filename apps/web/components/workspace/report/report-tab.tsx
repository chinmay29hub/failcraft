"use client";

import type { FlashSaleParams } from "@failcraft/schema-ts";
import { buildReport, parseSummary, SIM_ID } from "@failcraft/sim-flashsale-ui";
import { TriangleAlert } from "lucide-react";
import { type ReactNode, useEffect, useMemo, useState } from "react";
import { Button } from "@/components/ui/button";
import { useWorkspaceTabs } from "@/components/workspace/workspace";
import { useWorkspace } from "@/components/workspace/workspace-provider";
import { reportMarkdown, reproduceBase } from "@/lib/report/markdown";
import { type ReportSources, reportSources } from "@/lib/report/sources";
import { download, encodeFile, exportName, fileSlug, toRunFile } from "@/lib/workspace/files";
import { withLayout } from "@/lib/workspace/load";
import { encodeShare, MAX_SHARE_URL, shareUrl } from "@/lib/workspace/share";
import { getRun, listRuns, modeOf } from "@/lib/workspace/storage";
import { isStale, type WorkspaceState } from "@/lib/workspace/store";
import { ReportView } from "./report-view";

/** The run's own design as a share link from origin + path (P10-15: the run's engine), or `null` when too long. */
async function reproduceLink({
  doc,
  run,
}: Pick<WorkspaceState, "doc" | "run">): Promise<string | null> {
  if (!run.request || !run.summary) return null;
  const encoded = await encodeShare({
    v: 1,
    engine_version: run.summary.engine_version,
    doc: { ...doc, request: run.request },
  });
  const url = shareUrl(reproduceBase(location.href), encoded);
  return url.length > MAX_SHARE_URL ? null : url;
}

function Notice({ children }: { children: ReactNode }) {
  return (
    <>
      <h1 className="text-xl font-semibold tracking-[-0.4px]">Report</h1>
      <div className="mt-4 flex flex-wrap items-center gap-3 text-sm text-gray-900">{children}</div>
    </>
  );
}

export default function ReportTab({ sources }: { sources: ReportSources }) {
  const { setTab } = useWorkspaceTabs();
  const live = useWorkspace((s) => ({ run: s.run, doc: s.doc }));
  const stale = useWorkspace(isStale);
  // After a reload nothing has run yet: report the newest stored run of this design instead.
  const [stored, setStored] = useState<Pick<WorkspaceState, "doc" | "run"> | null>(null);
  useEffect(() => {
    if (live.run.status !== "idle") return;
    let on = true;
    listRuns(SIM_ID)
      .then(async (runs) => {
        const meta = runs.find((r) => r.doc.name === live.doc.name && modeOf(r) !== "real");
        const rec = meta && (await getRun(meta.id));
        const parsed = rec && parseSummary(rec.summary.sim_summary);
        if (on && rec && parsed)
          setStored({
            doc: rec.doc,
            run: {
              status: "done",
              request: rec.doc.request,
              runId: rec.id,
              buckets: rec.buckets,
              summary: rec.summary,
              parsed,
              mode: rec.mode,
            },
          });
      })
      .catch(() => {});
    return () => {
      on = false;
    };
  }, [live.run.status, live.doc.name]);
  const { run, doc } = live.run.status === "idle" && stored ? stored : live;
  const [reproduceUrl, setReproduceUrl] = useState<string | null | undefined>(undefined);

  const { request, summary } = run;
  const done = run.status === "done" && request && summary;
  const report = useMemo(() => {
    if (!request || !summary) return null;
    const model = buildReport({
      name: doc.name,
      preset: doc.preset,
      request,
      // The store already validated it; `buildReport` would throw on a missing one.
      summary: { ...summary, sim_summary: run.parsed ?? {} },
      buckets: run.buckets,
      mode: run.mode,
    });
    const { design } = request.params as FlashSaleParams;
    const layout = withLayout({ ...doc, request }).layout;
    const kinds = design.boxes.map((b) => b.kind);
    return { model, design, layout, links: reportSources(sources, doc.preset, kinds) };
  }, [request, summary, run.parsed, run.buckets, run.mode, doc, sources]);

  useEffect(() => {
    if (!done) return;
    let live = true;
    setReproduceUrl(undefined);
    reproduceLink({ doc, run }).then(
      (url) => live && setReproduceUrl(url),
      () => live && setReproduceUrl(null),
    );
    return () => {
      live = false;
    };
  }, [done, doc, run]);

  if (run.status === "running") return <Notice>Waiting for the run to finish…</Notice>;
  if (run.status === "error") return <Notice>{run.error}</Notice>;
  if (!done || !report)
    return (
      <Notice>
        <p>No run to report yet. Run the design in the Workspace tab.</p>
        <Button variant="outline" onClick={() => setTab("workspace")}>
          Go to Workspace
        </Button>
      </Notice>
    );

  const downloadMarkdown = async () => {
    const md = reportMarkdown(report.model, {
      sources: report.links,
      reproduceUrl: await reproduceLink({ doc, run }).catch(() => null),
      generatedAt: new Date().toISOString().slice(0, 10),
    });
    download(
      `failcraft-report-${fileSlug(doc.name)}-${summary.seed}.md`,
      new TextEncoder().encode(md),
      "text/markdown",
    );
  };
  const downloadRunFile = async () => {
    const file = toRunFile({
      doc: { ...doc, request },
      summary,
      buckets: run.buckets,
      mode: run.mode ?? request.engine,
    });
    download(
      exportName(doc.name, "run", summary.seed),
      await encodeFile(file, true),
      "application/gzip",
    );
  };

  return (
    <div className="flex flex-col">
      <div className="mb-8 flex flex-wrap gap-3 print:hidden">
        <Button onClick={downloadMarkdown}>Download Markdown</Button>
        <Button variant="outline" onClick={downloadRunFile}>
          Download run file
        </Button>
        <Button variant="outline" onClick={() => window.print()}>
          Print or save as PDF
        </Button>
      </div>
      {stale && (
        <p className="mb-6 flex items-center gap-2 rounded-xl bg-bg-100 px-4 py-3 text-sm shadow-[var(--line)]">
          <TriangleAlert aria-hidden="true" className="size-4 shrink-0 text-amber" />
          The design changed after this run. This report describes the run, not the edited design.
        </p>
      )}
      <ReportView
        model={report.model}
        design={report.design}
        layout={report.layout}
        sources={report.links}
        reproduceUrl={reproduceUrl}
      />
    </div>
  );
}
