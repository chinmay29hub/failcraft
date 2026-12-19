import { afterEach, expect, test, vi } from "vitest";
import { engineAvailable, getEngineClient } from "../lib/engine";
import { ENGINE_VERSION } from "../lib/engine-version.generated";

afterEach(() => vi.unstubAllGlobals());

test("rejects invalid version strings without probing a URL", async () => {
  const fetch = vi.fn<typeof globalThis.fetch>();
  for (const version of ["../x", "0.1.0/../../evil", "not-a-version", `${"9".repeat(300)}.1.0`]) {
    await expect(engineAvailable(version, fetch)).resolves.toBe(false);
  }
  expect(fetch).not.toHaveBeenCalled();
});

test("uses the current engine directly and probes an archive with HEAD", async () => {
  const fetch = vi
    .fn<typeof globalThis.fetch>()
    .mockResolvedValueOnce(new Response(null, { status: 200 }))
    .mockResolvedValueOnce(new Response(null, { status: 404 }))
    .mockRejectedValueOnce(new Error("offline"));
  await expect(engineAvailable(ENGINE_VERSION, fetch)).resolves.toBe(true);
  expect(fetch).not.toHaveBeenCalled();
  await expect(engineAvailable("0.0.9", fetch)).resolves.toBe(true);
  await expect(engineAvailable("0.0.9", fetch)).resolves.toBe(false);
  await expect(engineAvailable("0.0.9", fetch)).resolves.toBe(false);
  expect(fetch).toHaveBeenCalledWith("/engine/0.0.9/worker.js", { method: "HEAD" });
});

test("caches a separate worker per engine version", () => {
  const urls: string[] = [];
  vi.stubGlobal(
    "Worker",
    class {
      constructor(url: string) {
        urls.push(url);
      }
      addEventListener() {}
    },
  );
  expect(getEngineClient("0.0.9")).toBe(getEngineClient("0.0.9"));
  expect(getEngineClient()).toBe(getEngineClient(ENGINE_VERSION));
  expect(urls).toEqual(["/engine/0.0.9/worker.js", `/engine/${ENGINE_VERSION}/worker.js`]);
});
