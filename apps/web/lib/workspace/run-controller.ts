import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import type { BucketSnapshot, RunSummary } from "@failcraft/schema-ts";
import { SIM_ID } from "@failcraft/sim-flashsale-ui";
import type { StoreApi } from "zustand";
import { prefersReducedMotion } from "../use-media";
import { toRunRequest, type WorkspaceDoc } from "./doc";
import { params } from "./load";
import { designIssues, type WorkspaceState } from "./store";

export type EngineStatus =
  | { ok: true; version: string }
  | { ok: false; reason: string }
  | { ok: "pending" };

export interface RunController {
  run(): void;
  cancel(): void;
  checkEngine(): Promise<EngineStatus>;
}

export interface RunControllerDeps {
  client: () => EngineClient;
  schedule?: (f: () => void) => void;
  reducedMotion?: () => boolean;
  onDone?: (r: {
    runId: string;
    doc: WorkspaceDoc;
    summary: RunSummary;
    buckets: BucketSnapshot[];
  }) => void;
}

/** The box a validation error names: the engine prefixes it with `"<id>: "` (C8). */
export const errorBox = (message: string, ids: string[]): string | undefined =>
  ids.find((id) => message.startsWith(`${id}: `));

const messageOf = (e: unknown): string => (e instanceof Error ? e.message : String(e));

export function createRunController(
  store: StoreApi<WorkspaceState>,
  deps: RunControllerDeps,
): RunController {
  const schedule = deps.schedule ?? ((f) => void requestAnimationFrame(f));
  const reduced = deps.reducedMotion ?? prefersReducedMotion;
  /** The run in flight; cancelling or finishing clears it, which turns late callbacks into no-ops. */
  let active: { runId: string; handle?: RunHandle; flush(): void } | undefined;

  return {
    run() {
      const s = store.getState();
      if (s.run.status === "running") return;
      const [issue] = designIssues(s);
      if (issue) {
        s.setNotice({ tone: "error", text: issue.message });
        return;
      }
      const doc = s.doc;
      // `randomUUID` needs a secure context, which an embed framed by an http page lacks.
      const runId =
        crypto.randomUUID?.() ?? `run-${Date.now()}-${Math.random().toString(36).slice(2)}`;
      const mine = () => active?.runId === runId;
      let queued: BucketSnapshot[] = [];
      let scheduled = false;
      const flush = () => {
        scheduled = false;
        if (queued.length === 0) return;
        const bs = queued;
        queued = [];
        store.getState().runBuckets(bs, runId);
      };
      active = { runId, flush };

      s.runStarted(toRunRequest(doc), runId);
      if (!reduced()) store.getState().play();

      try {
        const handle = deps.client().run(
          toRunRequest(doc),
          (updates) => {
            if (!mine()) return;
            for (const u of updates) if (u.type === "metrics") queued.push(...u.buckets);
            if (queued.length > 0 && !scheduled) {
              scheduled = true;
              schedule(flush);
            }
          },
          (buf) => mine() && store.getState().runFrames(buf, runId),
        );
        active.handle = handle;
        handle.done.then(
          (summary) => {
            if (!mine()) return;
            flush();
            active = undefined;
            store.getState().runDone(summary, { jumpToEnd: reduced() }, runId);
            deps.onDone?.({ runId, doc, summary, buckets: store.getState().run.buckets });
          },
          (e) => {
            if (!mine()) return;
            fail(e);
          },
        );
      } catch (e) {
        fail(e);
      }

      function fail(e: unknown) {
        flush();
        active = undefined;
        const message = messageOf(e);
        store.getState().runFailed(message, runId);
        const box = errorBox(
          message,
          params(doc).design.boxes.map((b) => b.id),
        );
        if (box) store.getState().select({ kind: "box", id: box });
      }
    },

    cancel() {
      const a = active;
      if (!a) return;
      a.flush();
      active = undefined;
      a.handle?.cancel();
      store.getState().runCancelled(a.runId);
    },

    async checkEngine() {
      try {
        const info = await deps.client().info();
        return info.sims.includes(SIM_ID)
          ? { ok: true, version: info.engine_version }
          : {
              ok: false,
              reason: `This engine build (v${info.engine_version}) has no FlashSale simulation.`,
            };
      } catch (e) {
        return { ok: false, reason: `Engine failed to start: ${messageOf(e)}` };
      }
    },
  };
}
