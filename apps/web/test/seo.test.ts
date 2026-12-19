import { describe, expect, it } from "vitest";
import { pageMetadata, sitemapPaths } from "../lib/seo";

describe("pageMetadata", () => {
  it("sets canonical and default image", () => {
    const m = pageMetadata({ title: "Concepts", description: "D", path: "/docs/concepts/" });
    expect(m.alternates?.canonical).toBe("/docs/concepts/");
    expect(m.openGraph?.images).toEqual([
      { url: "/og.png", width: 1200, height: 630, alt: "Concepts" },
    ]);
    expect(m.twitter?.images).toEqual(["/og.png"]);
  });

  it("uses an explicit image", () => {
    const m = pageMetadata({
      title: "T",
      description: "D",
      path: "/stories/x/",
      image: "/stories/x/og.png",
    });
    expect(m.twitter?.images).toEqual(["/stories/x/og.png"]);
  });

  it("trims long summaries at a word boundary in every metadata field", () => {
    const prefix = "inventory ".repeat(15).trimEnd();
    const m = pageMetadata({
      title: "T",
      description: `${prefix} synchronization details`,
      path: "/",
    });
    expect(m.description).toBe(`${prefix}…`);
    expect(m.openGraph?.description).toBe(m.description);
    expect(m.twitter?.description).toBe(m.description);
  });
});

describe("sitemapPaths", () => {
  it("lists every public page, deduplicated and sorted", () => {
    const paths = sitemapPaths({
      stories: [{ slug: "b" }, { slug: "a" }],
      boxes: [{ kind: "postgres" }],
      docs: ["/docs/", "/docs/concepts", "/docs"],
    });
    expect(paths).toEqual([
      "/",
      "/docs/",
      "/docs/boxes/",
      "/docs/boxes/postgres/",
      "/docs/concepts/",
      "/scenarios/",
      "/sim/flashsale/",
      "/stories/a/",
      "/stories/b/",
    ]);
  });
});
