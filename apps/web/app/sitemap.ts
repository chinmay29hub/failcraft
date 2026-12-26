import { execSync } from "node:child_process";
import type { MetadataRoute } from "next";
import { sitemapPaths } from "@/lib/seo";
import { SITE_URL } from "@/lib/site";
import { allBoxes, allStories, docsSource } from "@/lib/source";

export const dynamic = "force-static";

// shortcut: one site-wide lastmod (the last commit), not per-page; upgrade if pages get their own dates.
function lastModified(): Date {
  try {
    return new Date(
      execSync("git log -1 --format=%cI", { stdio: ["ignore", "pipe", "ignore"] })
        .toString()
        .trim(),
    );
  } catch {
    return new Date();
  }
}

const priority = (path: string) =>
  path === "/"
    ? 1
    : path === "/scenarios/" || path === "/sim/flashsale/" || path === "/docs/"
      ? 0.9
      : path.startsWith("/stories/")
        ? 0.8
        : 0.6;

export default function sitemap(): MetadataRoute.Sitemap {
  const lastModifiedAt = lastModified();
  return sitemapPaths({
    stories: allStories,
    boxes: allBoxes,
    docs: docsSource.getPages().map((p) => p.url),
  }).map((path) => ({
    url: SITE_URL + path,
    lastModified: lastModifiedAt,
    changeFrequency: "monthly",
    priority: priority(path),
  }));
}
