// Node only: tests and e2e import this, `app/` never does.
import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { parse } from "yaml";
import { splitFrontmatter } from "./schema";

export type ContentKind = "stories" | "boxes";

export interface ContentEntry {
  name: string;
  path: string;
  source: string;
  frontmatter: unknown;
}

// lib/content -> repo root. `__dirname` exists under Vitest and Playwright's CJS transform.
export const REPO_ROOT = join(__dirname, "../../../..");

/** Parses the lines between the opening `---` line and the next line that is exactly `---`. */
export function frontmatterOf(source: string): unknown {
  const parts = splitFrontmatter(source);
  if (!parts) throw new Error("no frontmatter");
  return parse(parts.frontmatter);
}

export function readContent(kind: ContentKind): ContentEntry[] {
  const dir = join(REPO_ROOT, "sims/flashsale/content", kind);
  return readdirSync(dir)
    .filter((f) => f.endsWith(".mdx"))
    .sort()
    .map((f) => {
      const path = join(dir, f);
      const source = readFileSync(path, "utf8");
      return { name: f.slice(0, -4), path, source, frontmatter: frontmatterOf(source) };
    });
}
