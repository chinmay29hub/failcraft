import { describe, expect, it } from "vitest";
import { boxFolder, groupBoxes } from "@/lib/content/boxes";

const boxes = [
  { kind: "postgres", title: "Postgres", category: "data" as const },
  { kind: "mysql", title: "MySQL", category: "data" as const },
  { kind: "cdn", title: "CDN", category: "edge" as const },
  { kind: "buyers", title: "Buyers", category: "traffic" as const },
];

describe("groupBoxes", () => {
  it("follows category order and leaves empty groups out", () => {
    expect(groupBoxes(boxes).map((g) => g.label)).toEqual(["Traffic", "Edge", "Data"]);
  });

  it("sorts boxes within a group by title", () => {
    const data = groupBoxes(boxes).find((g) => g.category === "data");
    expect(data?.boxes.map((b) => b.title)).toEqual(["MySQL", "Postgres"]);
  });
});

describe("boxFolder", () => {
  const folder = boxFolder(boxes);

  it("indexes at the overview page", () => {
    expect(folder.name).toBe("Box reference");
    expect(folder.index?.url).toBe("/docs/boxes/");
  });

  it("holds one folder per group with a page per box", () => {
    expect(folder.children.map((c) => c.type === "folder" && c.name)).toEqual([
      "Traffic",
      "Edge",
      "Data",
    ]);
    const urls = folder.children.flatMap((c) =>
      c.type === "folder" ? c.children.map((p) => (p.type === "page" ? p.url : "")) : [],
    );
    expect(urls).toHaveLength(4);
    for (const u of urls) expect(u).toMatch(/^\/docs\/boxes\/[a-z0-9_-]+\/$/);
  });
});
