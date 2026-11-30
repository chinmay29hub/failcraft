import { expect, test } from "@playwright/test";
import { naive, runAndWait } from "./helpers";

test("workspace matches the approved look", async ({ page, browserName }) => {
  test.skip(!process.env.FAILCRAFT_VISUAL || browserName !== "chromium", "run with make visual");
  await page.setViewportSize({ width: 1440, height: 1900 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(naive);
  await runAndWait(page);
  await page
    .getByRole("button", { name: /Oversold violation at/ })
    .first()
    .click();
  await expect(page).toHaveScreenshot("workspace-naive.png", {
    fullPage: true,
    maxDiffPixelRatio: 0.01,
    animations: "disabled",
  });
});
