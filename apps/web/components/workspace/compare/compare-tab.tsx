"use client";

import type { CheckStatus } from "@failcraft/schema-ts";
import { checkRows, MODE_LABEL, metricRows, SIM_ID } from "@failcraft/sim-flashsale-ui";
import { CircleCheck, GitCompare, OctagonX, TriangleAlert } from "lucide-react";
import dynamic from "next/dynamic";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { ImportButton } from "@/components/workspace/import-button";
import { TabSkeleton } from "@/components/workspace/tab-skeleton";
import { useWorkspaceTabs } from "@/components/workspace/workspace";
import { type CompareRun, compareWarnings, toCompareRuns } from "@/lib/workspace/compare";
import type { Imported } from "@/lib/workspace/files";
import { defaultPair, runBlurb, runFacts } from "@/lib/workspace/run-label";
import {
  dedupeRuns,
  getRun,
  listRuns,
  modeOf,
  onRunsChanged,
  type RunMeta,
  type RunRecord,
  saveRun,
} from "@/lib/workspace/storage";
import { relativeTime } from "@/lib/workspace/time";

// uPlot loads only here, in its own chunk, so it stays out of the page's initial JS.
const CompareCharts = dynamic(() => import("./compare-charts"), {
  ssr: false,
  loading: () => (
    <p aria-busy="true" className="mt-4 text-sm text-gray-900">
      Loading charts…
    </p>
  ),
});

const MAX = 4;

/** Line dash per run, A to D; the legend and the charts share it. */
export const SERIES_DASH: number[][] = [[], [6, 4], [2, 3], [8, 3, 2, 3]];

type List =
  | { status: "loading" }
  | { status: "error"; message: string }
  | { status: "ok"; runs: RunMeta[] };

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));

const STATUS: Record<CheckStatus, { text: string; icon: typeof CircleCheck; tone: string }> = {
  fail: { text: "FAIL", icon: OctagonX, tone: "text-red" },
  pass: { text: "PASS", icon: CircleCheck, tone: "text-green" },
  warn: { text: "WARN", icon: TriangleAlert, tone: "text-amber" },
};

const TH = "h-10 px-4 text-left align-bottom text-xs font-medium text-gray-900";
const TD = "px-4 py-3 align-top";

function Swatch({ i }: { i: number }) {
  return (
    <svg aria-hidden="true" width="24" height="8" className="shrink-0">
      <line
        x1="0"
        y1="4"
        x2="24"
        y2="4"
        stroke={`var(--series-${i + 1})`}
        strokeWidth="2"
        strokeDasharray={SERIES_DASH[i].join(" ") || undefined}
      />
    </svg>
  );
}

function RunHead({ run }: { run: CompareRun }) {
  return (
    <th scope="col" className={TH}>
      <span className="font-mono text-gray-1000">{run.label}</span>
      <span className="block max-w-[200px] truncate font-normal">{run.name}</span>
    </th>
  );
}

function Status({ status }: { status: CheckStatus | null }) {
  if (!status) return <span className="text-gray-900">—</span>;
  const { text, icon: Icon, tone } = STATUS[status];
  return (
    <span className={`inline-flex items-center gap-1.5 font-mono text-xs font-medium ${tone}`}>
      <Icon aria-hidden="true" className="size-4" />
      {text}
    </span>
  );
}

function Comparison({ runs }: { runs: CompareRun[] }) {
  const warnings = useMemo(() => compareWarnings(runs), [runs]);
  const metrics = useMemo(() => metricRows(runs), [runs]);
  const checks = useMemo(() => checkRows(runs), [runs]);
  return (
    <>
      {warnings.map((w) => (
        <p key={w} role="status" className="mt-3 flex items-start gap-2 text-sm text-amber">
          <TriangleAlert aria-hidden="true" className="mt-0.5 size-4 shrink-0" />
          {w}
        </p>
      ))}
      <ul aria-label="Legend" className="mt-6 flex flex-wrap gap-x-6 gap-y-2 text-sm">
        {runs.map((r, i) => (
          <li key={r.id} className="flex items-center gap-2">
            <Swatch i={i} />
            <span className="font-mono font-medium">{r.label}</span>
            <span>{r.name}</span>
            <span className="text-gray-900">
              {MODE_LABEL[r.mode]},{" "}
              <span className="font-mono tabular-nums">seed {r.request.seed}</span>
            </span>
          </li>
        ))}
      </ul>
      <div className="mt-4 grid gap-4 lg:grid-cols-2">
        <Card className="overflow-x-auto">
          <table className="w-full text-sm">
            <caption className="px-4 pt-4 text-left text-sm text-gray-900">
              Final values. Differences are against run A.
            </caption>
            <thead className="border-b border-gray-400">
              <tr>
                <th scope="col" className={TH}>
                  Metric
                </th>
                {runs.map((r) => (
                  <RunHead key={r.id} run={r} />
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-gray-300">
              {metrics.map((m) => (
                <tr key={m.id}>
                  <th scope="row" className={`${TD} text-left font-normal`}>
                    {m.label}
                  </th>
                  {m.text.map((t, j) => (
                    <td key={runs[j].id} className={`${TD} font-mono tabular-nums`}>
                      {t}
                      {m.delta[j] !== null && (
                        <span className="block text-xs text-gray-900">{m.delta[j]}</span>
                      )}
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </Card>
        <Card className="overflow-x-auto">
          <table className="w-full text-sm">
            <caption className="px-4 pt-4 text-left text-sm text-gray-900">
              Correctness checks per run.
            </caption>
            <thead className="border-b border-gray-400">
              <tr>
                <th scope="col" className={TH}>
                  Check
                </th>
                {runs.map((r) => (
                  <RunHead key={r.id} run={r} />
                ))}
              </tr>
            </thead>
            <tbody className="divide-y divide-gray-300">
              {checks.map((c) => (
                <tr key={c.id}>
                  <th scope="row" className={`${TD} text-left font-normal`}>
                    {c.label}
                    {c.differs && (
                      <span className="ml-2 rounded-md bg-gray-100 px-1.5 py-0.5 text-xs text-gray-1000 shadow-[var(--line)]">
                        Differs
                      </span>
                    )}
                  </th>
                  {c.statuses.map((s, j) => (
                    <td key={runs[j].id} className={TD}>
                      <Status status={s} />
                    </td>
                  ))}
                </tr>
              ))}
            </tbody>
          </table>
        </Card>
      </div>
      <CompareCharts runs={runs} />
    </>
  );
}

/** Two to four saved runs side by side: picker, warnings, final values, checks and charts. */
export function CompareTab({
  onShare,
}: {
  onShare?: (e: React.MouseEvent<HTMLElement>) => void;
} = {}) {
  const { setTab } = useWorkspaceTabs();
  const [list, setList] = useState<List>({ status: "loading" });
  const [selected, setSelected] = useState<string[]>([]);
  const [runs, setRuns] = useState<CompareRun[] | null>(null);
  const [error, setError] = useState<string | null>(null);

  const latest = useRef(0);
  const load = useCallback(() => {
    const n = ++latest.current;
    listRuns(SIM_ID).then(
      (all) => {
        if (n !== latest.current) return; // a newer load superseded this one; its ids may be deleted
        const runs = dedupeRuns(all);
        setList({ status: "ok", runs });
        setSelected(defaultPair(runs));
      },
      (e) => setList({ status: "error", message: message(e) }),
    );
  }, []);
  useEffect(load, [load]);
  // Runs are saved after they finish, maybe after this tab opened; saves and deletes reload it.
  useEffect(() => onRunsChanged(load), [load]);

  useEffect(() => {
    setError(null);
    if (selected.length < 2) {
      setRuns(null);
      return;
    }
    let live = true;
    Promise.all(selected.map(getRun))
      .then((recs) => {
        if (!live) return;
        if (recs.some((r) => !r)) throw new Error("That run is no longer saved.");
        setRuns(toCompareRuns(recs as RunRecord[]));
      })
      .catch((e) => live && setError(message(e)));
    return () => {
      live = false;
    };
  }, [selected]);

  const onImported = async (i: Imported) => {
    if (i.kind !== "run") return;
    await saveRun(i.record);
  };

  const toggle = (id: string) =>
    setSelected((s) => (s.includes(id) ? s.filter((x) => x !== id) : [...s, id]));

  if (list.status === "loading") return <TabSkeleton label="Loading runs" />;
  if (list.status === "error") return <p className="text-sm text-gray-900">{list.message}</p>;
  if (list.runs.length < 2)
    return (
      <div className="flex flex-col gap-2">
        <GitCompare aria-hidden="true" className="size-6 text-gray-900" />
        <h2 className="text-xl leading-[26px] font-semibold tracking-[-0.4px] text-gray-1000">
          Compare runs
        </h2>
        <p className="max-w-[720px] text-base leading-6 text-gray-1000">
          Compare needs at least two saved runs. Run a design twice with one setting changed, or
          import a run file.
        </p>
        <div className="mt-2 flex flex-wrap items-start gap-2">
          <Button variant="outline" onClick={() => setTab("workspace")}>
            Go to Workspace
          </Button>
          <ImportButton label="Import run file" accept="run" onImported={onImported} />
        </div>
      </div>
    );

  const picked = list.runs
    .filter((r) => selected.includes(r.id))
    .sort((a, b) => a.createdAt - b.createdAt);
  return (
    <>
      {onShare && (
        <div className="mb-4 flex justify-end">
          <Button variant="outline" onClick={onShare}>
            Share
          </Button>
        </div>
      )}
      {picked.length >= 2 && (
        <p role="status" className="mb-6 flex flex-wrap gap-x-3 gap-y-1 text-base font-medium">
          {picked.map((r, i) => {
            const { oversold, strategy } = runFacts(r);
            return (
              <span key={r.id}>
                {i > 0 && <span className="mr-3 text-gray-900">vs</span>}
                {strategy ?? r.name}:{" "}
                <span className={oversold ? "text-red" : undefined}>
                  {oversold === null ? "no result" : `${oversold} oversold`}
                </span>
              </span>
            );
          })}
        </p>
      )}
      <fieldset className="min-w-0">
        <legend className="mb-3 text-sm font-medium">Runs to compare</legend>
        <Card className="divide-y divide-gray-300">
          {list.runs.map((r) => {
            const checked = selected.includes(r.id);
            return (
              <label
                key={r.id}
                className="flex min-h-12 cursor-pointer flex-wrap items-center gap-x-3 gap-y-1 px-4 py-2 text-sm has-disabled:cursor-default has-disabled:text-gray-900"
              >
                <input
                  type="checkbox"
                  checked={checked}
                  disabled={!checked && selected.length >= MAX}
                  onChange={() => toggle(r.id)}
                  className="size-4 shrink-0 accent-[var(--accent)]"
                />
                <span className="min-w-0 wrap-anywhere font-medium">{r.name}</span>
                <span className="font-mono text-xs tabular-nums">{runBlurb(r)}</span>
                <span className="min-w-0 basis-full text-gray-900 sm:basis-auto">
                  {relativeTime(r.createdAt)}, {MODE_LABEL[modeOf(r)]},{" "}
                  <span className="font-mono tabular-nums">seed {r.summary.seed}</span>
                </span>
              </label>
            );
          })}
        </Card>
      </fieldset>
      {selected.length < 2 && <p className="mt-4 text-sm text-gray-900">Pick two to four runs.</p>}
      {error && <p className="mt-4 text-sm text-gray-900">{error}</p>}
      {selected.length >= 2 && runs && <Comparison runs={runs} />}
    </>
  );
}
