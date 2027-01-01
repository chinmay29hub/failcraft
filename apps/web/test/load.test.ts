// @vitest-environment node
import { SIM_ID } from "@failcraft/sim-flashsale-ui";
import { expect, test } from "vitest";
import { PRESETS as P4_PRESETS, workspaceHref } from "@/lib/content/presets";
import { readContent } from "@/lib/content/read";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import { canonical, type WorkspaceDoc } from "@/lib/workspace/doc";
import { parseFragment } from "@/lib/workspace/fragment";
import {
  docFromPreset,
  type LoadDeps,
  loadFromFragment,
  params,
  withLayout,
} from "@/lib/workspace/load";
import { encodeShare, type SharePayload } from "@/lib/workspace/share";
import { presetDoc, runRecord } from "./fixtures";

const deps = (over: Partial<LoadDeps> = {}): LoadDeps => ({
  getDesign: async () => undefined,
  getRun: async () => undefined,
  recentDesigns: async () => [],
  engineAvailable: async () => false,
  ...over,
});
const share = async (doc: WorkspaceDoc, engine_version = ENGINE_VERSION) =>
  encodeShare({ v: 1, engine_version, doc });
const design = (doc: WorkspaceDoc, id = "d1") => ({
  id,
  sim: SIM_ID,
  name: doc.name,
  doc,
  createdAt: 1,
  updatedAt: 2,
});

test("a valid share link loads verbatim", async () => {
  const doc = presetDoc();
  const r = await loadFromFragment({ kind: "share", payload: await share(doc) });
  expect(canonical(r.doc)).toBe(canonical(doc));
  expect(r.notice).toBeUndefined();
});

test("a share link with an invalid design loads but does not auto-run", async () => {
  const doc = structuredClone(presetDoc());
  params(doc).design.links = [];
  const r = await loadFromFragment({ kind: "share", payload: await share(doc) });
  expect(canonical(r.doc)).toBe(canonical(doc));
});

test.each([
  [
    "no skus",
    (d: WorkspaceDoc) => {
      params(d).scenario.skus = [];
    },
  ],
  [
    "a million buckets",
    (d: WorkspaceDoc) => {
      d.request.options = { ...d.request.options, bucket_ms: 1 };
      d.request.duration_ms = 1_000_000;
    },
  ],
  [
    "too many events",
    (d: WorkspaceDoc) => {
      d.request.options = { ...d.request.options, max_events: Number.MAX_SAFE_INTEGER };
    },
  ],
])("a share link with %s falls back with a notice and never auto-runs", async (_, mutate) => {
  const doc = structuredClone(presetDoc());
  mutate(doc);
  const r = await loadFromFragment({ kind: "share", payload: await share(doc) });
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.notice).toEqual({ tone: "error", text: expect.stringContaining("valid FlashSale") });
});

test("an archived engine replays the link on that version", async () => {
  const r = await loadFromFragment(
    { kind: "share", payload: await share(presetDoc(), "0.0.1") },
    deps({ engineAvailable: async (version) => version === "0.0.1" }),
  );
  expect(r.engineVersion).toBe("0.0.1");
  expect(r.notice).toEqual({
    tone: "info",
    text: "This link was made with engine 0.0.1. It replays on that engine, so the results match the original.",
  });
});

test("a missing engine requires confirmation before using the current version", async () => {
  const r = await loadFromFragment(
    { kind: "share", payload: await share(presetDoc(), "0.0.1") },
    deps(),
  );
  expect(r.engineVersion).toBeUndefined();
  expect(r.notice).toEqual({
    tone: "info",
    action: "rerun-current",
    text: `This link was made with engine 0.0.1, which this site no longer has. Re-run it with the current engine (${ENGINE_VERSION}); results may differ.`,
  });
});

const payloadFor = async (code: string): Promise<string> => {
  if (code === "malformed") return "AAAA";
  if (code === "too_large")
    return encodeShare({
      v: 1,
      engine_version: "x".repeat(2_000_000),
      doc: presetDoc(),
    } as SharePayload);
  if (code === "unsupported_version")
    return encodeShare({ v: 2, engine_version: "1", doc: presetDoc() } as unknown as SharePayload);
  const doc = structuredClone(presetDoc());
  (params(doc).design.boxes[0] as unknown as Record<string, unknown>).bogus = 1;
  return encodeShare({ v: 1, engine_version: ENGINE_VERSION, doc });
};
test.each([
  ["malformed", "damaged or incomplete"],
  ["too_large", "too large to open"],
  ["unsupported_version", "newer version"],
  ["invalid", "valid FlashSale design"],
])("share error %s falls back to the default preset", async (code, text) => {
  const r = await loadFromFragment({ kind: "share", payload: await payloadFor(code) });
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.notice).toEqual({ tone: "error", text: expect.stringContaining(text) });
});

test("saved designs and runs open with their ids", async () => {
  const doc = presetDoc("02-select-for-update");
  const d = await loadFromFragment(
    { kind: "design", id: "d1" },
    deps({ getDesign: async () => design(doc) }),
  );
  expect(d.doc.preset).toBe("02-select-for-update");
  expect(d.designId).toBe("d1");

  const rec = runRecord({ doc });
  const r = await loadFromFragment({ kind: "run", id: rec.id }, deps({ getRun: async () => rec }));
  expect(r.doc.preset).toBe("02-select-for-update");
  expect(r.run).toEqual({ runId: rec.id, summary: rec.summary, buckets: rec.buckets });
});

test("missing designs and runs fall back with a message", async () => {
  const d = await loadFromFragment({ kind: "design", id: "nope" }, deps());
  expect(d.doc.preset).toBe("01-naive-rmw");
  expect(d.notice).toEqual({
    tone: "error",
    text: "That saved design no longer exists in this browser.",
  });
  const r = await loadFromFragment({ kind: "run", id: "nope" }, deps());
  expect(r.run).toBeUndefined();
  expect(r.notice).toEqual({
    tone: "error",
    text: "That saved run no longer exists in this browser.",
  });
});

test("a stored doc in an old format falls back with a message", async () => {
  const bad = { ...design(presetDoc()), doc: { v: 9 } as unknown as WorkspaceDoc };
  const r = await loadFromFragment(
    { kind: "design", id: "d1" },
    deps({ getDesign: async () => bad }),
  );
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.notice).toEqual({
    tone: "error",
    text: "A saved design could not be opened because its format changed.",
  });
});

test("a bare URL opens the newest design, else the default; storage errors are silent", async () => {
  const doc = presetDoc("03-optimistic-retry");
  const newest = await loadFromFragment(
    { kind: "none" },
    deps({ recentDesigns: async () => [design(doc, "new")] }),
  );
  expect(newest.doc.preset).toBe("03-optimistic-retry");
  expect(newest.designId).toBe("new");
  const empty = await loadFromFragment({ kind: "none" }, deps());
  expect(empty.doc.preset).toBe("01-naive-rmw");
  expect(empty.designId).toBeUndefined();
  const broken = await loadFromFragment(
    { kind: "none" },
    deps({
      recentDesigns: async () => {
        throw new Error("no IndexedDB");
      },
    }),
  );
  expect(broken.doc.preset).toBe("01-naive-rmw");
  expect(broken.notice).toBeUndefined();
});

test("withLayout fills only missing positions and never touches the request", () => {
  const doc = presetDoc();
  const [first, ...rest] = Object.keys(doc.layout);
  const partial = { ...doc, layout: { [first]: { x: 7, y: 9 } } };
  const out = withLayout(partial);
  expect(out.layout[first]).toEqual({ x: 7, y: 9 });
  for (const id of rest) expect(out.layout[id]).toEqual(doc.layout[id]);
  expect(out.request).toBe(partial.request);
  expect(withLayout(doc)).toBe(doc);
});

// P4's `PRESETS` is the display list; this pins its available ids to P3a's.
test("every P4 deep link opens its preset without a notice", async () => {
  const scenarios = [
    null,
    ...new Set(
      readContent("stories")
        .map((e) => (e.frontmatter as { scenario: string | null }).scenario)
        .filter(Boolean),
    ),
  ];
  for (const p of P4_PRESETS.filter((x) => x.available))
    for (const sc of scenarios) {
      const href = workspaceHref(p.id, sc, "/sim/flashsale/") as string;
      const r = await loadFromFragment(parseFragment(new URL(href, "https://x").hash), deps());
      expect(r.notice, href).toBeUndefined();
      expect(r.doc.preset, href).toBe(p.id);
    }
});

test("an unknown scenario opens the preset with the default scenario and says so", async () => {
  const r = await loadFromFragment(
    { kind: "preset", id: "01-naive-rmw", scenario: "nope" },
    deps(),
  );
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.notice).toEqual({
    tone: "error",
    text: 'Unknown scenario "nope". Showing the default scenario.',
  });
  // Object prototype names are not scenarios.
  const p = await loadFromFragment(
    { kind: "preset", id: "01-naive-rmw", scenario: "constructor" },
    deps(),
  );
  expect(p.notice?.text).toContain('Unknown scenario "constructor"');
});

test("a damaged share payload opens the default with the damaged-link notice", async () => {
  for (const payload of ["!!!notbase64!!!", ""]) {
    const r = await loadFromFragment({ kind: "share", payload }, deps());
    expect(r.notice?.text).toBe("This share link is damaged or incomplete.");
  }
});

test("an unknown preset opens the default with a message", async () => {
  const r = await loadFromFragment({ kind: "preset", id: "99-nope" }, deps());
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.notice).toEqual({ tone: "error", text: 'Unknown preset "99-nope".' });
});

test("giant deep link builds a flow request", async () => {
  const r = await loadFromFragment(
    parseFragment("#preset=04-conditional-update&scenario=double11-peak"),
    deps(),
  );
  expect(r.doc.request.engine).toBe("flow");
  const checkout = params(r.doc).design.boxes.find((b) => b.kind === "checkout");
  expect((checkout as unknown as { replicas: number }).replicas).toBe(2000);
});

test("share link round-trips engine flow", async () => {
  const doc = structuredClone(presetDoc());
  doc.request.engine = "flow";
  const r = await loadFromFragment({ kind: "share", payload: await share(doc) });
  expect(r.doc.request.engine).toBe("flow");
});

test("a measured run named by #run= is refused; a flow run opens", async () => {
  const real = runRecord({ mode: "real" });
  const r = await loadFromFragment(
    { kind: "run", id: real.id },
    deps({ getRun: async () => real }),
  );
  expect(r.run).toBeUndefined();
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.notice).toEqual({
    tone: "error",
    text: "A measured run can't be opened on the canvas. Compare it with other runs in the Compare tab.",
  });
  const doc = presetDoc();
  doc.request.engine = "flow";
  const flow = runRecord({ doc });
  const f = await loadFromFragment(
    { kind: "run", id: flow.id },
    deps({ getRun: async () => flow }),
  );
  expect(f.run?.runId).toBe(flow.id);
  expect(f.doc.request.engine).toBe("flow");
});

test("an old autorun=1 is ignored: a link only loads the design", () => {
  expect(parseFragment("#preset=01-naive-rmw")).toEqual({
    kind: "preset",
    id: "01-naive-rmw",
  });
});

test("a carried bots scenario is dropped when the preset has no bots box", () => {
  const botsScenario = params(presetDoc("10-lottery")).scenario;
  expect(botsScenario.bots).not.toBeNull();
  expect(botsScenario.bots).not.toBeUndefined();
  // Custom doc / preset 01 with a manually added Bots box, switched to 04:
  // openPreset carries the scenario, docFromPreset must reconcile it.
  const doc = docFromPreset("04-conditional-update", botsScenario);
  expect(doc).toBeDefined();
  expect(params(doc as WorkspaceDoc).scenario.bots ?? null).toBeNull();
  expect(params(doc as WorkspaceDoc).design.boxes.some((b) => b.kind === "bots")).toBe(false);
  // Reset to preset on an already-broken doc recovers the same way.
  const reset = docFromPreset("04-conditional-update", params(doc as WorkspaceDoc).scenario);
  expect(params(reset as WorkspaceDoc).scenario.bots ?? null).toBeNull();
  // A preset with a bots box keeps its bots scenario, unchanged.
  const kept = docFromPreset("10-lottery", botsScenario);
  expect(params(kept as WorkspaceDoc).scenario.bots).toEqual(botsScenario.bots);
});

test("a saved design with an orphan bots scenario self-heals on load", async () => {
  const doc = structuredClone(presetDoc("04-conditional-update"));
  params(doc).scenario.bots = params(presetDoc("10-lottery")).scenario.bots;
  const r = await loadFromFragment(
    { kind: "design", id: "d1" },
    deps({ getDesign: async () => design(doc) }),
  );
  expect(params(r.doc).scenario.bots ?? null).toBeNull();
  expect(r.doc.preset).toBe("04-conditional-update");
  // A saved design that has a bots box keeps its bots scenario, unchanged.
  const keptDoc = structuredClone(presetDoc("10-lottery"));
  const keptBots = params(keptDoc).scenario.bots;
  expect(keptBots).not.toBeNull();
  expect(keptBots).not.toBeUndefined();
  const kept = await loadFromFragment(
    { kind: "design", id: "d1" },
    deps({ getDesign: async () => design(keptDoc) }),
  );
  expect(params(kept.doc).scenario.bots).toEqual(keptBots);
});

test("carried faults with no target role in the preset are dropped, supported ones kept", () => {
  const scenario = structuredClone(params(presetDoc("08-redis-queue")).scenario);
  scenario.faults = [
    { at_ms: 1000, target: "queue_consumer", kind: { kind: "down", duration_ms: 1000 } },
    { at_ms: 1000, target: "stock_store", kind: { kind: "down", duration_ms: 1000 } },
  ] as typeof scenario.faults;
  const doc = docFromPreset("04-conditional-update", scenario) as WorkspaceDoc;
  expect(params(doc).scenario.faults?.map((f) => f.target)).toEqual(["stock_store"]);
});
