import init, * as wasm from "@failcraft/engine-wasm";
import type { FromWorker, ToWorker } from "./protocol";
import { createBootingHandler, createWorkerHandler, type WorkerCore } from "./worker-core";

const post = (m: FromWorker, transfer: Transferable[] = []) => self.postMessage(m, { transfer });
let core: WorkerCore | undefined;

// A trap (or failed boot) poisons the wasm instance: tell the client (it starts a fresh worker), then stop.
const fatal = (message: string) => {
  post({ type: "fatal", message });
  self.close();
};

// Keep this URL literal: it must resolve relative to the deployed worker.js.
// Messages arriving before init completes are queued; an init failure errors them (no hang).
const handle = createBootingHandler(
  init({ module_or_path: new URL("./failcraft_engine_wasm_bg.wasm", import.meta.url) }),
  () => {
    core = createWorkerHandler(wasm, post, { onFatal: fatal });
    return core.handle;
  },
  post,
  fatal, // a boot failure is fatal too, so the client recreates the worker instead of caching it
);
self.onmessage = (e: MessageEvent<ToWorker>) => handle(e.data);

// Last resort for anything that escapes the handlers. An uncaught error also reaches the
// page's Worker `error` event, where the client treats it as a crash.
const report = (reason: unknown) =>
  core?.failAll(`engine worker error: ${String((reason as Error)?.message ?? reason)}`);
self.addEventListener("error", (e) => report(e.message));
self.addEventListener("unhandledrejection", (e) => report(e.reason));
