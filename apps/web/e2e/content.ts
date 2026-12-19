import { readFileSync } from "node:fs";
import { join } from "node:path";
import { readContent } from "../lib/content/read";
import type { BoxFrontmatter, StoryFrontmatter } from "../lib/content/schema";

export const stories = (): StoryFrontmatter[] =>
  readContent("stories").map((e) => e.frontmatter as StoryFrontmatter);
export const boxes = (): BoxFrontmatter[] =>
  readContent("boxes").map((e) => e.frontmatter as BoxFrontmatter);

export function sitemapPaths(): string[] {
  const sitemap = readFileSync(join(__dirname, "../out/sitemap.xml"), "utf8");
  return [...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)]
    .map(([, url]) => new URL(url).pathname)
    .sort();
}
