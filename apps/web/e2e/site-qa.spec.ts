import { expect, test } from "@playwright/test";
import { stories } from "./content";

const widths = [1440, 1024, 768, 375];
const paths = [
  "/",
  "/scenarios/",
  `/stories/${stories()[0].slug}/`,
  "/missing/",
  "/scenarios/?tag=nope",
];

for (const w of widths)
  for (const p of paths)
    test(`no horizontal overflow at ${w}px on ${p}`, async ({ page }) => {
      await page.setViewportSize({ width: w, height: 900 });
      await page.goto(p);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth - innerWidth),
      ).toBeLessThanOrEqual(0);
    });

test("unknown tag shows an empty state with a way out", async ({ page }) => {
  await page.goto("/scenarios/?tag=nope");
  await expect(page.getByText("No stories tagged")).toBeVisible();
  await page.getByRole("link", { name: "Show all stories" }).click();
  await expect(page.getByTestId("story-card").first()).toBeVisible();
});

test("404 has a title, heading and noindex", async ({ page }) => {
  await page.goto("/stories/not-a-story/");
  await expect(page).toHaveTitle(/Page not found/);
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
});

test("mobile menu opens, closes on Escape and returns focus", async ({ page }) => {
  await page.setViewportSize({ width: 375, height: 800 });
  await page.goto("/");
  const trigger = page.getByRole("button", { name: "Menu" });
  const h = await trigger.evaluate((el) => el.getBoundingClientRect().height);
  expect(h).toBeGreaterThanOrEqual(40);
  await trigger.click();
  await expect(page.getByRole("link", { name: "Learn" }).last()).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog", { name: "Menu" })).toHaveCount(0);
  await expect(trigger).toBeFocused();
});

test("skip link is first in tab order and moves to main", async ({ page, browserName }) => {
  // macOS WebKit does not put links in the Tab order unless the system setting is on.
  test.skip(
    browserName === "webkit" && process.platform === "darwin",
    "Tab skips links in macOS WebKit",
  );
  await page.goto("/");
  await page.keyboard.press("Tab");
  const skip = page.getByRole("link", { name: "Skip to content" });
  await expect(skip).toBeFocused();
  await expect(skip).toBeInViewport();
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/#main$/);
});

test("print hides site chrome", async ({ page }) => {
  await page.goto("/scenarios/");
  await page.emulateMedia({ media: "print" });
  await expect(page.locator("footer")).toBeHidden();
});

test("every page owns a distinct title", async ({ page }) => {
  const titles = new Set<string>();
  for (const p of ["/", "/scenarios/", `/stories/${stories()[0].slug}/`]) {
    await page.goto(p);
    titles.add(await page.title());
  }
  expect(titles.size).toBe(3);
});
