import { z } from "zod";
import { PRESET_IDS } from "./presets";

export const STORY_SECTIONS = [
  "What happened",
  "Why it broke",
  "How they fixed it",
  "Reproduce it in Failcraft",
  "Sources",
];
export const BOX_SECTIONS = ["What it models", "Settings", "Failure modes", "Real mode", "Sources"];
export const BOX_CATEGORIES = ["traffic", "edge", "kubernetes", "services", "data"] as const;
export type BoxCategory = (typeof BOX_CATEGORIES)[number];

/** Same shape as fumadocs-mdx's schema context. */
export interface ContentFile {
  path: string;
  source: string;
}

const KEBAB = /^[a-z0-9]+(-[a-z0-9]+)*$/;
const text = z.string().min(1);
const kebab = z.string().regex(KEBAB);
const summary = z.string().min(1).max(200);
const httpUrl = z.url({ protocol: /^https?$/ });
const sourceKind = z.enum(["primary", "secondary"]);

export const isRepoPath = (url: string): boolean =>
  /^[A-Za-z0-9_][A-Za-z0-9._/-]*$/.test(url) && !url.split("/").includes("..");

const fileName = (path: string) => (path.split(/[\\/]/).pop() ?? "").replace(/\.mdx$/, "");

/** Splits on whole `---` lines (trailing whitespace ignored); null when there is no frontmatter. */
export function splitFrontmatter(source: string): { frontmatter: string; body: string } | null {
  const lines = source.split("\n");
  const end = lines.findIndex((l, i) => i > 0 && l.trimEnd() === "---");
  if (lines[0]?.trimEnd() !== "---" || end < 0) return null;
  return { frontmatter: lines.slice(1, end).join("\n"), body: lines.slice(end + 1).join("\n") };
}

/** Everything after the frontmatter (the whole source when there is none). */
export const bodyOf = (source: string): string => splitFrontmatter(source)?.body ?? source;

/** H2 titles outside fenced code blocks. */
function h2Titles(body: string): string[] {
  let fence: string | null = null;
  const titles: string[] = [];
  for (const line of body.split("\n")) {
    const f = /^\s*(```|~~~)/.exec(line)?.[1];
    if (f) fence = fence === null ? f : fence === f ? null : fence;
    else if (fence === null) {
      const m = /^## (.+?)\s*$/.exec(line);
      if (m) titles.push(m[1] as string);
    }
  }
  return titles;
}

function checkSections(
  body: string,
  required: string[],
  ctx: z.RefinementCtx,
  sourcesLast: boolean,
) {
  const found = h2Titles(body);
  const issue = (message: string) => ctx.addIssue({ code: "custom", path: ["body"], message });
  const missing = required.filter((r) => !found.includes(r));
  for (const m of missing) issue(`missing section: ${m}`);
  if (!missing.length) {
    const present = found.filter((f) => required.includes(f));
    if (present.join("|") !== required.join("|"))
      issue(`sections out of order: expected ${required.join(", ")}; found ${present.join(", ")}`);
  }
  if (sourcesLast && !missing.includes("Sources") && found.at(-1) !== "Sources")
    issue("Sources must be the last H2");
}

export const storySchema = (file: ContentFile) =>
  z
    .strictObject({
      slug: kebab,
      title: text,
      company: text,
      year: z.number().int().min(1970).max(2100).nullable(),
      summary,
      presets: z.array(z.enum(PRESET_IDS)),
      scenario: kebab.nullable(),
      tags: z.array(kebab),
      sources: z.array(z.strictObject({ title: text, url: httpUrl, kind: sourceKind })),
      verified: z.boolean(),
    })
    .superRefine((s, ctx) => {
      if (s.slug !== fileName(file.path))
        ctx.addIssue({
          code: "custom",
          path: ["slug"],
          message: `slug must equal the file name "${fileName(file.path)}"`,
        });
      if (s.verified && !s.sources.some((x) => x.kind === "primary"))
        ctx.addIssue({
          code: "custom",
          path: ["verified"],
          message: "verified: true needs at least one primary source",
        });
      const body = bodyOf(file.source);
      checkSections(body, STORY_SECTIONS, ctx, false);
      if (!body.includes("Failcraft is not affiliated with"))
        ctx.addIssue({
          code: "custom",
          path: ["body"],
          message: 'body must contain "Failcraft is not affiliated with …"',
        });
    });

export const boxSchema = (file: ContentFile) =>
  z
    .strictObject({
      kind: z.string().regex(/^[a-z0-9]+([_-][a-z0-9]+)*$/),
      title: text,
      category: z.enum(BOX_CATEGORIES),
      summary,
      real_default: text,
      real_alternatives: z.array(text),
      model_only: z.boolean(),
      available_from: z.enum(["P2a", "P2b", "P2c", "P2d"]).optional(),
      sources: z
        .array(
          z.strictObject({
            title: text,
            url: z.union([
              httpUrl,
              z.string().refine(isRepoPath, "not an http(s) URL or repo path"),
            ]),
            kind: sourceKind.optional(),
          }),
        )
        .min(1),
    })
    .superRefine((b, ctx) => {
      if (b.kind !== fileName(file.path))
        ctx.addIssue({
          code: "custom",
          path: ["kind"],
          message: `kind must equal the file name "${fileName(file.path)}"`,
        });
      checkSections(bodyOf(file.source), BOX_SECTIONS, ctx, true);
    });

export type StoryFrontmatter = z.infer<ReturnType<typeof storySchema>>;
export type BoxFrontmatter = z.infer<ReturnType<typeof boxSchema>>;
