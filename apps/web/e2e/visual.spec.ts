import { expect, test } from "@playwright/test";
import { boxes, stories } from "./content";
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
  // The click scrolls the page; a sticky top bar would otherwise be captured mid-page.
  await page.evaluate(() => window.scrollTo(0, 0));
  await expect(page).toHaveScreenshot("workspace-naive.png", {
    fullPage: true,
    maxDiffPixelRatio: 0.01,
    animations: "disabled",
  });
});

const sitePages = {
  home: "/",
  scenarios: "/scenarios/",
  story: `/stories/${stories()[0].slug}/`,
  docs: "/docs/",
  box: `/docs/boxes/${boxes()[0].kind}/`,
};

for (const [name, path] of Object.entries(sitePages)) {
  for (const viewport of [
    { width: 1280, height: 800 },
    { width: 375, height: 812 },
  ]) {
    test(`${name} visual baseline at ${viewport.width}px`, async ({ page, browserName }) => {
      test.skip(
        !process.env.FAILCRAFT_VISUAL || browserName !== "chromium",
        "run with make visual",
      );
      await page.setViewportSize(viewport);
      await page.emulateMedia({ reducedMotion: "reduce" });
      await page.goto(path, { waitUntil: "networkidle" });
      await expect(page).toHaveScreenshot(`${name}-${viewport.width}.png`, {
        fullPage: true,
        maxDiffPixelRatio: 0.01,
        animations: "disabled",
      });
    });
  }
}
