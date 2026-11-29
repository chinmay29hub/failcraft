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
  const cta = main.getByRole("link", { name: "Browse scenarios" });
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
