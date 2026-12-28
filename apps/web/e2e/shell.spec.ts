import { expect, test } from "@playwright/test";
import { stories } from "./content";

test("landing renders the design system", async ({ page }) => {
  await page.goto("/");
  const main = page.getByRole("main");
  await expect(
    page.getByRole("heading", { level: 1, name: "Break systems on purpose." }),
  ).toBeVisible();
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe(
    "rgb(0, 0, 0)",
  );
  expect(await page.evaluate(() => getComputedStyle(document.body).fontFamily)).toContain("Geist");
  const cta = main.getByRole("link", { name: "Try the flash sale" });
  expect(await cta.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe(
    "rgb(34, 211, 238)",
  );
  for (const step of ["Simulate", "Break", "Prove"])
    await expect(main.getByRole("heading", { level: 3, name: step })).toBeVisible();
  const eligible = stories().filter((s) => s.verified && s.presets.length > 0).length;
  await expect(main.getByTestId("story-card")).toHaveCount(Math.min(3, eligible));
  await expect(main.getByRole("link", { name: "Run locally" })).toHaveAttribute(
    "href",
    "/docs/run-locally/",
  );
});

test("footer is pinned to the viewport bottom on a short page", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 1000 });
  await page.goto("/missing-page/");
  const footer = page.locator("footer");
  await expect(footer).toBeVisible();
  const bottom = await footer.evaluate((el) => el.getBoundingClientRect().bottom);
  expect(Math.round(bottom)).toBeGreaterThanOrEqual(1000);
  expect(await footer.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe(
    "rgba(0, 0, 0, 0)",
  );
});
