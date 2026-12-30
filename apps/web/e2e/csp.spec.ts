import { readdir, readFile } from "node:fs/promises";
import { join } from "node:path";
import { expect, type Page, test } from "@playwright/test";
import { boxes, stories } from "./content";
import { naive, runAndWait } from "./helpers";

declare global {
  interface Window {
    cspViolations: string[];
  }
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    window.cspViolations = [];
    window.addEventListener("securitypolicyviolation", (event) => {
      window.cspViolations.push(`${event.violatedDirective} ${event.blockedURI}`);
    });
  });
});

async function expectPolicy(page: Page) {
  await expect(page.locator('meta[http-equiv="Content-Security-Policy"]')).toHaveCount(1);
  expect(await page.evaluate(() => window.cspViolations)).toEqual([]);
}

for (const path of [
  "/",
  "/scenarios/",
  `/stories/${stories()[0].slug}/`,
  `/docs/boxes/${boxes()[0].kind}/`,
  "/no-such-page/",
  "/embed/#preset=01-naive-rmw",
]) {
  test(`no CSP violations on ${path}`, async ({ page }) => {
    await page.goto(path, { waitUntil: "networkidle" });
    await expectPolicy(page);
  });
}

test("static docs search works under CSP", async ({ page }) => {
  const b = boxes()[0];
  await page.goto("/docs/", { waitUntil: "networkidle" });
  await page.keyboard.press("ControlOrMeta+k");
  const search = page.getByRole("dialog");
  await search.locator("input").fill(b.title);
  await expect(search.getByText(b.title, { exact: true }).first()).toBeVisible();
  await expectPolicy(page);
});

test("a full workspace run works under CSP", async ({ page }) => {
  await page.goto(naive, { waitUntil: "networkidle" });
  await runAndWait(page);
  await expectPolicy(page);
});

test("the deployed policy blocks a runtime inline script", async ({ page }) => {
  await page.goto("/", { waitUntil: "networkidle" });
  await page.evaluate(() => {
    const script = document.createElement("script");
    script.textContent = 'document.documentElement.dataset.cspProbe = "ran"';
    document.head.append(script);
  });
  await expect
    .poll(() =>
      page.evaluate(() =>
        window.cspViolations.some((item) => /^script-src(?:-elem)? inline$/.test(item)),
      ),
    )
    .toBe(true);
  expect(await page.locator("html").getAttribute("data-csp-probe")).toBeNull();
});

test("every exported page carries one CSP", async ({ browserName }) => {
  test.skip(browserName !== "chromium", "the export is shared");
  const files = await readdir("out", { recursive: true, withFileTypes: true });
  const pages = files.filter((file) => file.isFile() && file.name.endsWith(".html"));
  expect(pages.length).toBeGreaterThan(0);
  for (const page of pages) {
    const path = join(page.parentPath, page.name);
    const html = await readFile(path, "utf8");
    if (!html.includes("<html")) {
      continue; // a plain-text Search Console verification file, not a page
    }
    expect(html, path).toMatch(/<head[^>]*><meta http-equiv="Content-Security-Policy"/);
    expect(html.match(/<meta http-equiv="Content-Security-Policy"/g), path).toHaveLength(1);
  }
});
