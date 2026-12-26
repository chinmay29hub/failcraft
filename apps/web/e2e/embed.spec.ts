import { expect, test } from "@playwright/test";
import { SITE_URL } from "../lib/site";
import { canvasReady, naive, notice } from "./helpers";

test("the embed plays a preset with key metrics and no site chrome", async ({ page }) => {
  await page.goto("/embed/#preset=01-naive-rmw");
  await expect(page.locator("[data-site-chrome]").first()).toBeHidden();
  await expect(page.getByTestId("stat-orders-value")).not.toHaveText("—", { timeout: 30_000 });
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByRole("button", { name: "Play" })).toBeVisible();
});

test("the embed respects reduced motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/embed/#preset=01-naive-rmw");
  await expect(page.getByText("10.000s / 10.000s")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByTestId("stat-oversold-value")).toHaveText(/^[1-9]/);
  await expect(page.getByRole("button", { name: "Play" })).toBeVisible();
});

test("the embed works inside an iframe on another origin", async ({ page, baseURL }) => {
  await page.setContent(
    `<iframe title="player" width="640" height="460" src="${baseURL}/embed/?preset=01-naive-rmw"></iframe>`,
  );
  await expect(page.frameLocator("iframe").getByTestId("stat-orders-value")).not.toHaveText("—", {
    timeout: 30_000,
  });
});

test("unsupported embed fragments show a message and the default preset", async ({ page }) => {
  await page.goto("/embed/#run=abc");
  await expect(notice(page)).toHaveText("Embeds open presets and share links only.");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
});

test("the share dialog's snippet opens the same design", async ({ page, baseURL }) => {
  await page.goto(naive);
  await canvasReady(page);
  const name = await page.getByRole("heading", { level: 1 }).textContent();
  await page.getByRole("button", { name: "Share" }).click();
  const code = await page.getByLabel("Embed").inputValue();
  const src = code.match(/src="([^"]+)"/)?.[1];
  expect(src).toMatch(`${SITE_URL}/embed/#d=`);
  await page.goto("about:blank");
  await page.goto((src ?? "").replace(SITE_URL, baseURL ?? ""));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(name ?? "");
});

test("a damaged share link and an unknown preset show an error, not a blank player", async ({
  page,
}) => {
  for (const hash of ["#d=garbage", "#preset=no-such-preset"]) {
    await page.goto(`/embed/${hash}`);
    await expect(notice(page)).toBeVisible();
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  }
});

test("a missing fragment opens the default preset without an error", async ({ page }) => {
  await page.goto("/embed/");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
  await expect(notice(page)).toHaveCount(0);
});
