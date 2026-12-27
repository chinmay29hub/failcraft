// @vitest-environment node
import { expect, test, vi } from "vitest";
import { EMBED_ONLY, embedHref, embedLoad, embedSnippet, embedState } from "@/lib/workspace/embed";

const noDeps = () => ({
  getRun: vi.fn(),
  getDesign: vi.fn(),
  recentDesigns: vi.fn(),
  engineAvailable: vi.fn(async () => false),
});

test("embedState reads the fragment, then the query", () => {
  expect(embedState("#preset=01-naive-rmw", "")).toEqual({ kind: "preset", id: "01-naive-rmw" });
  expect(embedState("", "?preset=02-select-for-update&scenario=alibaba-2012-mini")).toEqual({
    kind: "preset",
    id: "02-select-for-update",
    scenario: "alibaba-2012-mini",
  });
  expect(embedState("#d=abc", "?preset=x")).toEqual({ kind: "share", payload: "abc" });
});

test("embedState never takes a design, run or saved design from the query", () => {
  for (const q of ["?d=abc", "?run=x", "?design=y", "?d=abc&preset=01-naive-rmw"])
    expect(embedState("", q).kind).toBe(q.includes("preset") ? "preset" : "none");
  expect(embedState("", "?d=abc")).toEqual({ kind: "none" });
});

test("embedLoad refuses saved-run and saved-design ids", async () => {
  const deps = noDeps();
  for (const state of [
    { kind: "run", id: "x" },
    { kind: "design", id: "y" },
  ] as const) {
    const r = await embedLoad(state, deps);
    expect(r.notice).toEqual({ tone: "error", text: "Embeds open presets and share links only." });
    expect(r.notice?.text).toBe(EMBED_ONLY);
    expect(r.doc.preset).toBe("01-naive-rmw");
    expect(r.autoRun).toBe(false);
  }
  expect(
    [deps.getRun, deps.getDesign, deps.recentDesigns].every((f) => f.mock.calls.length === 0),
  ).toBe(true);
});

test("embedLoad opens the default preset for an empty fragment without touching storage", async () => {
  const deps = noDeps();
  const r = await embedLoad({ kind: "none" }, deps);
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.autoRun).toBe(true);
  expect(r.notice).toBeUndefined();
  expect(deps.recentDesigns).not.toHaveBeenCalled();
});

test("embedLoad plays a preset and reports an unknown one", async () => {
  const ok = await embedLoad({ kind: "preset", id: "04-conditional-update" }, noDeps());
  expect(ok.doc.preset).toBe("04-conditional-update");
  expect(ok.autoRun).toBe(true);
  const bad = await embedLoad({ kind: "preset", id: "nope" }, noDeps());
  expect(bad.notice).toEqual({ tone: "error", text: 'Unknown preset "nope".' });
  expect(bad.doc.preset).toBe("01-naive-rmw");
});

test("embedHref links back to the workspace with the same state", () => {
  expect(embedHref({ kind: "preset", id: "01-naive-rmw", scenario: "alibaba-2012-mini" })).toBe(
    "/sim/flashsale/#preset=01-naive-rmw&scenario=alibaba-2012-mini&autorun=1",
  );
  expect(embedHref({ kind: "share", payload: "abc" })).toBe("/sim/flashsale/#d=abc");
  expect(embedHref({ kind: "run", id: "x" })).toBe("/sim/flashsale/");
  expect(embedHref({ kind: "none" })).toBe("/sim/flashsale/");
});

test("embedSnippet escapes the title and uses the live site", () => {
  const s = embedSnippet("abc", `a"b<c'd`);
  expect(s).toContain('src="https://failcraft.vercel.app/embed/#d=abc"');
  expect(s).toContain('title="Failcraft: a&quot;b&lt;c&#39;d"');
  expect(embedSnippet("abc", "x&>y")).toContain('title="Failcraft: x&amp;&gt;y"');
  expect(s).toBe(
    `<iframe src="https://failcraft.vercel.app/embed/#d=abc" title="Failcraft: a&quot;b&lt;c&#39;d" width="100%" height="460" style="border:0;border-radius:12px" loading="lazy"></iframe>`,
  );
});

test("embedSnippet escapes a hostile fragment and name inside the attributes", () => {
  const html = embedSnippet('x"><script>1</script>', 'a"b<c>');
  expect(html).not.toContain("<script>");
  expect(html).toContain('title="Failcraft: a&quot;b&lt;c&gt;"');
});
