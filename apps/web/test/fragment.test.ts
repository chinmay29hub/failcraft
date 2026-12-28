// @vitest-environment node
import { describe, expect, test } from "vitest";
import { workspaceHref } from "@/lib/content/presets";
import { type FragmentState, fragmentFor, parseFragment } from "@/lib/workspace/fragment";

describe("fragment", () => {
  test("parseFragment prefers d, then run, then design, then preset", () => {
    expect(parseFragment("#preset=a&design=b&run=c&d=xyz")).toEqual({
      kind: "share",
      payload: "xyz",
    });
    expect(parseFragment("preset=a&design=b&run=c")).toEqual({ kind: "run", id: "c" });
    expect(parseFragment("#preset=a&design=b")).toEqual({ kind: "design", id: "b" });
    expect(parseFragment("#preset=a")).toEqual({ kind: "preset", id: "a" });
    expect(parseFragment("#preset=a&autorun=1")).toEqual({ kind: "preset", id: "a" });
  });
  test("parseFragment reads scenario only with preset", () => {
    expect(parseFragment("#preset=a&scenario=s")).toEqual({
      kind: "preset",
      id: "a",
      scenario: "s",
    });
    expect(parseFragment("#design=b&scenario=s")).toEqual({ kind: "design", id: "b" });
  });
  test("parseFragment ignores malformed ids", () => {
    expect(parseFragment("#design=../x")).toEqual({ kind: "none" });
    expect(parseFragment("#preset=a&scenario=../x")).toEqual({ kind: "none" });
    expect(parseFragment(`#run=${"a".repeat(65)}`)).toEqual({ kind: "none" });
  });
  test("parseFragment keeps a malformed d= as a share, so the loader reports it", () => {
    expect(parseFragment("#d=ab!/=")).toEqual({ kind: "share", payload: "ab!/=" });
    expect(parseFragment("#d=")).toEqual({ kind: "share", payload: "" });
  });
  test("parseFragment empty hashes", () => {
    expect(parseFragment("")).toEqual({ kind: "none" });
    expect(parseFragment("#")).toEqual({ kind: "none" });
  });
  test("fragmentFor round-trips", () => {
    const states: Exclude<FragmentState, { kind: "none" }>[] = [
      { kind: "share", payload: "abc_-9" },
      { kind: "run", id: "r1" },
      { kind: "design", id: "d1" },
      { kind: "preset", id: "p1" },
      { kind: "preset", id: "p1", scenario: "s1" },
    ];
    for (const s of states) expect(parseFragment(fragmentFor(s))).toEqual(s);
    expect(fragmentFor({ kind: "share", payload: "abc" })).toBe("#d=abc");
  });
  test("P4's deep link parses and fragmentFor rebuilds it", () => {
    const href = workspaceHref("01-naive-rmw", "alibaba-2012-mini", "/sim/flashsale/") as string;
    const state = { kind: "preset", id: "01-naive-rmw", scenario: "alibaba-2012-mini" } as const;
    expect(parseFragment(new URL(href, "https://x").hash)).toEqual(state);
    expect(fragmentFor(state)).toBe(href.slice(href.indexOf("#")));
  });
});

test("tab deep links", async () => {
  const { parseTab, withTab, parseFragment } = await import("@/lib/workspace/fragment");
  expect(parseTab("#tab=compare")).toBe("compare");
  expect(parseTab("#preset=01-naive-rmw&tab=runs")).toBe("runs");
  expect(parseTab("#tab=nope")).toBeNull();
  expect(parseFragment("#preset=01-naive-rmw&tab=runs")).toEqual({
    kind: "preset",
    id: "01-naive-rmw",
  });
  expect(withTab("#preset=a", "report")).toBe("#preset=a&tab=report");
  expect(withTab("#preset=a&tab=report", "workspace")).toBe("#preset=a");
  expect(withTab("", "workspace")).toBe("");
});
