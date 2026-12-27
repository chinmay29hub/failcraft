import type { EngineInfo, RunRequest, RunSummary, RunUpdate } from "@failcraft/schema-ts";
import type { EngineClient, RunHandle } from "./client";
import { PROTOCOL_VERSION } from "./protocol";

export interface StackView {
  sim: string;
  design_id: string;
  project: string;
  services: { name: string; box: string; kind: string; state: string; health: string }[];
  default_request: RunRequest;
}
export interface Session {
  csrf: string;
  cli_version: string;
  engine: EngineInfo;
  stack: StackView | null;
}
export interface EventSourceLike {
  addEventListener(t: "updates", f: (e: { data: string }) => void): void;
  addEventListener(t: "error", f: (e: unknown) => void): void;
  close(): void;
}
export interface RealClientDeps {
  fetch?: typeof fetch;
  EventSource?: new (url: string) => EventSourceLike;
}
export interface RealClient extends EngineClient {
  session(): Promise<Session>;
  /** `onWaiting(true)` while a cancelled run is still stopping and the start is retried; `false` once that ends. */
  run(
    request: RunRequest,
    onUpdates: (u: RunUpdate[]) => void,
    onFrames?: (buffer: ArrayBuffer) => void, // unused: real runs send no frames
    onWaiting?: (waiting: boolean) => void,
  ): RunHandle;
}

/** A refused start is retried every second for up to 30 s while the previous run cleans up. */
const RETRY_MS = 1000;
const MAX_RETRIES = 30;
/** The server's 409 for a busy run slot: `{"error":"run_in_progress"}`, or its older text body. */
const isBusy = (body: string) =>
  body.includes("run_in_progress") || body.includes("another run is in progress");

export const NO_SESSION =
  "Open the link printed by `failcraft up` or `failcraft ui`: it carries a one-time token.";
export const NOT_CLI = "Real mode runs from the failcraft CLI: `failcraft up flashsale`.";

/** The same client contract as the worker client, backed by the failcraft CLI's local API. */
export function createRealClient(deps: RealClientDeps = {}): RealClient {
  const http: typeof fetch = (input, init) => (deps.fetch ?? fetch)(input, init);
  const streams = new Set<EventSourceLike>();
  const pending = new Set<(err: Error) => void>(); // settle of every run not yet finished
  let cached: Promise<Session> | undefined;

  const session = (): Promise<Session> => {
    cached ??= http("/api/session", { credentials: "same-origin" }).then(async (res) => {
      if (res.status === 401) throw new Error(NO_SESSION);
      if (res.status === 404) throw new Error(NOT_CLI);
      if (!res.ok) throw new Error(`failcraft session failed: HTTP ${res.status}`);
      return (await res.json()) as Session;
    });
    // A failure is not cached: the person may open the right link and retry.
    cached.catch(() => {
      cached = undefined;
    });
    return cached;
  };

  const info = async (): Promise<EngineInfo> => {
    const { engine } = await session();
    if (engine.protocol_version !== PROTOCOL_VERSION) {
      throw new Error(
        `engine protocol mismatch: failcraft speaks ${engine.protocol_version}, client needs ${PROTOCOL_VERSION}`,
      );
    }
    return engine;
  };

  const post = (path: string, csrf: string, body?: unknown) =>
    http(path, {
      method: "POST",
      credentials: "same-origin",
      headers: { "content-type": "application/json", "X-Failcraft-CSRF": csrf },
      body: body === undefined ? undefined : JSON.stringify(body),
    });

  return {
    session,
    info,
    run(request, onUpdates, _onFrames, onWaiting): RunHandle {
      let finished = false;
      let csrf = "";
      let id: string | undefined;
      let es: EventSourceLike | undefined;
      let resolveDone: (s: RunSummary) => void = () => {};
      let rejectDone: (e: Error) => void = () => {};
      const done = new Promise<RunSummary>((res, rej) => {
        resolveDone = res;
        rejectDone = rej;
      });
      const close = () => {
        if (!es) return;
        es.close();
        streams.delete(es);
      };
      const settle = (err?: Error, summary?: RunSummary) => {
        if (finished) return;
        finished = true;
        pending.delete(settle);
        close();
        if (err) rejectDone(err);
        else resolveDone(summary as RunSummary);
      };
      const sendCancel = () => {
        if (id) post(`/api/runs/${id}/cancel`, csrf).catch(() => {});
      };
      pending.add(settle);

      (async () => {
        await info();
        csrf = (await session()).csrf;
        if (finished) return; // cancelled before the run started
        let res = await post("/api/runs", csrf, { request });
        let waiting = false;
        try {
          for (let n = 0; res.status === 409 && isBusy(await res.text()); n++) {
            if (n === MAX_RETRIES) {
              throw new Error("failcraft refused the run: the previous run is still stopping");
            }
            if (!waiting) {
              waiting = true;
              onWaiting?.(true);
            }
            await new Promise((r) => setTimeout(r, RETRY_MS));
            if (finished) return; // cancelled while waiting: nothing started
            res = await post("/api/runs", csrf, { request });
          }
        } finally {
          if (waiting) onWaiting?.(false);
        }
        if (!res.ok) throw new Error(`failcraft refused the run: HTTP ${res.status}`);
        id = ((await res.json()) as { id: string }).id;
        if (finished) return sendCancel(); // cancelled while starting
        const ES: new (url: string) => EventSourceLike = deps.EventSource ?? EventSource;
        const stream = new ES(`/api/runs/${id}/events`);
        es = stream;
        streams.add(stream);
        stream.addEventListener("updates", (e) => {
          if (finished) return;
          let updates: RunUpdate[];
          try {
            updates = JSON.parse(e.data) as RunUpdate[];
          } catch {
            sendCancel();
            settle(new Error("failcraft sent malformed updates"));
            return;
          }
          // A throwing consumer must not stall the run (same as the worker client).
          try {
            onUpdates(updates);
          } catch (err) {
            console.error("real-client: onUpdates callback threw", err);
          }
          for (const u of updates) {
            if (u.type === "done") settle(undefined, u.summary);
            else if (u.type === "error") settle(new Error(u.message));
          }
        });
        stream.addEventListener("error", () => settle(new Error("lost connection to failcraft")));
      })().catch((e: Error) => settle(e));

      return {
        done,
        cancel() {
          if (finished) return;
          sendCancel();
          settle(new Error("run cancelled"));
        },
      };
    },
    dispose() {
      for (const settle of [...pending]) settle(new Error("engine client disposed"));
      for (const s of streams) s.close();
      streams.clear();
    },
    get crashed() {
      return false;
    },
  };
}
