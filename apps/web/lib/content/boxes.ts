import type * as PageTree from "fumadocs-core/page-tree";
import { BOX_CATEGORIES, type BoxCategory, type BoxFrontmatter } from "./schema";

export const CATEGORY_LABELS: Record<BoxCategory, string> = {
  traffic: "Traffic",
  edge: "Edge",
  kubernetes: "Kubernetes",
  services: "Services",
  data: "Data",
};

/** Groups follow `BOX_CATEGORIES`, boxes are sorted by title, empty groups are left out. */
export function groupBoxes<T extends Pick<BoxFrontmatter, "category" | "title">>(
  boxes: T[],
): { category: BoxCategory; label: string; boxes: T[] }[] {
  return BOX_CATEGORIES.map((category) => ({
    category,
    label: CATEGORY_LABELS[category],
    boxes: boxes
      .filter((b) => b.category === category)
      .sort((a, b) => a.title.localeCompare(b.title, "en")),
  })).filter((g) => g.boxes.length > 0);
}

export function boxFolder(
  boxes: Pick<BoxFrontmatter, "kind" | "title" | "category">[],
): PageTree.Folder {
  return {
    type: "folder",
    name: "Box reference",
    index: { type: "page", name: "Overview", url: "/docs/boxes/" },
    children: groupBoxes(boxes).map((g) => ({
      type: "folder",
      name: g.label,
      children: g.boxes.map((b) => ({
        type: "page",
        name: b.title,
        url: `/docs/boxes/${b.kind}/`,
      })),
    })),
  };
}
