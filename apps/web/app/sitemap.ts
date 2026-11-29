import type { MetadataRoute } from "next";
import { sitemapPaths } from "@/lib/seo";
import { SITE_URL } from "@/lib/site";
import { allBoxes, allStories, docsSource } from "@/lib/source";

export const dynamic = "force-static";

export default function sitemap(): MetadataRoute.Sitemap {
  return sitemapPaths({
    stories: allStories,
    boxes: allBoxes,
    docs: docsSource.getPages().map((p) => p.url),
  }).map((path) => ({ url: SITE_URL + path }));
}
