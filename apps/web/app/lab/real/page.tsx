"use client";

import { createRealClient, NOT_CLI, type Session } from "@failcraft/engine-client/real";
import type { FlashSaleSummary, RunUpdate } from "@failcraft/schema-ts";
import {
  CHECK_LABEL,
  CHECK_ORDER,
  checkValue,
  fmtDuration,
  parseSummary,
  witnessGroups,
} from "@failcraft/sim-flashsale-ui";
import Link from "next/link";
import { useEffect, useRef, useState } from "react";
import { PredictionTable } from "@/components/real/prediction-table";
import { Stat } from "@/components/stat";
import { Badge } from "@/components/ui/badge";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";

type Status = "Connecting" | "Ready" | "Running" | "Done" | "Cancelled" | `Error: ${string}`;
interface Stats {
  sent: number;
  ok: number;
  soldOut: number;
  errors: number;
  p99: number | null;
}
const ZERO: Stats = { sent: 0, ok: 0, soldOut: 0, errors: 0, p99: null };
const CLI_COMMAND = "failcraft up flashsale";
const STATUS_TEXT = { fail: "FAIL", pass: "PASS", warn: "WARN" } as const;

/** Sums the buyers box's `requests_total` counters and keeps the last `latency_ns` p99. */
function addUpdates(prev: Stats, updates: RunUpdate[], buyers: string): Stats {
  const next = { ...prev };
  const prefix = `requests_total{box="${buyers}",`;
  const latency = `latency_ns{box="${buyers}"}`;
  for (const u of updates) {
    if (u.type !== "metrics") continue;
    for (const b of u.buckets) {
      for (const [id, n] of Object.entries(b.counters)) {
        if (!id.startsWith(prefix)) continue;
        next.sent += n;
        const outcome = /outcome="([^"]+)"/.exec(id)?.[1];
        if (outcome === "ok") next.ok += n;
        else if (outcome === "sold_out") next.soldOut += n;
        else if (outcome === "error" || outcome === "timeout") next.errors += n;
      }
      if (b.histograms[latency]) next.p99 = b.histograms[latency].p99_ns;
    }
  }
  return next;
}

/** "req #a and #b both read stock = v" when the first oversold witness opens with two reads. */
function witnessText(s: FlashSaleSummary): string | null {
  const [a, b] = witnessGroups(s, "oversold")[0] ?? [];
  if (a?.kind.type !== "read" || b?.kind.type !== "read") return null;
  return `req #${a.buyer} and #${b.buyer} both read stock = ${a.kind.value}`;
}

function RunLocally() {
  const [copied, setCopied] = useState(false);
  const copy = async () => {
    try {
      await navigator.clipboard.writeText(CLI_COMMAND);
      setCopied(true);
    } catch {
      setCopied(false); // the command is visible text, so it can still be selected by hand
    }
  };
  return (
    <Card data-testid="run-locally">
      <CardHeader>
        <CardTitle>Run it locally</CardTitle>
      </CardHeader>
      <CardContent className="grid gap-3 text-sm">
        <p className="text-gray-900">
          Real mode needs the failcraft CLI. Start the stack, then open the link it prints.
        </p>
        <div className="flex items-center gap-2">
          <code className="min-w-0 flex-1 overflow-x-auto rounded-md bg-gray-100 px-3 py-2 font-mono">
            {CLI_COMMAND}
          </code>
          <Button type="button" variant="outline" onClick={copy}>
            {copied ? "Copied" : "Copy"}
          </Button>
        </div>
        <Link href="/docs/run-locally/" className="text-accent underline">
          Read the run-locally guide
        </Link>
      </CardContent>
    </Card>
  );
}

export default function RealLab() {
  const client = useRef<ReturnType<typeof createRealClient>>(undefined);
  const active = useRef<{ cancel(): void }>(undefined);
  const [session, setSession] = useState<Session>();
  const [status, setStatus] = useState<Status>("Connecting");
  const [stats, setStats] = useState<Stats>(ZERO);
  const [stopping, setStopping] = useState(false);
  const [summary, setSummary] = useState<FlashSaleSummary | null | undefined>();
  const [prediction, setPrediction] = useState<Extract<RunUpdate, { type: "prediction" }>>();

  useEffect(() => {
    const c = createRealClient();
    client.current = c;
    // Static hosting has no /api/session; skip the request (it only logs a 404).
    if (!/^(localhost|127\.0\.0\.1|\[::1\])$/.test(location.hostname)) {
      setStatus(`Error: ${NOT_CLI}`);
      return () => c.dispose();
    }
    c.session().then(
      (s) => {
        setSession(s);
        setStatus("Ready");
      },
      (e: Error) => setStatus(`Error: ${e.message}`),
    );
    return () => {
      active.current?.cancel();
      c.dispose();
    };
  }, []);

  const stack = session?.stack ?? null;
  const running = status === "Running";
  const buyers = (
    stack?.default_request.params as { design?: { boxes: { id: string; kind: string }[] } }
  )?.design?.boxes.find((b) => b.kind === "buyers")?.id;

  function run() {
    if (!(client.current && stack && buyers)) return;
    setStats(ZERO);
    setSummary(undefined);
    setPrediction(undefined);
    setStatus("Running");
    const h = client.current.run(
      stack.default_request,
      (updates) => {
        if (active.current !== h) return;
        setStats((previous) => addUpdates(previous, updates, buyers));
        const next = updates.findLast((u) => u.type === "prediction");
        if (next) setPrediction(next);
      },
      undefined,
      setStopping,
    );
    active.current = h;
    h.done.then(
      (s) => {
        if (active.current !== h) return;
        setSummary(parseSummary(s.sim_summary));
        setStatus("Done");
      },
      (e: Error) => {
        if (active.current === h) setStatus(`Error: ${e.message}`);
      },
    );
  }

  function cancel() {
    const h = active.current;
    active.current = undefined; // its rejection is then ignored
    h?.cancel();
    setStopping(false);
    setStatus("Cancelled");
  }

  const rows = summary
    ? CHECK_ORDER.flatMap((id) => summary.checks.find((c) => c.id === id) ?? [])
    : [];
  const witness = summary ? witnessText(summary) : null;

  return (
    <div className="mx-auto max-w-[1440px] px-8 pb-20 pt-10">
      <h1 className="text-balance text-[32px] font-semibold leading-10 tracking-[-1.28px]">
        Real mode
      </h1>
      <p className="text-pretty mt-2 max-w-[720px] text-base leading-6 text-gray-900">
        The same buyers, sent over HTTP to the services running in your local Docker.
      </p>

      {!session && status.startsWith("Error") && (
        <div className="mt-8 max-w-[720px]">
          <RunLocally />
        </div>
      )}
      <div className="mt-8 grid items-start gap-6 lg:grid-cols-[360px_1fr]">
        <Card>
          <CardHeader>
            <CardTitle>Stack</CardTitle>
          </CardHeader>
          <CardContent className="grid gap-4">
            <div aria-live="polite">
              <div className="text-[13px] text-gray-900">Status</div>
              <div
                data-testid="status"
                className={`mt-1 text-sm ${status.startsWith("Error") ? (session ? "text-red" : "text-amber") : ""}`}
              >
                {!session && status.startsWith("Error")
                  ? status.replace("Error: ", "Not running: ")
                  : status}
              </div>
            </div>
            {stopping && (
              <p role="status" data-testid="stopping" className="text-sm">
                The previous run is still stopping. Retrying the start every second.
              </p>
            )}
            {stack && (
              <>
                <div>
                  <div className="text-[13px] text-gray-900">Design</div>
                  <div data-testid="design-id" className="mt-1 font-mono text-sm">
                    {stack.design_id}
                  </div>
                </div>
                <ul className="grid gap-1 text-sm" aria-label="Services">
                  {stack.services.map((s) => (
                    <li key={s.name} className="font-mono">
                      {s.name} ({s.kind}): {s.state}, {s.health}
                    </li>
                  ))}
                </ul>
              </>
            )}
            <div className="flex gap-2">
              <Button
                type="button"
                className="flex-1"
                disabled={running || !stack || !buyers}
                onClick={run}
              >
                Run
              </Button>
              {running && (
                <Button type="button" variant="outline" onClick={cancel}>
                  Cancel
                </Button>
              )}
            </div>
          </CardContent>
        </Card>

        <div className="grid min-w-0 gap-6">
          <Card>
            <CardHeader>
              <Badge variant="accent">measured (real)</Badge>
            </CardHeader>
            <CardContent className="grid gap-6 sm:grid-cols-5">
              <Stat label="Sent" value={String(stats.sent)} testId="sent" />
              <Stat label="OK" value={String(stats.ok)} testId="ok" />
              <Stat label="Sold out" value={String(stats.soldOut)} testId="sold-out" />
              <Stat label="Errors" value={String(stats.errors)} testId="errors" />
              <Stat
                label="p99 latency"
                value={stats.p99 === null ? "—" : fmtDuration(stats.p99)}
                testId="p99"
              />
            </CardContent>
          </Card>

          {summary === null && <p role="alert">Couldn't read the run's results.</p>}
          {summary && (
            <Card>
              <CardHeader>
                <CardTitle>Correctness checks</CardTitle>
              </CardHeader>
              <CardContent className="grid gap-4">
                <table className="w-full text-left text-sm">
                  <thead>
                    <tr className="text-[13px] text-gray-900">
                      <th className="py-2 font-normal">Check</th>
                      <th className="py-2 font-normal">Status</th>
                      <th className="py-2 font-normal">Value</th>
                    </tr>
                  </thead>
                  <tbody>
                    {rows.map((c) => (
                      <tr key={c.id} data-testid={`check-${c.id}`}>
                        <td className="py-2">{CHECK_LABEL[c.id]}</td>
                        <td className="py-2 font-mono">{STATUS_TEXT[c.status]}</td>
                        <td className="py-2 font-mono tabular-nums">
                          {checkValue(c)}
                          {c.estimate && " (estimate)"}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
                {witness && (
                  <p data-testid="witness" className="font-mono text-sm">
                    {witness}
                  </p>
                )}
              </CardContent>
            </Card>
          )}
          {status === "Done" && (
            <Card className="min-w-0 p-5">
              <PredictionTable
                profile={prediction?.profile}
                predictions={prediction?.predictions ?? []}
              />
            </Card>
          )}
        </div>
      </div>
    </div>
  );
}
