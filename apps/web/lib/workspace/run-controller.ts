import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import type { BucketSnapshot, RunSummary } from "@failcraft/schema-ts";
import { SIM_ID } from "@failcraft/sim-flashsale-ui";
import type { StoreApi } from "zustand";
import { unavailableEngineNotice } from "../engine";
import { ENGINE_VERSION } from "../engine-version.generated";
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
  /**
   * With `lazy`, the current engine is assumed fine until a run (or a non-lazy check) first
   * touches the worker, so merely opening the workspace never downloads the wasm.
   */
  checkEngine(lazy?: boolean): Promise<EngineStatus>;
}

export interface RunControllerDeps {
  client: () => EngineClient;
  schedule?: (f: () => void) => void;
  /** A run is starting: warm what its save will need. */
  onStart?: () => void;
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
  /** Set once a run or a full check created the client (and so the worker). */
  let touched = false;
  let verifiedArchive: { version: string; client: EngineClient } | undefined;

  const controller: RunController = {
    run() {
      const s = store.getState();
      if (s.run.status === "running" || s.notice?.action === "rerun-current") return;
      if (s.notice) s.setNotice(null); // A fixed design must not keep the old error up.
      const [issue] = designIssues(s);
      if (issue) {
        s.setNotice({ tone: "error", text: issue.message });
        return;
      }
      const doc = s.doc;
      const version = s.engineVersion;
      const archive =
        verifiedArchive?.version === version && !verifiedArchive.client.crashed
          ? verifiedArchive.client
          : undefined;
      if (version !== ENGINE_VERSION && !archive) {
        void controller.checkEngine().then((status) => {
          const current = store.getState();
          if (status.ok === true && current.doc === doc && current.engineVersion === version)
            controller.run();
        });
        return;
      }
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

      touched = true;
      deps.onStart?.();
      s.runStarted(toRunRequest(doc), runId);
      if (!reduced()) store.getState().play();

      try {
        const handle = (archive ?? deps.client()).run(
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

    async checkEngine(lazy) {
      const version = store.getState().engineVersion;
      if (lazy && !touched && version === ENGINE_VERSION) return { ok: true, version };
      touched = true;
      const refuseArchive = () => {
        const notice = unavailableEngineNotice(version);
        store.setState({ engineVersion: ENGINE_VERSION, notice });
        return { ok: false, reason: notice.text } as const;
      };
      try {
        const client = deps.client();
        const info = await client.info();
        if (store.getState().engineVersion !== version) return { ok: "pending" };
        if (info.engine_version !== version) {
          return version === ENGINE_VERSION
            ? {
                ok: false,
                reason: `Engine reported version ${info.engine_version}, expected ${version}.`,
              }
            : refuseArchive();
        }
        if (!info.sims.includes(SIM_ID)) {
          return version === ENGINE_VERSION
            ? {
                ok: false,
                reason: `This engine build (v${info.engine_version}) has no FlashSale simulation.`,
              }
            : refuseArchive();
        }
        if (version !== ENGINE_VERSION) verifiedArchive = { version, client };
        return { ok: true, version: info.engine_version };
      } catch (e) {
        if (store.getState().engineVersion !== version) return { ok: "pending" };
        if (version !== ENGINE_VERSION) return refuseArchive();
        return {
          ok: false,
          reason: `Engine failed to start: ${messageOf(e)}. Reload the page to try again.`,
        };
      }
    },
  };
  return controller;
}
