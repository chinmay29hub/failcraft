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
