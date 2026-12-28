"use client";

import {
  CHECK_FIRST,
  CHECK_LABEL,
  fmtSeconds,
  type Marker,
  violationMarkers,
} from "@failcraft/sim-flashsale-ui";
import { Pause, Play, RotateCcw } from "lucide-react";
import {
  type CSSProperties,
  type KeyboardEvent,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Button } from "@/components/ui/button";
import { Card } from "@/components/ui/card";
import { ClusterChart } from "@/components/workspace/results/cluster-chart";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { frontierNs, SPEEDS, type Speed } from "@/lib/workspace/playback";

const NS_PER_MS = 1_000_000;
const MARKER_PX = 24; // WCAG 2.2 target size: neighbouring markers may not overlap
const secondsText = (ns: number) => `${fmtSeconds(ns, 3).slice(0, -1)} s`;

export function Timeline() {
  const store = useWorkspaceStore();
  const v = useWorkspace((s) => {
    const request = s.run.request ?? s.doc.request;
    return {
      t_ns: s.playback.t_ns,
      playing: s.playback.playing,
      speed: s.playback.speed,
      empty: s.run.buckets.length === 0,
      duration_ns: request.duration_ms * NS_PER_MS,
      step_ns: (request.options?.bucket_ms ?? 100) * NS_PER_MS,
      summary: s.run.parsed,
    };
  });
  const all = useMemo(() => (v.summary ? violationMarkers(v.summary) : []), [v.summary]);
  const barRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(0);
  useEffect(() => {
    const el = barRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(([e]) => setWidth(e.contentRect.width));
    ro.observe(el);
    return () => ro.disconnect();
  }, []);
  // shortcut: greedy thinning by pixels; every witness group stays reachable from the events panel.
  const markers = useMemo(() => {
    if (!width) return all;
    let edge = Number.NEGATIVE_INFINITY;
    return all.filter((m) => {
      const x = (m.t_ns / v.duration_ns) * width;
      if (x - edge < MARKER_PX) return false;
      edge = x;
      return true;
    });
  }, [all, width, v.duration_ns]);

  const toggle = () => {
    const { playback, run, play, pause, seek } = store.getState();
    if (playback.playing) return pause();
    // Replay a finished run from the start; at the frontier of a running one, wait for more.
    if (playback.t_ns >= frontierNs(run.buckets) && run.status !== "running") seek(0);
    play();
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    const { seek, playback } = store.getState();
    const move = {
      ArrowRight: 1,
      ArrowUp: 1,
      ArrowLeft: -1,
      ArrowDown: -1,
      PageUp: 10,
      PageDown: -10,
    }[e.key];
    if (e.key === " ") toggle();
    else if (move) seek(playback.t_ns + move * v.step_ns);
    else return;
    e.preventDefault();
  };
  const jump = (m: Marker) => {
    const { seek, pause, setFocus } = store.getState();
    seek(m.t_ns);
    pause();
    setFocus({ check: m.check, group: m.group });
  };
  const pct = (ns: number) => (ns / v.duration_ns) * 100;

  return (
    <Card id="timeline" className="mt-4 flex scroll-mt-24 flex-wrap items-center gap-3 px-5 py-4">
      <Button
        variant="outline"
        size="icon"
        aria-label="Restart playback"
        disabled={v.empty}
        onClick={() => {
          store.getState().seek(0);
          store.getState().play();
        }}
      >
        <RotateCcw aria-hidden="true" />
      </Button>
      <Button
        variant="outline"
        size="icon"
        aria-label={v.playing ? "Pause" : "Play"}
        disabled={v.empty}
        onClick={toggle}
      >
        {v.playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
      </Button>
      <select
        aria-label="Playback speed"
        disabled={v.empty}
        value={v.speed}
        onChange={(e) => store.getState().setSpeed(Number(e.target.value) as Speed)}
        className="h-10 rounded-md bg-bg-100 px-3 text-sm font-medium shadow-[var(--line)] disabled:opacity-50"
      >
        {SPEEDS.map((s) => (
          <option key={s} value={s}>
            {s}×
          </option>
        ))}
      </select>
      <div ref={barRef} className="relative mx-2 h-8 min-w-40 flex-1">
        <input
          type="range"
          aria-label="Playback position"
          aria-valuetext={`${secondsText(v.t_ns)} of ${secondsText(v.duration_ns)}`}
          disabled={v.empty}
          min={0}
          max={v.duration_ns}
          step={v.step_ns}
          value={v.t_ns}
          onChange={(e) => store.getState().seek(Number(e.target.value))}
          onKeyDown={onKeyDown}
          style={{ "--p": `${pct(v.t_ns)}%` } as CSSProperties}
          className="timeline-range absolute top-1 -left-2 h-6 w-[calc(100%+16px)]"
        />
        {markers.map((m) => (
          <span
            key={`${m.check}-${m.group}`}
            style={{ left: `${pct(m.t_ns)}%` }}
            className="group absolute top-1 -translate-x-1/2"
          >
            <button
              type="button"
              aria-label={`${CHECK_LABEL[m.check]} violation at ${fmtSeconds(m.t_ns, 3)}`}
              onClick={() => jump(m)}
              className="flex h-6 w-6 items-center justify-center rounded-sm focus-visible:outline-2 focus-visible:outline-accent"
            >
              <span className="h-4 w-[3px] rounded-sm bg-red" />
            </button>
            <span
              aria-hidden="true"
              className="pointer-events-none absolute bottom-full left-1/2 z-10 mb-1 hidden -translate-x-1/2 rounded-md bg-gray-1000 px-2 py-1 font-mono text-xs whitespace-nowrap text-bg-100 group-focus-within:block group-hover:block"
            >
              {fmtSeconds(m.t_ns, 3)} · {CHECK_FIRST[m.check]}
            </span>
          </span>
        ))}
      </div>
      <span className="font-mono text-sm whitespace-nowrap text-gray-900 tabular-nums">
        <b className="font-medium text-gray-1000">{fmtSeconds(v.t_ns, 3)}</b> /{" "}
        {fmtSeconds(v.duration_ns, 3)}
      </span>
      {all[0] && (
        <p className="flex basis-full flex-wrap items-center gap-x-3 gap-y-1 text-[13px] text-gray-900">
          <span>
            <span className="text-red">First violation</span> at {fmtSeconds(all[0].t_ns, 3)}:{" "}
            {CHECK_FIRST[all[0].check]}
          </span>
          <Button variant="outline" size="sm" onClick={() => jump(all[0])}>
            Jump to it
          </Button>
        </p>
      )}
      <ClusterChart />
    </Card>
  );
}
