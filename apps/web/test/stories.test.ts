import { describe, expect, it } from "vitest";
import {
  compareStories,
  featuredStories,
  filterByTag,
  storiesByPreset,
  tagCounts,
} from "@/lib/content/stories";

const s = (title: string, year: number | null) => ({ title, year });

describe("compareStories", () => {
  it("sorts by year descending with null last, then by title", () => {
    expect(
      [s("Alibaba", 2012), s("Nike", null), s("Uber", 2026), s("Amazon", null), s("GitHub", 2026)]
        .sort(compareStories)
        .map((x) => x.title),
    ).toEqual(["GitHub", "Uber", "Alibaba", "Amazon", "Nike"]);
  });
});

describe("library helpers", () => {
  const cards = [
    { tags: ["a", "b"], presets: ["01-naive-rmw", "05-group-commit"] },
    { tags: ["a", "c"], presets: [] },
    { tags: [], presets: ["01-naive-rmw"] },
  ] as const;
  const mut = cards.map((c) => ({ tags: [...c.tags], presets: [...c.presets] }));

  it("tagCounts sorts by count desc then tag asc", () => {
    expect(tagCounts(mut)).toEqual([
      { tag: "a", count: 2 },
      { tag: "b", count: 1 },
      { tag: "c", count: 1 },
    ]);
  });

  it("filterByTag returns everything for null and nothing for an unknown tag", () => {
    expect(filterByTag(mut, null)).toEqual(mut);
    expect(filterByTag(mut, "nope")).toEqual([]);
    expect(filterByTag(mut, "c")).toEqual([mut[1]]);
  });

  it("storiesByPreset has every preset key and groups stories under each", () => {
    const m = storiesByPreset(mut as never);
    expect(m.size).toBe(10);
    expect(m.get("01-naive-rmw")).toEqual([mut[0], mut[2]]);
    expect(m.get("05-group-commit")).toEqual([mut[0]]);
    expect(m.get("10-lottery")).toEqual([]);
  });
});

describe("featuredStories", () => {
  const f = (title: string, year: number | null, verified: boolean, presets: string[]) => ({
    title,
    year,
    verified,
    presets: presets as never,
  });
  it("keeps verified stories with presets, ordered by lowest preset then compareStories", () => {
    const list = [
      f("Unverified", 2030, false, ["01-naive-rmw"]),
      f("No presets", 2029, true, []),
      f("Queue", 2026, true, ["09-waiting-room"]),
      f("Stock", 2020, true, ["01-naive-rmw"]),
    ];
    expect(featuredStories(list, 2).map((x) => x.title)).toEqual(["Stock", "Queue"]);
    expect(featuredStories(list).map((x) => x.title)).toEqual(["Stock", "Queue"]);
  });
});
