import { createEngineClient, type EngineClient } from "@failcraft/engine-client";
import { ENGINE_VERSION } from "./engine-version.generated";

let client: EngineClient | undefined;

/**
 * A client on a fresh worker. Browser only: throws during SSR/prerender, so call it from effects or
 * handlers.
 */
export function newEngineClient(): EngineClient {
  if (typeof Worker === "undefined")
    throw new Error("engine client is only available in the browser");
  // The worker is a prebuilt, versioned static asset (see `make engine-assets`); it is not bundled by Next.
  return createEngineClient(new Worker(`/engine/${ENGINE_VERSION}/worker.js`, { type: "module" }));
}

/** Lazy singleton, replaced after a crash so the next call gets a fresh worker. Browser only. */
export function getEngineClient(): EngineClient {
  if (!client || client.crashed) client = newEngineClient();
  return client;
}
