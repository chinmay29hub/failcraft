import type { BucketSnapshot, RunSummary } from "@failcraft/schema-ts";
import { act, renderHook } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import { advance, frontierNs, usePlaybackClock } from "@/lib/workspace/playback";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { presetDoc } from "./fixtures";

const bucket = (end_ns: number): BucketSnapshot => ({
  start_ns: 0,
  end_ns,
  counters: {},
  gauges: {},
  histograms: {},
});

afterEach(() => vi.unstubAllGlobals());

test("advance caps at the frontier and scales by speed", () => {
  expect(advance(0, 100, 0.25, 1e12)).toBe(25_000_000);
  expect(advance(900, 100, 4, 1_000)).toBe(1_000);
});

test("frontierNs is the last bucket end, else 0", () => {
  expect(frontierNs([])).toBe(0);
  expect(frontierNs([bucket(100), bucket(250)])).toBe(250);
});

function running() {
  const s = createWorkspaceStore(presetDoc());
  const a = s.getState();
  a.runStarted(a.doc.request, "r1");
  a.runBuckets([bucket(1_000_000_000)]);
  s.getState().play();
  return s;
}

test("tick stops at the end of a finished run but keeps playing while computing", () => {
  const s = running();
  s.getState().tick(5_000); // 5 s of wall time, frontier is 1 s
  expect(s.getState().playback).toMatchObject({ t_ns: 1_000_000_000, playing: true });
  s.getState().runDone({} as RunSummary, { jumpToEnd: false });
  s.getState().seek(0);
  s.getState().play();
  s.getState().tick(5_000);
  expect(s.getState().playback).toMatchObject({ t_ns: 1_000_000_000, playing: false });
});

test("the clock ticks on animation frames while playing and cancels on pause and unmount", () => {
  let next = 0;
  const frames = new Map<number, FrameRequestCallback>();
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
    frames.set(++next, cb);
    return next;
  });
  vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
  const s = createWorkspaceStore(presetDoc());
  s.getState().runStarted(s.getState().doc.request, "r1"); // still computing, so tick keeps playing
  const tick = vi.spyOn(s.getState(), "tick");
  s.setState({ tick });
  const { unmount } = renderHook(() => usePlaybackClock(s));
  expect(frames.size).toBe(0);
  act(() => s.getState().play());
  expect(frames.size).toBe(1);
  const [[id, cb]] = [...frames];
  frames.delete(id);
  act(() => cb(performance.now() + 16));
  expect(tick).toHaveBeenCalledTimes(1);
  expect(frames.size).toBe(1); // re-armed
  act(() => s.getState().pause());
  expect(frames.size).toBe(0);
  act(() => s.getState().play());
  expect(frames.size).toBe(1);
  unmount();
  expect(frames.size).toBe(0);
});
