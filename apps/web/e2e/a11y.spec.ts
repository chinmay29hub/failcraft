import AxeBuilder from "@axe-core/playwright";
import { expect, type Page, test } from "@playwright/test";
import { boxes, sitemapPaths, stories } from "./content";
import { canvasReady, naive, runAndWait } from "./helpers";

test.skip(({ browserName }) => browserName === "firefox", "axe runs on chromium and webkit");

const unlinked = ["/no-such-page/", "/embed/#preset=01-naive-rmw"];
const paths = [...sitemapPaths(), ...unlinked];

test("the accessibility audit covers the sitemap and unlinked pages", () => {
  expect(paths).toHaveLength(sitemapPaths().length + unlinked.length);
  expect(paths).toEqual(expect.arrayContaining(["/sim/flashsale/", "/docs/boxes/", ...unlinked]));
});

for (const path of paths) {
  test(`axe finds no WCAG A/AA violations on ${path}`, async ({ page }) => {
    await page.goto(path);
    await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
    if (path === "/sim/flashsale/") await expectWorkspaceAccessible(page);
    else await expectAccessible(page);
  });
}

async function expectAccessible(page: Page, exclude?: string) {
  const audit = new AxeBuilder({ page }).withTags([
    "wcag2a",
    "wcag2aa",
    "wcag21a",
    "wcag21aa",
    "wcag22aa",
  ]);
  if (exclude) audit.exclude(exclude);
  const { violations } = await audit.analyze();
  expect(violations.map((v) => `${v.id}: ${v.nodes.length}`)).toEqual([]);
}

function expectWorkspaceAccessible(page: Page) {
  return expectAccessible(page, ".react-flow__attribution");
}

for (const when of ["before a run", "after a run"])
  test(`workspace has no WCAG A/AA violations ${when}`, async ({ page }) => {
    await page.goto(naive);
    if (when === "after a run") await runAndWait(page);
    await expectWorkspaceAccessible(page);
    await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
  });

test("Compare has no WCAG A/AA violations", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("button", { name: /^seed / }).click();
  await page.getByLabel("Seed").fill("00000000000000ff");
  await page.getByRole("button", { name: "Apply" }).click();
  await runAndWait(page);
  await page.getByRole("tab", { name: "Compare" }).click();
  await expect(page.getByText(/^Seeds differ/)).toBeVisible();
  await expectWorkspaceAccessible(page);
});

test("Experiments has no WCAG A/AA violations after a sweep", async ({ page }) => {
  await page.goto(naive);
  await page.getByRole("tab", { name: "Experiments" }).click();
  // The tab opens with Parameter 1 already added.
  await page.getByLabel("Parameter 1").selectOption("box:checkout:replicas");
  await page.getByRole("button", { name: "Run sweep" }).click();
  const finished = page.getByRole("status").filter({ hasText: "Sweep finished" });
  await expect(finished).toContainText("Sweep finished: 4 points, 0 failed", { timeout: 60_000 });
  await expectAccessible(page);
  await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
});

test("Report has no WCAG A/AA violations after a run", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Report" }).click();
  await expect(page.getByRole("img", { name: /^Design diagram/ })).toBeVisible();
  await expect(page.locator('article a[href*="/sim/flashsale/#d="]')).toBeVisible();
  await expectAccessible(page);
  await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
});

test("the embed player has no WCAG A/AA violations after its first bucket", async ({ page }) => {
  await page.goto("/embed/#preset=01-naive-rmw");
  await page.getByRole("button", { name: "Run simulation" }).click();
  await expect(page.getByTestId("stat-orders-value")).toHaveText(/^(≈ )?\d/, { timeout: 30_000 });
  await expectAccessible(page);
  await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
});

test("the designs dialog has no WCAG A/AA violations", async ({ page }) => {
  await page.goto(naive);
  await page.locator(".react-flow__pane").click();
  await page.getByLabel("Buyers", { exact: true }).fill("5000");
  await expect(page).toHaveURL(/#design=/);
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("button").click();
  await page.getByRole("menuitem", { name: "Manage designs…" }).click();
  await expect(page.getByRole("dialog")).toBeVisible();
  // The page behind the modal is aria-hidden and dimmed by the overlay: audit the dialog itself.
  await expectAccessible(page, ".react-flow__attribution, [aria-hidden='true']");
});

test("the first Tab reaches the skip link", async ({ page, browserName }) => {
  test.skip(
    browserName === "webkit" && process.platform === "darwin",
    "Tab skips links in macOS WebKit",
  );
  await page.goto("/");
  await page.keyboard.press("Tab");
  await expect(page.getByRole("link", { name: "Skip to content" })).toBeFocused();
});

test.describe("phone width", () => {
  test.use({ viewport: { width: 375, height: 812 } });
  test("the menu works from the keyboard", async ({ page }) => {
    await page.goto("/");
    const menu = page.getByRole("button", { name: "Menu" });
    await menu.focus();
    await page.keyboard.press("Enter");
    await expect(page.getByRole("dialog")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(menu).toBeFocused();
  });
});

test.describe("reflow at 320px", () => {
  test.use({ viewport: { width: 320, height: 640 } });
  for (const path of [
    "/",
    "/scenarios/",
    `/stories/${stories()[0].slug}/`,
    "/docs/",
    `/docs/boxes/${boxes()[0].kind}/`,
  ]) {
    test(`${path} avoids horizontal page scrolling`, async ({ page }) => {
      await page.goto(path, { waitUntil: "networkidle" });
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
        320,
      );
    });
  }
});

test("heading levels never skip on the main pages", async ({ page }) => {
  for (const path of [
    "/",
    "/scenarios/",
    `/stories/${stories()[0].slug}/`,
    "/docs/",
    "/sim/flashsale/",
  ]) {
    await page.goto(path, { waitUntil: "networkidle" });
    const { violations } = await new AxeBuilder({ page })
      .withRules(["heading-order", "page-has-heading-one", "landmark-one-main", "region"])
      .exclude(".react-flow__attribution")
      .analyze();
    expect(
      violations.map((v) => `${path} ${v.id}: ${v.nodes.map((n) => n.target).join(" ")}`),
    ).toEqual([]);
  }
});

for (const tab of ["Runs", "Calibration"])
  test(`${tab} tab has no WCAG A/AA violations`, async ({ page }) => {
    await page.goto(naive);
    await runAndWait(page);
    await page.getByRole("tab", { name: tab }).click();
    await expectAccessible(page, ".react-flow__attribution");
  });

test("the share dialog is accessible, traps focus and returns it on close", async ({ page }) => {
  await page.goto(naive);
  await canvasReady(page);
  const share = page.getByRole("button", { name: "Share", exact: true });
  await share.click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toBeVisible();
  await expectAccessible(page, ".react-flow__attribution, [aria-hidden='true']");
  for (let i = 0; i < 12; i++) {
    await page.keyboard.press("Tab");
    expect(await dialog.evaluate((d) => d.contains(document.activeElement))).toBe(true);
  }
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(share).toBeFocused();
});

test("run status is announced politely", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await expect(page.locator('[role="status"], [aria-live="polite"]').first()).toBeAttached();
});

test.describe("reflow at 320px, audited", () => {
  test.use({ viewport: { width: 320, height: 640 } });
  for (const path of ["/", "/scenarios/", "/docs/", "/sim/flashsale/"])
    test(`axe finds no violations on ${path} at 320px`, async ({ page }) => {
      await page.goto(path, { waitUntil: "networkidle" });
      await expectAccessible(page, ".react-flow__attribution");
    });
});

test("keyboard focus is visible on links and buttons", async ({ page, browserName }) => {
  test.skip(
    browserName === "webkit" && process.platform === "darwin",
    "Tab skips links in macOS WebKit",
  );
  await page.goto("/");
  for (let i = 0; i < 6; i++) {
    await page.keyboard.press("Tab");
    const ring = await page.evaluate(() => {
      const s = getComputedStyle(document.activeElement as Element);
      return s.outlineStyle !== "none" || s.boxShadow !== "none";
    });
    expect(ring).toBe(true);
  }
});
