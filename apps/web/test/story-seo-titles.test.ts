import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { STORY_SEO_TITLES } from "../lib/content/stories";
import { seoTitle } from "../lib/seo";

const dir = join(__dirname, "../../../sims/flashsale/content/stories");

describe("story <title>s", () => {
  it("never end in an ellipsis and fit the 60-char budget", () => {
    for (const f of readdirSync(dir).filter((n) => n.endsWith(".mdx"))) {
      const slug = f.replace(/\.mdx$/, "");
      const raw = /^title: "(.*)"$/m.exec(readFileSync(join(dir, f), "utf8"))?.[1] ?? "";
      const t = seoTitle(STORY_SEO_TITLES[slug] ?? raw.replace(/\\"/g, '"'));
      expect(t, slug).not.toMatch(/…$/);
      expect(`${t} · Failcraft`.length, slug).toBeLessThanOrEqual(60);
    }
  });
});
