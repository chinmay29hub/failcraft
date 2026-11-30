import { readFileSync } from "node:fs";
import { expect, test } from "@playwright/test";
import { naive, runAndWait } from "./helpers";

test("the report downloads Markdown that matches the run", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Report" }).click();
  const [download] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: "Download Markdown" }).click(),
  ]);
  expect(download.suggestedFilename()).toBe("failcraft-report-naive-checkout-000000000000002a.md");
  const md = readFileSync(await download.path(), "utf8");
  for (const s of [
    "# naive-checkout · run report",
    "Exact (modelled)",
    "```mermaid",
    "| Oversold | FAIL |",
    "### Why it oversold",
    "Alibaba Double 11, 2012",
    "/sim/flashsale/#d=",
  ])
    expect(md).toContain(s);
});

test("print styles hide the site chrome and keep the report", async ({ page, browserName }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Report" }).click();
  await expect(page.getByRole("img", { name: /^Design diagram/ })).toBeVisible();
  await page.emulateMedia({ media: "print" });
  await expect(page.locator("header[data-site-chrome]")).toBeHidden();
  await expect(page.getByRole("navigation", { name: "Breadcrumb" })).toBeHidden(); // P10-13
  await expect(page.getByRole("tablist")).toBeHidden();
  await expect(page.getByRole("button", { name: "Download Markdown" })).toBeHidden();
  await expect(page.getByRole("img", { name: /^Design diagram/ })).toBeVisible();
  if (browserName === "chromium") {
    const pdf = await page.pdf({ format: "A4" });
    expect(pdf.subarray(0, 4).toString()).toBe("%PDF");
    expect(pdf.length).toBeGreaterThan(20_000);
  }
});
