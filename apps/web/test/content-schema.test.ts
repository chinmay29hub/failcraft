import { describe, expect, it } from "vitest";
import { boxSchema, storySchema } from "@/lib/content/schema";

const h2 = (names: string[]) => names.map((n) => `## ${n}\n\nText.\n`).join("\n");
const STORY_H2 = [
  "What happened",
  "Why it broke",
  "How they fixed it",
  "Reproduce it in Failcraft",
  "Sources",
];
const BOX_H2 = ["What it models", "Settings", "Failure modes", "Real mode", "Sources"];
const NOTE = "\n> Failcraft is not affiliated with Acme.\n";
const storyFile = (body = h2(STORY_H2) + NOTE) => ({
  path: "/r/stories/acme-2020.mdx",
  source: `---\n---\n${body}`,
});
const boxFile = (body = h2(BOX_H2), name = "postgres") => ({
  path: `/r/boxes/${name}.mdx`,
  source: `---\n---\n${body}`,
});
const story = {
  slug: "acme-2020",
  title: "Acme, 2020: a test",
  company: "Acme",
  year: 2020,
  summary: "One sentence.",
  presets: ["01-naive-rmw"],
  scenario: null,
  tags: ["oversell"],
  verified: true,
  sources: [{ title: "Post", url: "https://example.com/post", kind: "primary" }],
};
const box = {
  kind: "postgres",
  title: "Postgres",
  category: "data",
  summary: "Stock store.",
  real_default: "PostgreSQL 18/19",
  real_alternatives: ["Patroni"],
  model_only: false,
  available_from: "P2a",
  sources: [
    { title: "Spec", url: "2026-11-29-failcraft-design.md" },
    { title: "Docs", url: "https://www.postgresql.org/docs/" },
  ],
};
type Result = { error?: { issues: { path: PropertyKey[]; message: string }[] } };
const issues = (r: Result) => r.error?.issues.map((i) => `${i.path.join(".")}: ${i.message}`) ?? [];

describe("storySchema", () => {
  it("accepts a valid story", () =>
    expect(issues(storySchema(storyFile()).safeParse(story))).toEqual([]));
  it("accepts year null, no presets and no sources when unverified", () =>
    expect(
      issues(
        storySchema(storyFile()).safeParse({
          ...story,
          year: null,
          presets: [],
          sources: [],
          verified: false,
        }),
      ),
    ).toEqual([]));
  it.each([
    ["a slug that differs from the file name", { slug: "other" }, "slug"],
    ["an unknown preset", { presets: ["11-magic"] }, "presets"],
    ["a year as a string", { year: "2020" }, "year"],
    [
      "a javascript: source url",
      { sources: [{ ...story.sources[0], url: "javascript:alert(1)" }] },
      "sources",
    ],
    [
      "verified without a primary source",
      { sources: [{ ...story.sources[0], kind: "secondary" }] },
      "verified",
    ],
    ["a summary over 200 characters", { summary: "x".repeat(201) }, "summary"],
  ])("rejects %s", (_, patch, path) =>
    expect(
      issues(storySchema(storyFile()).safeParse({ ...story, ...patch })).some((m) =>
        m.startsWith(path),
      ),
    ).toBe(true),
  );
  it("rejects verified with no sources", () =>
    expect(
      issues(storySchema(storyFile()).safeParse({ ...story, sources: [] })).some((m) =>
        m.startsWith("verified"),
      ),
    ).toBe(true));
  it("rejects a misspelt key", () =>
    expect(issues(storySchema(storyFile()).safeParse({ ...story, presest: [] })).join()).toContain(
      "presest",
    ));
  it("rejects a missing section", () =>
    expect(
      issues(
        storySchema(storyFile(h2(STORY_H2.filter((n) => n !== "Why it broke")) + NOTE)).safeParse(
          story,
        ),
      ).join(),
    ).toContain("Why it broke"));
  it("rejects sections out of order", () =>
    expect(
      issues(storySchema(storyFile(h2([...STORY_H2].reverse()) + NOTE)).safeParse(story)).join(),
    ).toContain("order"));
  it("rejects a body without the not-affiliated note", () =>
    expect(issues(storySchema(storyFile(h2(STORY_H2))).safeParse(story)).join()).toContain(
      "not affiliated",
    ));
});

describe("boxSchema", () => {
  it("accepts a valid box with a repo-relative source", () =>
    expect(issues(boxSchema(boxFile()).safeParse(box))).toEqual([]));
  it.each([
    ["a kind that differs from the file name", { kind: "mysql" }, "kind"],
    ["an unknown category", { category: "network" }, "category"],
    [
      "a parent-directory source path",
      { sources: [{ title: "x", url: "docs/../../etc/passwd" }] },
      "sources",
    ],
    ["an unknown phase", { available_from: "P9" }, "available_from"],
    ["no sources", { sources: [] }, "sources"],
  ])("rejects %s", (_, patch, path) =>
    expect(
      issues(boxSchema(boxFile()).safeParse({ ...box, ...patch })).some((m) => m.startsWith(path)),
    ).toBe(true),
  );
  it("rejects a missing section", () =>
    expect(issues(boxSchema(boxFile(h2(BOX_H2.slice(0, 4)))).safeParse(box))).toEqual([
      "body: missing section: Sources",
    ]));
  it("accepts a box without available_from", () => {
    const { available_from, ...rest } = box;
    expect(issues(boxSchema(boxFile()).safeParse(rest))).toEqual([]);
  });
  it("accepts an underscored kind", () =>
    expect(
      issues(boxSchema(boxFile(h2(BOX_H2), "node_pool")).safeParse({ ...box, kind: "node_pool" })),
    ).toEqual([]));
  it("ignores H2 lines inside code fences", () =>
    expect(
      issues(boxSchema(boxFile(`${h2(BOX_H2)}\n\`\`\`md\n## Extra\n\`\`\`\n`)).safeParse(box)),
    ).toEqual([]));
  it("rejects a Sources section that is not last", () =>
    expect(
      issues(boxSchema(boxFile(`${h2(BOX_H2)}## Extra\n\nText.\n`)).safeParse(box)).join(),
    ).toContain("last"));
});
