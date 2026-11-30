import type { BucketSnapshot } from "@failcraft/schema-ts";
import { useEffect } from "react";
import type { StoreApi } from "zustand";
import { useStore } from "zustand";
import type { WorkspaceState } from "./store";

export const SPEEDS = [0.25, 0.5, 1, 2, 4] as const;
export type Speed = (typeof SPEEDS)[number];

/** The last simulated time computed so far. */
export const frontierNs = (buckets: BucketSnapshot[]): number => buckets.at(-1)?.end_ns ?? 0;

export const advance = (t_ns: number, dtMs: number, speed: Speed, frontier: number): number =>
  Math.min(frontier, t_ns + Math.round(dtMs * 1e6 * speed));

/** Calls `tick(dtMs)` once per animation frame while playing. */
export function usePlaybackClock(store: StoreApi<WorkspaceState>): void {
  const playing = useStore(store, (s) => s.playback.playing);
  useEffect(() => {
    if (!playing) return;
    let last = performance.now();
    let id = 0;
    const frame = (now: number) => {
      store.getState().tick(Math.max(0, now - last));
      last = now;
      id = requestAnimationFrame(frame);
    };
    id = requestAnimationFrame(frame);
    return () => cancelAnimationFrame(id);
  }, [playing, store]);
}
