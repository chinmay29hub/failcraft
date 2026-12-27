import { createSearchAPI } from "fumadocs-core/search/server";
import { allBoxes, allStories, docsSource } from "@/lib/source";

export const dynamic = "force-static";
export const revalidate = false;

export const { staticGET: GET } = createSearchAPI("advanced", {
  indexes: [
    ...docsSource.getPages().map((p) => ({
      id: p.url,
      url: p.url,
      title: p.data.title,
      description: p.data.description,
      structuredData: p.data.structuredData,
    })),
    ...allBoxes.map((b) => ({
      id: `/docs/boxes/${b.kind}/`,
      url: `/docs/boxes/${b.kind}/`,
      title: b.title,
      description: b.summary,
      structuredData: b.structuredData,
    })),
    ...allStories.map((s) => ({
      id: `/stories/${s.slug}/`,
      url: `/stories/${s.slug}/`,
      title: s.title,
      description: s.summary,
      structuredData: s.structuredData,
    })),
  ],
});
