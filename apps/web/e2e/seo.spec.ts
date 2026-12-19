import { expect, test } from "@playwright/test";
import { SITE_URL } from "../lib/site";
import { boxes, stories } from "./content";

const s = stories()[0];
const b = boxes()[0];
const cases: [string, RegExp, string][] = [
  ["/", /^Failcraft: break systems on purpose$/, "/og.png"],
  ["/scenarios/", /^Scenario library · Failcraft$/, "/og.png"],
  [`/stories/${s.slug}/`, /· Failcraft$/, `/stories/${s.slug}/og.png`],
  ["/sim/flashsale/", /^FlashSale workspace · Failcraft$/, "/og.png"],
  ["/docs/concepts/", /^Concepts · Failcraft$/, "/og.png"],
  [`/docs/boxes/${b.kind}/`, /· Failcraft$/, "/og.png"],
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
  for (const png of ["/og.png", `/stories/${s.slug}/og.png`]) {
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
  for (const path of ["/lab/toy/", "/lab/run/"]) {
    await page.goto(path);
    await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /noindex/);
  }
});
