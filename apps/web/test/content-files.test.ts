import { existsSync } from "node:fs";
import { join } from "node:path";
import { type BoxKind, boxBranch } from "@failcraft/sim-flashsale-ui";
import { describe, expect, it } from "vitest";
import { PRESET_IDS } from "@/lib/content/presets";
import { frontmatterOf, REPO_ROOT, readContent } from "@/lib/content/read";
import { bodyOf, boxSchema, isRepoPath, storySchema } from "@/lib/content/schema";

const stories = readContent("stories");
const boxes = readContent("boxes");

const failures = (
  entries: ReturnType<typeof readContent>,
  schema: typeof storySchema | typeof boxSchema,
) =>
  entries.flatMap(({ name, path, source, frontmatter }) =>
    (schema({ path, source }).safeParse(frontmatter).error?.issues ?? []).map(
      (i) => `${name}: ${i.path.join(".")}: ${i.message}`,
    ),
  );

describe("real content", () => {
  it("there is content to build", () => {
    expect(stories.length).toBeGreaterThan(0);
    expect(boxes.length).toBeGreaterThan(0);
  });
  it("every story meets the contract", () => expect(failures(stories, storySchema)).toEqual([]));
  it("every preset has at least one story", () => {
    const covered = new Set(
      stories.flatMap((s) => (s.frontmatter as { presets: string[] }).presets),
    );
    expect(PRESET_IDS.filter((id) => !covered.has(id))).toEqual([]);
  });
  it("every box meets the contract", () => expect(failures(boxes, boxSchema)).toEqual([]));
  it("every repo-relative box source exists", () => {
    const missing = boxes.flatMap(({ name, frontmatter }) =>
      ((frontmatter as { sources?: { url: string }[] }).sources ?? [])
        .filter((s) => isRepoPath(s.url) && !existsSync(join(REPO_ROOT, s.url)))
        .map((s) => `${name}: ${s.url}`),
    );
    expect(missing).toEqual([]);
  });
  it("frontmatterOf splits on whole lines", () => {
    expect(frontmatterOf("---\nurl: https://x.test/a---b\n---\nBody\n\n---\n\nText\n")).toEqual({
      url: "https://x.test/a---b",
    });
  });
  it("frontmatterOf throws without frontmatter", () => {
    expect(() => frontmatterOf("Body\n")).toThrow();
  });
  it("story prose does not name frontmatter fields", () => {
    const offenders = stories
      .filter(({ source }) => {
        return /`(?:slug|year|summary|presets|scenario|tags|sources|verified)`/.test(
          bodyOf(source),
        );
      })
      .map((s) => s.name);
    expect(offenders).toEqual([]);
  });
  it("box prose does not name frontmatter or internal phases", () => {
    const offenders = boxes
      .filter(({ source }) => /frontmatter|\bP2[a-d]\b/.test(bodyOf(source)))
      .map((b) => b.name);
    expect(offenders).toEqual([]);
  });
  it("box source titles do not name internal phases", () => {
    const offenders = boxes.flatMap(({ name, frontmatter }) =>
      ((frontmatter as { sources?: { title: string }[] }).sources ?? [])
        .filter((s) => /\bP2[a-d]\b/.test(s.title))
        .map((s) => `${name}: ${s.title}`),
    );
    expect(offenders).toEqual([]);
  });
  it("every story source URL is listed under its Sources section", () => {
    const missing = stories.flatMap(({ name, source, frontmatter }) => {
      const listed = bodyOf(source).split(/^## Sources$/m)[1] ?? "";
      return ((frontmatter as { sources?: { url: string }[] }).sources ?? [])
        .filter((s) => !listed.includes(s.url))
        .map((s) => `${name}: ${s.url}`);
    });
    expect(missing).toEqual([]);
  });
  it("every top-level setting a box page documents is a field of that box", () => {
    const documented = [
      "deployment",
      "gateway",
      "order_saga",
      "autoscaler",
      "payment",
      "postgres",
      "nosql",
    ];
    const pages = boxes.filter((b) => documented.includes(b.name));
    expect(pages).toHaveLength(documented.length);
    const bad = pages.flatMap(({ name, source, frontmatter }) => {
      const props = Object.keys(
        (boxBranch((frontmatter as { kind: BoxKind }).kind).properties ?? {}) as object,
      );
      const settings =
        bodyOf(source)
          .split(/^## /m)
          .find((x) => x.startsWith("Settings")) ?? "";
      return [...settings.matchAll(/^- `([a-z_0-9]+)`/gm)]
        .map((m) => m[1])
        .filter((f) => !props.includes(f))
        .map((f) => `${name}: ${f}`);
    });
    expect(bad).toEqual([]);
  });
});
