"use client";

import type { RunRequest } from "@failcraft/schema-ts";
import { useEffect, useState } from "react";
import { Stat } from "@/components/stat";
import { Card, CardContent } from "@/components/ui/card";
import { getEngineClient } from "@/lib/engine";

/** URL fragment (base64url of the request JSON, without the `#`) to a request. */
function decode(fragment: string): RunRequest {
  const bytes = Uint8Array.from(atob(fragment.replace(/-/g, "+").replace(/_/g, "/")), (c) =>
    c.charCodeAt(0),
  );
  return JSON.parse(new TextDecoder().decode(bytes));
}

/** Runs the RunRequest in the URL fragment. Used by the cross-browser determinism tests. */
export default function RunPage() {
  const [status, setStatus] = useState("Idle");
  const [events, setEvents] = useState("");
  const [resultHash, setResultHash] = useState("");
  const [outputHash, setOutputHash] = useState("");

  useEffect(() => {
    const fragment = window.location.hash.slice(1);
    if (!fragment) return;
    let live = true;
    let cancel = () => {};
    try {
      const h = getEngineClient().run(decode(fragment), (updates) => {
        for (const u of updates) {
          if (live && u.type === "progress") setEvents(String(u.events_processed));
        }
      });
      cancel = h.cancel;
      setStatus("Running");
      h.done.then(
        (s) => {
          if (!live) return;
          setEvents(String(s.events_processed));
          setResultHash(s.result_hash);
          setOutputHash(s.output_hash);
          setStatus("Done");
        },
        (e: Error) => {
          if (live) setStatus(`Error: ${e.message}`);
        },
      );
    } catch (e) {
      setStatus(`Error: ${(e as Error).message}`);
    }
    return () => {
      live = false;
      cancel();
    };
  }, []);

  return (
    <div className="mx-auto max-w-[1440px] px-8 pb-20 pt-10">
      <h1 className="text-balance text-[32px] font-semibold leading-10 tracking-[-1.28px]">
        Run a request
      </h1>
      <p className="text-pretty mt-2 max-w-[720px] text-base leading-6 text-gray-900">
        Runs the request in the URL fragment: <code className="font-mono">#</code> followed by the
        base64url-encoded <code className="font-mono">RunRequest</code> JSON.
      </p>
      <Card className="mt-8">
        <CardContent className="grid gap-6 sm:grid-cols-2 lg:grid-cols-4">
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
          <Stat label="Result hash" value={resultHash} testId="result-hash" />
          <Stat label="Output hash" value={outputHash} testId="output-hash" />
        </CardContent>
      </Card>
    </div>
  );
}
