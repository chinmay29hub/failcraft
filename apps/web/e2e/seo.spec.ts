import { type APIRequestContext, expect, test } from "@playwright/test";
import { parse } from "parse5";
import { SITE_URL } from "../lib/site";
import { boxes, sitemapPaths, stories } from "./content";

const s = stories()[0];
const b = boxes()[0];
const cases: [string, RegExp, string][] = [
  ["/", /^Failcraft: break systems on purpose$/, "/og.png"],
  ["/scenarios/", /^Scenario library · Failcraft$/, "/og/scenarios/og.png"],
  [`/stories/${s.slug}/`, /· Failcraft$/, `/stories/${s.slug}/og.png`],
  ["/sim/flashsale/", /^FlashSale workspace · Failcraft$/, "/og.png"],
  ["/docs/concepts/", /^Concepts · Failcraft$/, "/og/docs/concepts/og.png"],
  [`/docs/boxes/${b.kind}/`, /· Failcraft$/, `/og/boxes/${b.kind}/og.png`],
  ["/docs/boxes/", /^Box reference · Failcraft$/, "/og/boxes/og.png"],
];

for (const [path, title, image] of cases) {
  test(`metadata on ${path}`, async ({ page }) => {
    await page.goto(path);
    await expect(page).toHaveTitle(title);
    await expect(page.locator('meta[name="description"]')).toHaveAttribute("content", /\S/);
    await expect(page.locator('link[rel="canonical"]')).toHaveAttribute(
      "href",
      `${SITE_URL}${path}`,
    );
    await expect(page.locator('meta[property="og:image"]').first()).toHaveAttribute(
      "content",
      `${SITE_URL}${image}`,
    );
  });
}

test("static SEO files are served", async ({ request }) => {
  const sitemap = await (await request.get("/sitemap.xml")).text();
  const locs = [...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)].map((m) => m[1]);
  expect(locs).toContain(`${SITE_URL}/stories/${s.slug}/`);
  expect(locs).toContain(`${SITE_URL}/docs/`);
  expect(locs).toContain(`${SITE_URL}/docs/concepts/`);
  expect(locs.filter((l) => !l.endsWith("/"))).toEqual([]);
  expect(await (await request.get("/robots.txt")).text()).toContain(
    `Sitemap: ${SITE_URL}/sitemap.xml`,
  );
  for (const png of [
    "/og.png",
    `/stories/${s.slug}/og.png`,
    "/og/docs/concepts/og.png",
    "/og/boxes/og.png",
    `/og/boxes/${b.kind}/og.png`,
    "/og/scenarios/og.png",
  ]) {
    const res = await request.get(png);
    expect(res.status()).toBe(200);
    expect(res.headers()["content-type"]).toContain("image/png");
  }
  expect((await request.get("/icon.svg")).ok()).toBe(true);
});

test("the 404 page is not indexed", async ({ page }) => {
  await page.goto("/no-such-page/");
  // Next emits its own noindex and the not-found metadata's: two identical tags.
  await expect(page.locator('meta[name="robots"]').first()).toHaveAttribute("content", /noindex/);
});

test("the embed player is not indexed", async ({ page, request }) => {
  await page.goto("/embed/");
  await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /noindex/);
  const sitemap = await request.get("/sitemap.xml");
  expect(sitemap.ok()).toBe(true);
  expect(await sitemap.text()).not.toContain("/embed/");
});

test("the dev lab pages are not indexed", async ({ page }) => {
  for (const [path, title] of [
    ["/lab/toy/", "Toy lab · Failcraft"],
    ["/lab/run/", "Run a request · Failcraft"],
    ["/lab/real/", "Real mode · Failcraft"],
  ]) {
    await page.goto(path);
    await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /noindex/);
    await expect(page).toHaveTitle(title);
  }
});

async function staticMetadata(request: APIRequestContext, path: string) {
  const res = await request.get(path, { maxRedirects: 0 });
  const doc = parse(await res.text());
  const html = doc.childNodes.find((node) => "tagName" in node && node.tagName === "html");
  const head =
    html && "childNodes" in html
      ? html.childNodes.find((node) => "tagName" in node && node.tagName === "head")
      : undefined;
  const tags = head && "childNodes" in head ? head.childNodes : [];
  const attr = (matcher: string, value: string, name: string) => {
    for (const tag of tags) {
      if ("attrs" in tag && tag.attrs.some((a) => a.name === matcher && a.value === value)) {
        return tag.attrs.find((a) => a.name === name)?.value;
      }
    }
  };
  const titles = tags.flatMap((node) =>
    "tagName" in node && node.tagName === "title"
      ? [
          node.childNodes
            .flatMap((child) => ("value" in child ? [child.value] : []))
            .join("")
            .trim(),
        ]
      : [],
  );
  return {
    status: res.status(),
    titles,
    canonical: attr("rel", "canonical", "href"),
    robots: attr("name", "robots", "content"),
    description: attr("name", "description", "content") ?? "",
    ogTitle: attr("property", "og:title", "content"),
    ogImage: attr("property", "og:image", "content"),
  };
}

test.describe("sitemap metadata", () => {
  test.skip(({ browserName }) => browserName !== "chromium", "static HTML is checked once");

  test("every sitemap page is indexable and canonical", async ({ request }) => {
    const problems: string[] = [];
    for (const path of sitemapPaths()) {
      const meta = await staticMetadata(request, path);
      const length = Array.from(meta.description).length;
      if (meta.status !== 200) problems.push(`${path} HTTP ${meta.status}`);
      if (meta.titles.length !== 1 || !meta.titles[0]) problems.push(`${path} needs one title`);
      if (Array.from(meta.titles[0] ?? "").length > 60) problems.push(`${path} title over 60`);
      if (meta.canonical !== `${SITE_URL}${path}`)
        problems.push(`${path} canonical ${meta.canonical}`);
      if (/noindex/i.test(meta.robots ?? "")) problems.push(`${path} is noindex`);
      if (length < 120 || length > 160) problems.push(`${path} description length ${length}`);
      if (meta.description.endsWith("…")) problems.push(`${path} description is cut off`);
      if (!meta.ogTitle || !meta.ogImage)
        problems.push(`${path} missing Open Graph title or image`);
    }
    expect(problems).toEqual([]);
  });

  test("titles and descriptions are unique across the sitemap", async ({ request }) => {
    const titles = new Map<string, string[]>();
    const descriptions = new Map<string, string[]>();
    for (const path of sitemapPaths()) {
      const meta = await staticMetadata(request, path);
      for (const [groups, text] of [
        [titles, meta.titles[0] ?? ""],
        [descriptions, meta.description],
      ] as const) {
        const paths = groups.get(text) ?? [];
        paths.push(path);
        groups.set(text, paths);
      }
    }
    const problems = [
      ...[...titles.values()]
        .filter((paths) => paths.length > 1)
        .map((paths) => `title ${paths.join(", ")}`),
      ...[...descriptions.values()]
        .filter((paths) => paths.length > 1)
        .map((paths) => `description ${paths.join(", ")}`),
    ];
    expect(problems).toEqual([]);
  });

  test("the embed and error pages stay out of the index", async ({ request }) => {
    const paths = sitemapPaths();
    for (const path of ["/embed/", "/no-such-page/"]) {
      expect(paths).not.toContain(path);
      expect((await staticMetadata(request, path)).robots).toMatch(/noindex/i);
    }
  });
});

test("structured data is valid JSON-LD on each page class", async ({ page }) => {
  const types = async (path: string) => {
    await page.goto(path);
    const blocks = await page.locator('script[type="application/ld+json"]').allTextContents();
    return blocks
      .map((b) => JSON.parse(b))
      .flatMap((d) => (Array.isArray(d) ? d : [d]))
      .flatMap((d) => (d["@graph"] ?? [d]).map((n: { "@type": string }) => n["@type"]));
  };
  expect(await types("/")).toEqual(["Organization", "WebSite", "SoftwareApplication"]);
  expect(await types(`/stories/${s.slug}/`)).toEqual(["Article", "BreadcrumbList"]);
  expect(await types(`/docs/boxes/${b.kind}/`)).toEqual(["TechArticle", "BreadcrumbList"]);
  expect(await types("/docs/concepts/")).toEqual(["TechArticle", "BreadcrumbList"]);
  expect(await types("/scenarios/")).toEqual(["BreadcrumbList"]);
});

test("manifest, icons, llms.txt and sitemap lastmod are served", async ({ request }) => {
  const manifest = await (await request.get("/manifest.webmanifest")).json();
  expect(manifest.icons.map((i: { sizes: string }) => i.sizes)).toContain("512x512");
  for (const png of ["/icon-192.png", "/icon-512.png", "/apple-touch-icon.png"]) {
    const res = await request.get(png);
    expect(res.headers()["content-type"]).toContain("image/png");
  }
  const llms = await (await request.get("/llms.txt")).text();
  expect(llms).toContain(`${SITE_URL}/stories/${s.slug}/`);
  expect(llms).toContain(`${SITE_URL}/docs/concepts/`);
  const full = await (await request.get("/llms-full.txt")).text();
  expect(full).toContain(`URL: ${SITE_URL}/stories/${s.slug}/`);
  expect(full).not.toContain("sources:");
  const sitemap = await (await request.get("/sitemap.xml")).text();
  expect(sitemap.match(/<lastmod>/g)?.length).toBe(sitemap.match(/<loc>/g)?.length);
});
