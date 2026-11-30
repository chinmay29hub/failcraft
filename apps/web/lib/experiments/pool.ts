import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import { pointMetrics, type SweepMetricId } from "@failcraft/sim-flashsale-ui";
import type { Point } from "./sweep";

/** P10-5: a point keeps only its numbers, not the whole summary. */
export type PointResult =
  | {
      status: "done";
      result_hash: string;
      engine_version: string;
      seed: string;
      metrics: Record<SweepMetricId, number | null>;
    }
  | { status: "error"; message: string };

/** P10-5: each worker holds its own wasm instance, so a sweep runs at most 4. */
export const MAX_WORKERS = 4;
/** Above this many exact buyers a sweep runs one point at a time. */
export const HEAVY_BUYERS = 250_000;

export function poolSize(
  points: number,
  hardwareConcurrency: number | undefined,
  maxExactBuyers = 0,
): number {
  if (maxExactBuyers > HEAVY_BUYERS) return 1;
  return Math.max(1, Math.min(points, MAX_WORKERS, (hardwareConcurrency ?? 2) - 1));
}

export interface SweepRun {
  done: Promise<(PointResult | undefined)[]>;
  cancel(): void;
}

/**
 * Runs `points` on `size` workers, each loop taking the next unstarted point. A failed point is
 * recorded, not retried; a crashed client is replaced for its loop's next point. `done` never
 * rejects, and every client is disposed once it settles.
 */
export function runPoints(
  points: Point[],
  opts: {
    size: number;
    newClient: () => EngineClient;
    onResult(index: number, r: PointResult): void;
  },
): SweepRun {
  const results: (PointResult | undefined)[] = points.map(() => undefined);
  const running = new Set<RunHandle>();
  const clients = new Set<EngineClient>();
  let next = 0;
  let cancelled = false;

  async function loop(): Promise<void> {
    let client: EngineClient | undefined;
    while (!cancelled && next < points.length) {
      const i = next++;
      let r: PointResult;
      let handle: RunHandle | undefined;
      try {
        if (!client) {
          client = opts.newClient();
          clients.add(client);
        }
        handle = client.run(points[i].request, () => {});
        running.add(handle);
        const s = await handle.done;
        r = {
          status: "done",
          result_hash: s.result_hash,
          engine_version: s.engine_version,
          seed: s.seed,
          metrics: pointMetrics(s),
        };
      } catch (e) {
        r = { status: "error", message: e instanceof Error ? e.message : String(e) };
        if (client?.crashed) {
          client.dispose();
          clients.delete(client);
          client = undefined;
        }
      } finally {
        if (handle) running.delete(handle);
      }
      if (cancelled) return;
      results[i] = r;
      opts.onResult(i, r);
    }
  }

  const loops = Array.from({ length: Math.max(1, opts.size) }, loop);
  const done = Promise.allSettled(loops).then(() => {
    for (const c of clients) c.dispose();
    clients.clear();
    return results;
  });
  return {
    done,
    cancel() {
      cancelled = true;
      for (const h of running) h.cancel();
    },
  };
}
