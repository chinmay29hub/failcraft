import { expect, test } from "@playwright/test";

test.skip(({ browserName }) => browserName !== "chromium", "layout-shift is Chromium-only");

const SIZES = { desktop: { width: 1440, height: 900 }, mobile: { width: 375, height: 812 } };

for (const [name, size] of Object.entries(SIZES)) {
  for (const dismissed of [false, true]) {
    test(`flashsale CLS < 0.02 (${name}, guide ${dismissed ? "dismissed" : "shown"})`, async ({
      page,
    }) => {
      await page.setViewportSize(size);
      if (dismissed)
        await page.addInitScript(() => localStorage.setItem("failcraft:guide-dismissed", "1"));
      await page.addInitScript(() => {
        (window as unknown as { __cls: number }).__cls = 0;
        new PerformanceObserver((list) => {
          for (const e of list.getEntries() as unknown as {
            value: number;
            hadRecentInput: boolean;
          }[])
            if (!e.hadRecentInput) (window as unknown as { __cls: number }).__cls += e.value;
        }).observe({ type: "layout-shift", buffered: true });
      });
      await page.goto("/sim/flashsale/");
      await expect(page.getByRole("button", { name: "Run" }).first()).toBeVisible();
      await page.waitForTimeout(2500);
      const cls = await page.evaluate(() => (window as unknown as { __cls: number }).__cls);
      expect(cls).toBeLessThan(0.02);
    });
  }
}

// A 1-connection pool per replica and a slow store (50 ms statements) make checkouts queue, so p99 and
// pool wait both pass their targets mid-run, while the page is settling.
test("the p99 and pool-wait warnings explain themselves without shifting the layout", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem("failcraft:guide-dismissed", "1");
    const w = window as unknown as { __cls: number };
    w.__cls = 0;
    new PerformanceObserver((list) => {
      for (const e of list.getEntries() as unknown as { value: number; hadRecentInput: boolean }[])
        if (!e.hadRecentInput) w.__cls += e.value;
    }).observe({ type: "layout-shift", buffered: true });
  });
  await page.goto("/sim/flashsale/#preset=04-conditional-update");
  await page.locator(".react-flow__node").filter({ hasText: "Checkout" }).first().click();
  await page.getByLabel("DB pool per replica").fill("1");
  await page.locator(".react-flow__node").filter({ hasText: "Postgres" }).first().click();
  await page
    .getByRole("complementary", { name: "Inspector" })
    .getByLabel("Mean")
    .first()
    .fill("50");
  await page.getByRole("button", { name: "Run", exact: true }).first().click();
  await expect(page.getByTestId("stat-pool_wait")).toContainText("warning", { timeout: 30_000 });
  await expect(page.getByTestId("stat-p99")).toContainText("warning");
  await expect(page.getByTestId("stat-p99-why")).toContainText("slowest 1% of buyers");
  await expect(page.getByTestId("stat-pool_wait-why")).toContainText("pool is likely too small");
  await page.waitForTimeout(1000);
  expect(await page.evaluate(() => (window as unknown as { __cls: number }).__cls)).toBeLessThan(
    0.02,
  );
});
