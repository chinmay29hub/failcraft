"use client";

import type { RunSummary } from "@failcraft/schema-ts";
import { fmtCount, MODE_LABEL, parseSummary, SIM_ID } from "@failcraft/sim-flashsale-ui";
import { CircleCheck, OctagonX } from "lucide-react";
import dynamic from "next/dynamic";
import { useCallback, useEffect, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
  DialogTrigger,
} from "@/components/ui/dialog";
import { useConfirm } from "@/components/workspace/confirm";
import { ImportButton } from "@/components/workspace/import-button";
import { TabSkeleton } from "@/components/workspace/tab-skeleton";
import type { WorkspaceDoc } from "@/lib/workspace/doc";
import { download, encodeFile, exportName, type Imported, toRunFile } from "@/lib/workspace/files";
import { runBlurb } from "@/lib/workspace/run-label";
import {
  dedupeRuns,
  deleteRun,
  getRun,
  listRuns,
  MAX_RUNS,
  modeOf,
  onRunsChanged,
  type RunMeta,
  saveRun,
} from "@/lib/workspace/storage";
import { relativeTime } from "@/lib/workspace/time";

const PredictionPanel = dynamic(
  () => import("@/components/real/prediction-table").then((mod) => mod.PredictionTable),
  { ssr: false },
);

type Rows =
  | { status: "loading" }
  | { status: "error"; message: string }
  | { status: "ok"; runs: RunMeta[] };

/** Failing checks of a stored run; null when its summary has no readable checks. */
function failing(s: RunSummary): number | null {
  const parsed = s.sim_summary == null ? null : parseSummary(s.sim_summary);
  return parsed ? parsed.checks.filter((c) => c.status === "fail").length : null;
}

function Checks({ summary }: { summary: RunSummary }) {
  const n = failing(summary);
  if (n === null) return <span className="text-gray-900">—</span>;
  return n > 0 ? (
    <span className="inline-flex items-center gap-1.5 text-red">
      <OctagonX aria-hidden="true" className="size-4" />
      {n} failing
    </span>
  ) : (
    <span className="inline-flex items-center gap-1.5 text-green">
      <CircleCheck aria-hidden="true" className="size-4" />
      All pass
    </span>
  );
}

const TH = "h-10 whitespace-nowrap px-4 text-left text-xs font-medium text-gray-900";
// Version is the least useful column; drop it below 1280px so Checks is not clipped.
const HIDE = "max-xl:hidden";
const TD = "h-14 px-4 align-middle whitespace-nowrap";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

export function RunsTab({
  onOpen,
  onOpenDesign,
}: {
  onOpen(runId: string): void;
  onOpenDesign(doc: WorkspaceDoc): void;
}) {
  const [rows, setRows] = useState<Rows>({ status: "loading" });
  const [status, setStatus] = useState<string | null>(null);
  const { ask, dialog } = useConfirm();
  const [exportError, setExportError] = useState<string | null>(null);
  const load = useCallback(() => {
    listRuns(SIM_ID).then(
      (runs) => setRows({ status: "ok", runs: dedupeRuns(runs) }),
      (e) => setRows({ status: "error", message: message(e) }),
    );
  }, []);
  useEffect(load, [load]);
  // Runs are saved after they finish, maybe after this tab opened; saves and deletes reload it.
  useEffect(() => onRunsChanged(load), [load]);

  const remove = async (id: string) => {
    if (!(await ask("Delete this run? It cannot be undone."))) return;
    try {
      await deleteRun(id);
    } catch (e) {
      setRows({ status: "error", message: message(e) });
    }
  };

  const exportRun = async (id: string) => {
    setExportError(null);
    try {
      const rec = await getRun(id);
      if (!rec) throw new Error("That run is no longer saved.");
      download(
        exportName(rec.name, "run", rec.summary.seed),
        await encodeFile(toRunFile(rec), true),
        "application/gzip",
      );
    } catch (e) {
      setExportError(`Couldn't export this run: ${message(e)}`);
    }
  };

  const onImported = async (i: Imported) => {
    if (i.kind === "design") return onOpenDesign(i.doc);
    await saveRun(i.record);
    setStatus(`Imported "${i.record.name}".`);
  };

  const toolbar = (
    <div className="mb-4 flex flex-wrap items-center gap-3">
      <ImportButton label="Import file" onImported={onImported} />
      {status && (
        <p role="status" className="text-sm text-gray-900">
          {status}
        </p>
      )}
      {exportError && (
        <p role="alert" className="text-sm text-red">
          {exportError}
        </p>
      )}
    </div>
  );

  if (rows.status === "loading") return <TabSkeleton label="Loading runs" />;
  if (rows.status === "error") return <p className="text-sm text-gray-900">{rows.message}</p>;
  if (rows.runs.length === 0)
    return (
      <>
        <p className="mb-4 text-sm text-gray-900">
          No runs yet. Run a design in the Workspace tab, or import a run file.
        </p>
        {toolbar}
      </>
    );
  return (
    <>
      {dialog}
      {toolbar}
      {rows.runs.length >= MAX_RUNS && (
        <p className="mb-4 text-sm text-gray-900">
          Showing the newest {MAX_RUNS} runs. Saving another deletes the oldest, so export any you
          want to keep.
        </p>
      )}
      <Card className="overflow-x-auto">
        <table className="w-full text-sm">
          <caption className="sr-only">Saved runs, newest first</caption>
          <thead className="border-b border-gray-400">
            <tr>
              {["Run", "Mode", "Engine", "Seed", "Checks", "Events", "Result hash", "Version"].map(
                (h) => (
                  <th key={h} scope="col" className={`${TH} ${h === "Version" ? HIDE : ""}`}>
                    {h}
                  </th>
                ),
              )}
              <th scope="col" className={`${TH} sticky right-0 bg-bg-100`}>
                <span className="sr-only">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody className="divide-y divide-gray-300">
            {rows.runs.map((r) => {
              const when = relativeTime(r.createdAt);
              const mode = modeOf(r);
              return (
                <tr key={r.id}>
                  <td className={`${TD} min-w-60 max-w-80 whitespace-normal py-2`}>
                    <div className="wrap-anywhere font-medium">{r.name}</div>
                    <div className="text-xs text-gray-900">
                      {when}
                      {runBlurb(r) && ` · ${runBlurb(r)}`}
                    </div>
                  </td>
                  <td className={TD}>{MODE_LABEL[mode]}</td>
                  <td className={TD}>
                    {r.doc.request.engine === "flow" ? "Flow (estimated)" : "Exact"}
                  </td>
                  <td className={`${TD} font-mono tabular-nums`}>{r.summary.seed}</td>
                  <td className={TD}>
                    <Checks summary={r.summary} />
                  </td>
                  <td className={`${TD} font-mono tabular-nums`}>
                    {fmtCount(r.summary.events_processed)}
                  </td>
                  <td data-testid="run-hash" className={`${TD} font-mono tabular-nums`}>
                    {r.summary.result_hash}
                  </td>
                  <td className={`${TD} ${HIDE} font-mono tabular-nums`}>
                    {r.summary.engine_version}
                  </td>
                  <td
                    className={`${TD} sticky right-0 bg-bg-100 text-right shadow-[-1px_0_0_var(--gray-300)]`}
                  >
                    {mode === "real" ? (
                      <Dialog>
                        <DialogTrigger asChild>
                          <Button variant="outline" size="sm">
                            Accuracy
                          </Button>
                        </DialogTrigger>
                        <DialogContent className="max-h-[75vh] overflow-y-auto sm:max-w-5xl">
                          <DialogHeader>
                            <DialogTitle>Accuracy</DialogTitle>
                            <DialogDescription className="wrap-anywhere">
                              {r.name}
                            </DialogDescription>
                          </DialogHeader>
                          <PredictionPanel profile={r.profile} predictions={r.predictions ?? []} />
                        </DialogContent>
                      </Dialog>
                    ) : (
                      <Button
                        variant="outline"
                        size="sm"
                        aria-label={`Open run ${r.name}, ${when}`}
                        onClick={() => onOpen(r.id)}
                      >
                        Open
                      </Button>
                    )}{" "}
                    <Button
                      variant="outline"
                      size="sm"
                      aria-label={`Export run ${r.name}, ${when}`}
                      onClick={() => exportRun(r.id)}
                    >
                      Export
                    </Button>{" "}
                    <Button
                      variant="outline"
                      size="sm"
                      className="text-red hover:bg-red-bg"
                      aria-label={`Delete run ${r.name}, ${when}`}
                      onClick={() => remove(r.id)}
                    >
                      Delete
                    </Button>
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      </Card>
    </>
  );
}
