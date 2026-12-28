import type { CheckId, FlashSaleSummary, RunSummary } from "@failcraft/schema-ts";
import { linkKey, PUBLISHED_PROFILE, parseProfile } from "@failcraft/sim-flashsale-ui";
import { renderHook } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { useAutosave } from "@/lib/workspace/autosave";
import { canonical, toRunRequest } from "@/lib/workspace/doc";
import { params } from "@/lib/workspace/load";
import * as storage from "@/lib/workspace/storage";
import { createWorkspaceStore, designIssues, isStale } from "@/lib/workspace/store";
import { boxId, framesBuffer, presetDoc } from "./fixtures";
import calibrated from "./fixtures/profile-calibrated.json";

const fresh = () => createWorkspaceStore(presetDoc());

test("applying a profile edits Postgres settings and marks the design dirty", () => {
  const before = presetDoc("04-conditional-update");
  const s = createWorkspaceStore(before);
  s.getState().applyProfile(parseProfile(calibrated));
  expect(params(s.getState().doc).design.boxes[3]).toMatchObject({
    kind: "postgres",
    cpu_cores: 2,
    stmt_time: { median_ns: 180000 },
  });
  expect(params(before).design.boxes[3]).toMatchObject({ cpu_cores: 4 });
  expect(s.getState().dirty).toBe(true);
  expect(s.getState().notice).toEqual({
    tone: "info",
    text: 'Applied "Local benchmark": 3 settings changed.',
  });
});

test("applying published defaults retains an unchanged preset", () => {
  const before = presetDoc("04-conditional-update");
  const s = createWorkspaceStore(before);
  s.getState().applyProfile(PUBLISHED_PROFILE);
  expect(s.getState().doc).toBe(before);
  expect(s.getState().dirty).toBe(false);
  expect(s.getState().notice).toEqual({
    tone: "info",
    text: '"Published defaults" changes nothing in this design.',
  });
});

test("addBox selects the new box and marks the doc dirty", () => {
  const s = fresh();
  expect(s.getState().dirty).toBe(false);
  const id = s.getState().addBox("payment", { x: 7, y: 8 });
  const { doc, selection, dirty } = s.getState();
  expect(params(doc).design.boxes.some((b) => b.id === id && b.kind === "payment")).toBe(true);
  expect(doc.layout[id]).toEqual({ x: 7, y: 8 });
  expect(selection).toEqual({ kind: "box", id });
  expect(dirty).toBe(true);
});

test("removeBox drops links, layout and selection", () => {
  const s = fresh();
  const pg = boxId(s.getState().doc, "postgres");
  s.getState().select({ kind: "box", id: pg });
  s.getState().removeBox(pg);
  const { doc, selection } = s.getState();
  expect(params(doc).design.links.some((l) => l.to === pg || l.from === pg)).toBe(false);
  expect(doc.layout[pg]).toBeUndefined();
  expect(selection).toBeNull();
  expect(
    designIssues(s.getState())
      .map((i) => i.message)
      .join(),
  ).toContain("stock_store");
});

test("connect stores the inferred role", () => {
  const s = fresh();
  const co = boxId(s.getState().doc, "checkout");
  const pay = s.getState().addBox("payment", { x: 0, y: 0 });
  // Preset 01 has a payment box already linked; free the checkout's provider link first.
  for (const l of params(s.getState().doc).design.links)
    if (l.from === co && l.role === "payment_provider") s.getState().removeLink(linkKey(l));
  const r = s.getState().connect(co, pay);
  expect(r).toEqual({ ok: true, role: "payment_provider" });
  expect(params(s.getState().doc).design.links).toContainEqual({
    from: co,
    to: pay,
    role: "payment_provider",
  });
});

test("connect failure sets an error notice and changes nothing", () => {
  const s = fresh();
  const before = s.getState().doc;
  const r = s.getState().connect(boxId(before, "postgres"), boxId(before, "buyers"));
  expect(r.ok).toBe(false);
  const { doc, notice, dirty } = s.getState();
  expect(doc).toBe(before);
  expect(dirty).toBe(false);
  expect(notice).toEqual({ tone: "error", text: r.ok ? "" : r.reason });
});

test("removeLink drops one link", () => {
  const s = fresh();
  const [first, ...rest] = params(s.getState().doc).design.links;
  s.getState().removeLink(linkKey(first));
  expect(params(s.getState().doc).design.links).toEqual(rest);
  expect(s.getState().dirty).toBe(true);
});

test("setRequestField writes one field immutably", () => {
  const s = fresh();
  const old = s.getState().doc;
  const pg = params(old).design.boxes.findIndex((b) => b.kind === "postgres");
  s.getState().setRequestField(["params", "design", "boxes", pg, "strategy"], {
    kind: "conditional_update",
  });
  s.getState().setRequestField(["seed"], "00000000000000ff");
  const now = s.getState().doc;
  expect(now.request.seed).toBe("00000000000000ff");
  expect((params(now).design.boxes[pg] as { strategy: unknown }).strategy).toEqual({
    kind: "conditional_update",
  });
  expect(old.request.seed).not.toBe("00000000000000ff");
  expect((params(old).design.boxes[pg] as { strategy: unknown }).strategy).not.toEqual({
    kind: "conditional_update",
  });
  expect(params(now).scenario).toBe(params(old).scenario);
  expect(params(now).design.links).toBe(params(old).design.links);
  expect(params(now).design.boxes[0]).toBe(params(old).design.boxes[0]);
  expect(now.layout).toBe(old.layout);
  expect(s.getState().dirty).toBe(true);
});

test("actions that do not edit engine inputs keep the run request identical", () => {
  const s = fresh();
  const before = canonical(toRunRequest(s.getState().doc));
  const a = s.getState();
  a.select({ kind: "box", id: boxId(a.doc, "postgres") });
  a.moveBox(boxId(a.doc, "postgres"), { x: 9, y: 9 });
  a.autoLayout();
  a.setFocus(null);
  a.play();
  a.seek(5);
  a.setSpeed(0.25);
  a.setNotice(null);
  expect(canonical(toRunRequest(s.getState().doc))).toBe(before);
});

test("moveBox and autoLayout change the layout only", () => {
  const s = fresh();
  const pg = boxId(s.getState().doc, "postgres");
  const req = s.getState().doc.request;
  s.getState().moveBox(pg, { x: 9, y: 9 });
  expect(s.getState().doc.layout[pg]).toEqual({ x: 9, y: 9 });
  s.getState().autoLayout();
  expect(s.getState().doc.layout[pg]).not.toEqual({ x: 9, y: 9 });
  expect(s.getState().doc.request).toBe(req);
  expect(s.getState().dirty).toBe(true);
});

test("an edit clears an error notice and stops stale playback; a failed run stops playing", () => {
  const s = fresh();
  const { doc } = s.getState();
  s.getState().runStarted(toRunRequest(doc), "r1");
  s.getState().play();
  s.getState().runFailed("boom", "r1");
  expect(s.getState().playback.playing).toBe(false);
  s.getState().runStarted(toRunRequest(doc), "r2");
  s.getState().runDone(summary([]), { jumpToEnd: false }, "r2");
  s.getState().play();
  s.getState().setNotice({ tone: "error", text: "bad" });
  s.getState().setRequestField(["seed"], "00000000000000ff");
  expect(s.getState().notice).toBeNull();
  expect(s.getState().playback.playing).toBe(false);
});

test("results become stale after an engine input changes, not after a move", () => {
  const s = fresh();
  const { doc } = s.getState();
  s.getState().runStarted(toRunRequest(doc), "r1");
  expect(isStale(s.getState())).toBe(false);
  s.getState().moveBox(boxId(doc, "postgres"), { x: 1, y: 1 });
  expect(isStale(s.getState())).toBe(false);
  s.getState().setRequestField(["seed"], "00000000000000ff");
  expect(isStale(s.getState())).toBe(true);
});

test("setEngine marks results stale and keeps the doc otherwise identical", () => {
  const s = fresh();
  const { doc } = s.getState();
  s.getState().runStarted(toRunRequest(doc), "r1");
  s.getState().runDone({ sim_summary: null } as RunSummary, { jumpToEnd: false }, "r1");
  expect(isStale(s.getState())).toBe(false);
  s.getState().setEngine("flow");
  expect(s.getState().doc.request.engine).toBe("flow");
  expect(s.getState().dirty).toBe(true);
  expect(isStale(s.getState())).toBe(true);
  const after = s.getState().doc;
  expect(canonical({ ...after, request: { ...after.request, engine: "exact" } })).toBe(
    canonical(doc),
  );
});

const summary = (checks: FlashSaleSummary["checks"]): RunSummary =>
  ({
    sim_summary: {
      checks,
      latency: { count: 0, max_ns: 0, p50_ns: 0, p95_ns: 0, p99_ns: 0 },
      skus: [],
      witness_events: [
        { id: 1, t_ns: 5, box: "pg", buyer: 1, attempt: 1, kind: { type: "commit" } },
      ],
    },
  }) as unknown as RunSummary;
const check = (id: CheckId, status: "pass" | "fail" | "warn", witnesses: number[][]) => ({
  id,
  status,
  value: 1,
  witnesses,
});

test("loadDoc resets run, playback, selection and dirty", () => {
  const s = fresh();
  const a = s.getState();
  a.addBox("payment", { x: 0, y: 0 });
  a.runStarted(toRunRequest(s.getState().doc), "r1");
  s.getState().runBuckets([{ start_ns: 0, end_ns: 9, counters: {}, gauges: {}, histograms: {} }]);
  s.getState().play();
  s.getState().setFocus({ check: "oversold", group: 0 });
  s.getState().setNotice({ tone: "info", text: "x" });
  const next = presetDoc("02-select-for-update");
  s.getState().loadDoc(next, { designId: "d1" });
  const st = s.getState();
  expect(st.doc).toBe(next);
  expect(st.designId).toBe("d1");
  expect(st).toMatchObject({ dirty: false, selection: null, focus: null, notice: null });
  expect(st.run).toMatchObject({ status: "idle", buckets: [], parsed: null });
  expect(st.playback).toEqual({ t_ns: 0, playing: false, speed: 1 });
});

test("importDoc opens the doc as an unsaved edit", () => {
  const s = fresh();
  s.getState().setDesignId("old");
  s.getState().runStarted(toRunRequest(s.getState().doc), "r1");
  s.getState().play();
  const next = { ...presetDoc("02-select-for-update"), name: "From a file" };
  s.getState().importDoc(next);
  const st = s.getState();
  expect(st.doc).toBe(next);
  expect(st.dirty).toBe(true);
  expect(st.designId).toBeUndefined();
  expect(st.run).toMatchObject({ status: "idle", buckets: [], parsed: null });
  expect(st.playback).toEqual({ t_ns: 0, playing: false, speed: 1 });
  expect(st.selection).toBeNull();
  expect(st.notice).toEqual({ tone: "info", text: 'Imported "From a file".' });
});

test("rename is an edit: it changes the name and marks the doc dirty", () => {
  const s = fresh();
  const before = s.getState().doc;
  s.getState().rename("new");
  expect(s.getState().doc).toEqual({ ...before, name: "new" });
  expect(s.getState().dirty).toBe(true);
});

test("forgetDesign stops a pending autosave from recreating the design", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  try {
    const save = vi.spyOn(storage, "saveDesign").mockResolvedValue();
    const s = fresh();
    s.getState().setDesignId("d1");
    renderHook(() => useAutosave(s, { onUnavailable: vi.fn() }));
    s.getState().moveBox(boxId(s.getState().doc, "buyers"), { x: 1, y: 1 });
    s.getState().forgetDesign();
    expect(s.getState()).toMatchObject({ designId: undefined, dirty: false });
    await vi.advanceTimersByTimeAsync(5_000);
    expect(save).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
    vi.restoreAllMocks();
  }
});

test("runDone focuses the first failing check with witnesses", () => {
  const s = fresh();
  s.getState().runStarted(toRunRequest(s.getState().doc), "r1");
  s.getState().runBuckets([{ start_ns: 0, end_ns: 50, counters: {}, gauges: {}, histograms: {} }]);
  s.getState().runDone(
    summary([
      check("oversold", "fail", []), // fails, but has no witness group
      check("fairness", "warn", [[1]]), // has witnesses, but only warns
      check("duplicate_orders", "fail", [[1]]),
    ]),
    { jumpToEnd: true },
  );
  const st = s.getState();
  expect(st.run.status).toBe("done");
  expect(st.run.parsed?.checks).toHaveLength(3);
  expect(st.focus).toEqual({ check: "duplicate_orders", group: 0 });
  expect(st.playback).toMatchObject({ t_ns: 50, playing: false });
});

test("lifecycle calls for a superseded runId are ignored", () => {
  const s = fresh();
  const req = toRunRequest(s.getState().doc);
  s.getState().runStarted(req, "old");
  s.getState().runStarted(req, "new");
  const bucket = { start_ns: 0, end_ns: 9, counters: {}, gauges: {}, histograms: {} };
  s.getState().runBuckets([bucket], "old");
  s.getState().runFailed("boom", "old");
  s.getState().runCancelled("old");
  s.getState().runDone(summary([]), { jumpToEnd: true }, "old");
  expect(s.getState().run).toMatchObject({ status: "running", buckets: [] });
  expect(s.getState().run.error).toBeUndefined();
  s.getState().runBuckets([bucket], "new");
  expect(s.getState().run.buckets).toHaveLength(1);
  s.getState().runCancelled("new");
  expect(s.getState().run).toMatchObject({ status: "cancelled" });
  expect(s.getState().run.buckets).toHaveLength(1);
  expect(s.getState().playback.playing).toBe(false);
});

test("loadRun is a done run at its frontier", () => {
  const s = fresh();
  const doc = presetDoc("02-select-for-update");
  const bs = [{ start_ns: 0, end_ns: 70, counters: {}, gauges: {}, histograms: {} }];
  s.getState().loadRun(doc, summary([check("oversold", "fail", [[1]])]), bs, "stored");
  const st = s.getState();
  expect(st.doc).toBe(doc);
  expect(st.run).toMatchObject({ status: "done", request: doc.request, runId: "stored" });
  expect(st.playback.t_ns).toBe(70);
  expect(isStale(st)).toBe(false);
});

test("loadRun keeps the run's mode and the next run clears it", () => {
  const s = fresh();
  const doc = presetDoc();
  s.getState().loadRun(doc, summary([]), [], "saved", "flow");
  expect(s.getState().run.mode).toBe("flow");
  s.getState().runStarted(toRunRequest(doc), "r2");
  expect(s.getState().run.mode).toBeUndefined();
});

test("seek clamps to the frontier and zero", () => {
  const s = fresh();
  s.getState().runStarted(toRunRequest(s.getState().doc), "r1");
  s.getState().runBuckets([{ start_ns: 0, end_ns: 40, counters: {}, gauges: {}, histograms: {} }]);
  s.getState().seek(1e9);
  expect(s.getState().playback.t_ns).toBe(40);
  s.getState().seek(-5);
  expect(s.getState().playback.t_ns).toBe(0);
});

test("designIssues is memoised on the doc", () => {
  const s = fresh();
  expect(designIssues(s.getState())).toBe(designIssues(s.getState()));
  const before = designIssues(s.getState());
  s.getState().addBox("postgres", { x: 0, y: 0 });
  expect(designIssues(s.getState())).not.toBe(before);
});

test("runFrames appends to the current run's tokens and ignores other runs", () => {
  const s = fresh();
  const req = toRunRequest(s.getState().doc);
  s.getState().runStarted(req, "old");
  s.getState().runStarted(req, "new");
  const run = s.getState().run;
  expect(run.tokens?.tokenCount).toBe(0);
  expect(run.tokenWeight).toBeUndefined();
  s.getState().runFrames(framesBuffer([[0, 1, 0, 0]]), "old");
  expect(run.tokens?.tokenCount).toBe(0);
  s.getState().runFrames(
    framesBuffer([
      [0, 1, 0, 0],
      [5, 2, 0, 0],
    ]),
    "new",
  );
  expect(s.getState().run.tokens).toBe(run.tokens);
  expect(run.tokens?.tokenCount).toBe(2);
});

test("runFrames records the dot weight", () => {
  const s = fresh();
  s.getState().runStarted(toRunRequest(s.getState().doc), "r1");
  const listener = vi.fn();
  s.subscribe(listener);
  s.getState().runFrames(framesBuffer([[0, 1, 0, 0]], 4), "r1");
  expect(s.getState().run.tokenWeight).toBe(4);
  s.getState().runFrames(framesBuffer([[1, 2, 0, 0]], 4), "r1");
  expect(listener).toHaveBeenCalledTimes(1); // the weight did not change the second time
  expect(s.getState().run.tokens?.tokenCount).toBe(2);
});

test("runFrames drops an unreadable chunk and warns once per run", () => {
  const warn = vi.spyOn(console, "warn").mockImplementation(() => {});
  try {
    const s = fresh();
    s.getState().runStarted(toRunRequest(s.getState().doc), "r1");
    s.getState().runFrames(new ArrayBuffer(4), "r1");
    s.getState().runFrames(new ArrayBuffer(4), "r1");
    expect(warn).toHaveBeenCalledTimes(1);
    expect(s.getState().run.tokens?.tokenCount).toBe(0);
    s.getState().runStarted(toRunRequest(s.getState().doc), "r2");
    s.getState().runFrames(new ArrayBuffer(4), "r2");
    expect(warn).toHaveBeenCalledTimes(2);
  } finally {
    warn.mockRestore();
  }
});

test("a loaded run has no tokens", () => {
  const s = fresh();
  s.getState().runStarted(toRunRequest(s.getState().doc), "r1");
  s.getState().runFrames(framesBuffer([[0, 1, 0, 0]], 2), "r1");
  const doc = presetDoc("02-select-for-update");
  const bs = [{ start_ns: 0, end_ns: 70, counters: {}, gauges: {}, histograms: {} }];
  s.getState().loadRun(doc, summary([]), bs, "saved");
  expect(s.getState().run.tokens).toBeUndefined();
  expect(s.getState().run.tokenWeight).toBeUndefined();
  s.getState().runFrames(framesBuffer([[0, 1, 0, 0]]), "saved");
  expect(s.getState().run.tokens).toBeUndefined();
  s.getState().loadDoc(doc);
  expect(s.getState().run.tokens).toBeUndefined();
});

test("a flow run has no token track", () => {
  const s = fresh();
  const req = { ...toRunRequest(s.getState().doc), engine: "flow" as const };
  s.getState().runStarted(req, "r1");
  expect(s.getState().run.tokens).toBeUndefined();
  s.getState().runStarted(toRunRequest(s.getState().doc), "r2");
  expect(s.getState().run.tokens).toBeDefined();
});

test("connect accepts an explicit role and setLinkRole switches or rejects with notice", () => {
  const s = fresh();
  const co = s.getState().addBox("checkout", { x: 0, y: 0 });
  const pg = boxId(s.getState().doc, "postgres");
  expect(s.getState().connect(co, pg, "order_store")).toEqual({ ok: true, role: "order_store" });
  expect(s.getState().setLinkRole(`${co}->${pg}:order_store`, "stock_store")).toEqual({
    ok: true,
    role: "stock_store",
  });
  expect(params(s.getState().doc).design.links).toContainEqual({
    from: co,
    to: pg,
    role: "stock_store",
  });
  const bad = s.getState().setLinkRole(`${co}->${pg}:stock_store`, "payment_provider");
  expect(bad.ok).toBe(false);
  expect(s.getState().notice?.tone).toBe("error");
});

test("undo and redo walk design edits; a new edit drops redo; loading clears history", () => {
  const s = fresh();
  const base = s.getState().doc;
  s.getState().addBox("cache_kv", { x: 0, y: 0 });
  const added = s.getState().doc;
  s.getState().undo();
  expect(s.getState().doc).toBe(base);
  expect(s.getState().dirty).toBe(true);
  s.getState().redo();
  expect(s.getState().doc).toBe(added);
  s.getState().undo();
  s.getState().rename("other");
  expect(s.getState().future).toEqual([]);
  s.getState().loadDoc(base);
  expect(s.getState().past).toEqual([]);
});

test("quick layout moves of one box are one undo step, and history is bounded", () => {
  const s = fresh();
  const base = s.getState().doc;
  const id = params(base).design.boxes[0].id;
  for (let i = 0; i < 5; i++) s.getState().moveBox(id, { x: i, y: i });
  expect(s.getState().past).toEqual([base]);
  for (let i = 0; i < 60; i++) s.getState().setRequestField(["params", "scenario", "x", i], i);
  expect(s.getState().past.length).toBeLessThanOrEqual(50);
});

test("deleting several boxes together is one undo step", () => {
  const s = fresh();
  const before = s.getState().doc;
  const ids = params(s.getState().doc)
    .design.boxes.slice(-2)
    .map((b) => b.id);
  for (const id of ids) s.getState().removeBox(id);
  s.getState().undo();
  expect(s.getState().doc).toBe(before);
});

test("one drag is one undo step however slow; two drags never merge", () => {
  vi.useFakeTimers();
  const s = fresh();
  const pg = boxId(s.getState().doc, "postgres");
  const n = s.getState().past.length;
  const m = s.getState().moveBox;
  m(pg, { x: 1, y: 1 }, true);
  vi.advanceTimersByTime(5000);
  m(pg, { x: 2, y: 2 }, true);
  m(pg, { x: 3, y: 3 }, false);
  m(pg, { x: 4, y: 4 }, true);
  m(pg, { x: 5, y: 5 }, false);
  expect(s.getState().past.length).toBe(n + 2);
  vi.useRealTimers();
});
