import { boxes, docs, stories } from "collections/server";
import type * as PageTree from "fumadocs-core/page-tree";
import { loader } from "fumadocs-core/source";
import { boxFolder } from "./content/boxes";
import { compareStories } from "./content/stories";
import { repoFileUrl } from "./site";

export const docsSource = loader({
  baseUrl: "/docs",
  source: docs.toFumadocsSource(),
  url: (slugs) => `/docs/${slugs.map((s) => `${s}/`).join("")}`,
});

export const allStories = [...stories].sort(compareStories);

export const getStory = (slug: string) => allStories.find((s) => s.slug === slug);

export const allBoxes = [...boxes].sort((a, b) => a.title.localeCompare(b.title, "en"));

export const getBox = (kind: string) => allBoxes.find((b) => b.kind === kind);

export function docsTree(): PageTree.Root {
  const tree = docsSource.getPageTree();
  return {
    ...tree,
    children: [
      ...tree.children,
      boxFolder(allBoxes),
      { type: "page", name: "Contributing", url: repoFileUrl("CONTRIBUTING.md"), external: true },
    ],
  };
}
