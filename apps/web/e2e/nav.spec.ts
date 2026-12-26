import { expect, test } from "@playwright/test";
import { REPO_URL } from "../lib/site";
import { boxes, stories } from "./content";

test("top bar links reach real pages", async ({ page }) => {
  for (const [name, h1] of [
    ["Run a scenario", "Scenario library"],
    ["Learn", "Failcraft docs"],
  ]) {
    await page.goto("/");
    await page.getByRole("navigation", { name: "Primary" }).getByRole("link", { name }).click();
    await expect(page.getByRole("heading", { level: 1, name: h1 })).toBeVisible();
  }
  const nav = page.getByRole("navigation", { name: "Primary" });
  await expect(nav.getByRole("link", { name: "GitHub" })).toHaveAttribute("href", REPO_URL);
  await expect(nav.getByRole("link", { name: "Changelog" })).toHaveAttribute(
    "href",
    `${REPO_URL}/releases`,
  );
  await page.getByRole("banner").getByRole("link", { name: "Run locally" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Run locally" })).toBeVisible();
});

test("the current section is marked", async ({ page }) => {
  await page.goto(`/stories/${stories()[0].slug}/`);
  await expect(
    page.getByRole("navigation", { name: "Primary" }).getByRole("link", { name: "Run a scenario" }),
  ).toHaveAttribute("aria-current", "page");
});

test("unknown paths get the 404 page", async ({ page }) => {
  const res = await page.goto("/no-such-page/");
  expect(res?.status()).toBe(404);
  await expect(page.getByRole("heading", { level: 1, name: "Page not found" })).toBeVisible();
});

test.describe("phone width", () => {
  test.use({ viewport: { width: 375, height: 812 } });
  test("the menu holds the links and closes after navigating", async ({ page }) => {
    await page.goto("/");
    await expect(page.getByRole("navigation", { name: "Primary" })).toBeHidden();
    await page.getByRole("button", { name: "Menu" }).click();
    await page.getByRole("dialog").getByRole("link", { name: "Learn" }).click();
    await expect(page).toHaveURL(/\/docs\/$/);
    await expect(page.getByRole("dialog")).toHaveCount(0);
  });
  for (const path of [
    "/",
    "/scenarios/",
    `/stories/${stories()[0].slug}/`,
    "/docs/concepts/",
    `/docs/boxes/${boxes()[0].kind}/`,
  ]) {
    test(`no horizontal scroll on ${path}`, async ({ page }) => {
      await page.goto(path);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(
        375,
      );
    });
  }
});
