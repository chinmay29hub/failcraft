import { describe, expect, it } from "vitest";
import { breadcrumbLd, pageMetadata, seoTitle, sitemapPaths } from "../lib/seo";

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

describe("seoTitle and description padding", () => {
  it("drops the subtitle and keeps long titles under the limit", () => {
    expect(seoTitle("Shopify and Kylie Cosmetics, 2016: throttling checkout")).toBe(
      "Shopify and Kylie Cosmetics, 2016",
    );
    expect(Array.from(seoTitle("word ".repeat(30))).length).toBeLessThanOrEqual(48);
  });

  it("keeps a short subtitle-bearing title whole instead of a stub", () => {
    expect(seoTitle("Zalando: liveness probes are dangerous")).toBe(
      "Zalando: liveness probes are dangerous",
    );
    expect(
      seoTitle("Zalando: a very long subtitle that cannot possibly fit in the budget"),
    ).toMatch(/^Zalando: .*…$/);
  });

  it("never cuts the padding sentence", () => {
    const d = pageMetadata({ title: "T", description: "A".repeat(100), path: "/" }).description;
    expect(d).toMatch(/\.$/);
    expect(d).not.toContain("…");
  });

  it("pads short descriptions into the 120-160 range", () => {
    const n = Array.from(
      pageMetadata({
        title: "T",
        description: "A short summary of a box in the library.",
        path: "/",
      }).description ?? "",
    ).length;
    expect(n).toBeGreaterThanOrEqual(120);
    expect(n).toBeLessThanOrEqual(160);
  });
});

describe("breadcrumbLd", () => {
  it("numbers items and uses absolute URLs", () => {
    const ld = breadcrumbLd([
      { name: "Failcraft", path: "/" },
      { name: "Docs", path: "/docs/" },
    ]);
    expect(ld.itemListElement.map((i) => i.position)).toEqual([1, 2]);
    expect(ld.itemListElement[1]?.item).toBe("https://failcraft.vercel.app/docs/");
  });
});
