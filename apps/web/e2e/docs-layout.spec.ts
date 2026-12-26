import { expect, test } from "@playwright/test";
import { boxes } from "./content";

test.skip(({ browserName }) => browserName !== "chromium", "layout is checked once");

const PAGES = [
  "/docs/",
  "/docs/concepts/",
  "/docs/flow-engine/",
  "/docs/run-locally/",
  "/docs/real-catalogue/",
  "/docs/boxes/",
  ...boxes().map((b) => `/docs/boxes/${b.kind}/`),
  "/embed/#preset=01-naive-rmw",
  "/embed/#d=garbage",
  "/embed/",
  "/lab/real/",
  "/lab/run/",
  "/lab/toy/",
];

for (const width of [1440, 1024, 768, 375]) {
  test(`no page scrolls sideways at ${width}px`, async ({ page }) => {
    await page.setViewportSize({ width, height: 800 });
    const bad: string[] = [];
    for (const path of PAGES) {
      await page.goto(path); // "load" waits for CSS and images; fonts are the only late layout input
      await page.evaluate(() => document.fonts.ready);
      const over = await page.evaluate(() => {
        const de = document.documentElement;
        const wide = [...document.querySelectorAll<HTMLElement>("main *")]
          .filter((el) => el.getBoundingClientRect().right > de.clientWidth + 1)
          .filter(
            (el) => !el.closest("pre, table, [class*=overflow], [data-radix-scroll-area-viewport]"),
          )
          .slice(0, 3)
          .map((el) => `${el.tagName}.${String(el.className).slice(0, 40)}`);
        return { sw: de.scrollWidth - de.clientWidth, wide };
      });
      if (over.sw > 0 || over.wide.length) bad.push(`${path} sw=${over.sw} ${over.wide.join(",")}`);
    }
    expect(bad).toEqual([]);
  });
}

test("every in-page anchor on docs pages has a target", async ({ page }) => {
  const bad: string[] = [];
  for (const path of PAGES.filter((p) => p.startsWith("/docs/"))) {
    await page.goto(path);
    const missing = await page.evaluate(() =>
      [...document.querySelectorAll<HTMLAnchorElement>('a[href*="#"]')]
        .filter((a) => a.origin === location.origin)
        .filter((a) => {
          const id = decodeURIComponent(a.hash.slice(1));
          return id && !document.getElementById(id) && a.pathname === location.pathname;
        })
        .map((a) => a.getAttribute("href")),
    );
    bad.push(...missing.map((m) => `${path} ${m}`));
  }
  expect(bad).toEqual([]);
});
