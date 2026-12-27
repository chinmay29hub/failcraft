"use client";

import type { BucketSnapshot, RunRequest } from "@failcraft/schema-ts";
import { type FormEvent, useEffect, useRef, useState } from "react";
import { Stat } from "@/components/stat";
import { Button } from "@/components/ui/button";
import { Card, CardContent, CardHeader, CardTitle } from "@/components/ui/card";
import { getEngineClient } from "@/lib/engine";

const SEED_RE = /^[0-9a-f]{16}$/;
const ms = (ns: number) => `${(ns / 1e6).toFixed(2)} ms`;
const inputCls =
  "h-10 w-full rounded-md bg-bg-100 px-3 font-mono text-sm shadow-[var(--line)] placeholder:text-gray-700";

type Status = "Idle" | "Running" | "Done" | "Cancelled" | `Error: ${string}`;

function Field({ label, ...input }: { label: string } & React.ComponentProps<"input">) {
  return (
    <div className="grid gap-1.5">
      <label htmlFor={input.name} className="text-[13px] text-gray-900">
        {label}
      </label>
      <input id={input.name} className={inputCls} autoComplete="off" {...input} />
    </div>
  );
}

export default function ToyLab() {
  const [arrival, setArrival] = useState("800");
  const [service, setService] = useState("1000");
  const [duration, setDuration] = useState("10000");
  const [seed, setSeed] = useState("000000000000002a");
  const [problem, setProblem] = useState("");
  const [status, setStatus] = useState<Status>("Idle");
  const [events, setEvents] = useState("");
  const [hash, setHash] = useState("");
  const [bucket, setBucket] = useState<BucketSnapshot>();
  const active = useRef<{ cancel(): void }>(undefined);

  useEffect(() => () => active.current?.cancel(), []);

  function cancel() {
    const h = active.current;
    active.current = undefined; // the run's rejection is then ignored
    h?.cancel();
    setStatus("Cancelled");
  }

  function run(e: FormEvent) {
    e.preventDefault();
    const [lambda, mu, durationMs] = [arrival, service, duration].map(Number);
    const invalid = (id: string, msg: string) => {
      setProblem(msg);
      document.getElementById(id)?.focus(); // focus the first error
    };
    if (!(lambda > 0))
      return invalid("arrival_rate_per_s", "Arrival rate must be a positive number.");
    if (!(mu > 0)) return invalid("service_rate_per_s", "Service rate must be a positive number.");
    if (!(Number.isInteger(durationMs) && durationMs > 0)) {
      return invalid("duration_ms", "Duration must be a positive whole number of ms.");
    }
    if (!SEED_RE.test(seed)) return invalid("seed", "Seed must be 16 lowercase hex characters.");
    setProblem("");
    setStatus("Running");
    setEvents("");
    setHash("");
    setBucket(undefined);
    const request: RunRequest = {
      schema_version: 1,
      sim: "toy.single-queue",
      engine: "exact",
      seed,
      duration_ms: durationMs,
      params: { arrival_rate_per_s: lambda, service_rate_per_s: mu },
      options: { bucket_ms: 100, max_events: 50_000_000 },
    };
    try {
      const h = getEngineClient().run(request, (updates) => {
        for (const u of updates) {
          if (u.type === "progress") setEvents(String(u.events_processed));
          else if (u.type === "metrics") setBucket(u.buckets.at(-1) ?? undefined);
        }
      });
      active.current = h;
      h.done.then(
        (s) => {
          if (active.current !== h) return;
          setEvents(String(s.events_processed));
          setHash(s.result_hash);
          setStatus("Done");
        },
        (err: Error) => {
          if (active.current === h) setStatus(`Error: ${err.message}`);
        },
      );
    } catch (err) {
      setStatus(`Error: ${(err as Error).message}`);
    }
  }

  const rows: [string, string][] = bucket
    ? [
        ...Object.entries(bucket.counters).map(([k, v]): [string, string] => [k, String(v)]),
        ...Object.entries(bucket.gauges).map(([k, v]): [string, string] => [k, String(v)]),
        ...Object.entries(bucket.histograms).flatMap(([k, h]): [string, string][] => [
          [`${k} p50`, ms(h.p50_ns)],
          [`${k} p95`, ms(h.p95_ns)],
          [`${k} p99`, ms(h.p99_ns)],
        ]),
      ]
    : [];

  return (
    <div className="mx-auto max-w-[1440px] px-8 pb-20 pt-10">
      <h1 className="text-balance text-[32px] font-semibold leading-10 tracking-[-1.28px]">
        Toy lab
      </h1>
      <p className="text-pretty mt-2 max-w-[720px] text-base leading-6 text-gray-900">
        A single-server queue running in the Rust engine, compiled to WebAssembly. Same seed, same
        hash, in every browser.
      </p>

      <div className="mt-8 grid items-start gap-6 lg:grid-cols-[360px_1fr]">
        <Card>
          <CardHeader>
            <CardTitle>Run</CardTitle>
          </CardHeader>
          <CardContent>
            <form onSubmit={run} className="grid gap-4" noValidate>
              <Field
                label="Arrival rate λ (per second)"
                name="arrival_rate_per_s"
                type="number"
                inputMode="decimal"
                min="0"
                step="any"
                value={arrival}
                onChange={(e) => setArrival(e.target.value)}
              />
              <Field
                label="Service rate μ (per second)"
                name="service_rate_per_s"
                type="number"
                inputMode="decimal"
                min="0"
                step="any"
                value={service}
                onChange={(e) => setService(e.target.value)}
              />
              <Field
                label="Duration (ms)"
                name="duration_ms"
                type="number"
                inputMode="numeric"
                min="1"
                step="1"
                value={duration}
                onChange={(e) => setDuration(e.target.value)}
              />
              <Field
                label="Seed"
                name="seed"
                spellCheck={false}
                aria-invalid={problem.startsWith("Seed") ? true : undefined}
                value={seed}
                onChange={(e) => setSeed(e.target.value)}
              />
              {problem && (
                <p role="alert" className="text-[13px] text-red">
                  {problem}
                </p>
              )}
              <div className="flex gap-2">
                <Button type="submit" className="flex-1" disabled={status === "Running"}>
                  Run
                </Button>
                {status === "Running" && (
                  <Button type="button" variant="outline" onClick={cancel}>
                    Cancel
                  </Button>
                )}
              </div>
            </form>
          </CardContent>
        </Card>

        <div className="grid gap-6">
          <Card>
            <CardContent className="grid gap-6 sm:grid-cols-3">
              <div aria-live="polite">
                <div className="text-[13px] text-gray-900">Status</div>
                <div
                  data-testid="status"
                  className={`mt-1 text-sm ${status.startsWith("Error") ? "text-red" : ""}`}
                >
                  {status}
                </div>
              </div>
              <Stat label="Events processed" value={events} testId="events" />
              <Stat label="Result hash" value={hash} testId="result-hash" />
            </CardContent>
          </Card>

          <Card>
            <CardHeader>
              <CardTitle>Latest bucket</CardTitle>
            </CardHeader>
            <CardContent>
              {rows.length ? (
                <table className="w-full text-left">
                  <thead className="text-[13px] text-gray-900">
                    <tr>
                      <th scope="col" className="pb-2 font-normal">
                        Metric
                      </th>
                      <th scope="col" className="pb-2 text-right font-normal">
                        Value
                      </th>
                    </tr>
                  </thead>
                  <tbody className="font-mono tabular-nums">
                    {rows.map(([k, v]) => (
                      <tr key={k} className="border-t border-gray-400">
                        <td className="py-2 pr-4 break-all">{k}</td>
                        <td className="py-2 text-right">{v}</td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              ) : (
                <p className="text-gray-900">Run a simulation to see metrics.</p>
              )}
            </CardContent>
          </Card>
        </div>
      </div>
    </div>
  );
}
