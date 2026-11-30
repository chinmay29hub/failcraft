// @vitest-environment node
import { expect, test } from "vitest";
import { reportSources, toReportSources } from "@/lib/report/sources";
import { repoFileUrl } from "@/lib/site";

const stories = [
  {
    slug: "alibaba",
    title: "Alibaba Double 11, 2012",
    presets: ["01-naive-rmw", "05-group-commit"],
    sources: [
      { title: "Part 1", url: "https://example.com/a" },
      { title: "Notes", url: "docs/research/x.md" },
    ],
  },
  {
    slug: "other",
    title: "Other",
    presets: ["02-x"],
    sources: [{ title: "O", url: "https://o.dev" }],
  },
];
const boxes = [
  {
    kind: "postgres",
    title: "Postgres",
    sources: [
      { title: "PG docs", url: "https://pg.dev" },
      { title: "Part 1 again", url: "https://example.com/a" },
    ],
  },
  { kind: "redis", title: "Redis", sources: [{ title: "R", url: "https://redis.io" }] },
];
const all = toReportSources(stories, boxes);

test("toReportSources turns repo paths into GitHub links", () => {
  expect(all.stories[0].sources[1].url).toBe(repoFileUrl("docs/research/x.md"));
  expect(all.stories[0].sources[0].url).toBe("https://example.com/a");
  expect(all.boxes[0]).toEqual({ kind: "postgres", title: "Postgres", sources: expect.any(Array) });
});

test("reportSources picks the preset's stories, then the design's box kinds, once per URL", () => {
  expect(reportSources(all, "01-naive-rmw", ["postgres"])).toEqual([
    { title: "Part 1", url: "https://example.com/a", via: "story: Alibaba Double 11, 2012" },
    {
      title: "Notes",
      url: repoFileUrl("docs/research/x.md"),
      via: "story: Alibaba Double 11, 2012",
    },
    { title: "PG docs", url: "https://pg.dev", via: "box reference: Postgres" },
  ]);
});

test("reportSources with no preset lists box references only", () => {
  expect(reportSources(all, undefined, ["redis", "postgres"]).map((s) => s.via)).toEqual([
    "box reference: Postgres",
    "box reference: Postgres",
    "box reference: Redis",
  ]);
});
