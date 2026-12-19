import { createEngineClient, type EngineClient } from "@failcraft/engine-client";
import { ENGINE_VERSION } from "./engine-version.generated";

export const ENGINE_VERSION_PATTERN = /^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/;
const clients = new Map<string, EngineClient>();

const validEngineVersion = (version: string) =>
  version.length <= 96 && ENGINE_VERSION_PATTERN.test(version);

export async function engineAvailable(
  version: string,
  fetchFn: typeof fetch = fetch,
): Promise<boolean> {
  if (!validEngineVersion(version)) return false;
  if (version === ENGINE_VERSION) return true;
  try {
    return (await fetchFn(`/engine/${version}/worker.js`, { method: "HEAD" })).ok;
  } catch {
    return false;
  }
}

export function unavailableEngineNotice(version: string) {
  return {
    tone: "info",
    text: `This link was made with engine ${version}, which this site no longer has. Re-run it with the current engine (${ENGINE_VERSION}); results may differ.`,
    action: "rerun-current",
  } as const;
}

/**
 * A client on a fresh worker. Browser only: throws during SSR/prerender, so call it from effects or
 * handlers.
 */
export function newEngineClient(version: string = ENGINE_VERSION): EngineClient {
  if (typeof Worker === "undefined")
    throw new Error("engine client is only available in the browser");
  if (!validEngineVersion(version)) throw new Error("invalid engine version");
  // The worker is a prebuilt, versioned static asset (see `make engine-assets`); it is not bundled by Next.
  return createEngineClient(new Worker(`/engine/${version}/worker.js`, { type: "module" }));
}

/** Each version shares its own worker and replaces it after a crash. Browser only. */
export function getEngineClient(version: string = ENGINE_VERSION): EngineClient {
  let client = clients.get(version);
  if (!client || client.crashed) {
    client = newEngineClient(version);
    clients.set(version, client);
  }
  return client;
}
