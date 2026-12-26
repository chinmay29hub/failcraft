import { expect, type Page } from "@playwright/test";

export const naive = "/sim/flashsale/#preset=01-naive-rmw";

/** The "Oversold" check row; the 100 timeline markers also say "Oversold violation at …". */
export const oversold = (page: Page) =>
  page.getByRole("button", { name: /^(?!.*violation at).*Oversold/ });

/** The workspace's own notice banner (Next's route announcer is also `role="alert"`). */
export const notice = (page: Page) => page.locator('[role="alert"]:not(#__next-route-announcer__)');

/** The canvas loads lazily; keyboard shortcuts and clicks need it hydrated. */
export const canvasReady = (page: Page) =>
  expect(page.locator(".react-flow__node").first()).toBeVisible();

export const runAndWait = async (page: Page) => {
  await page.getByRole("button", { name: "Run", exact: true }).first().click();
  await expect(oversold(page)).toContainText(/FAIL|PASS/, { timeout: 30_000 });
};
