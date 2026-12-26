import { readFileSync } from "node:fs";
import { expect, type Page, test } from "@playwright/test";
import { naive, oversold, runAndWait } from "./helpers";

const finished = (page: Page) => page.getByRole("status").filter({ hasText: "Sweep finished" }); // P10-16

/** Sweeps checkout replicas over its default range, 1 to 4. */
async function sweepReplicas(page: Page) {
  await page.getByRole("tab", { name: "Experiments" }).click();
  // The tab opens with Parameter 1 already added.
  await page.getByLabel("Parameter 1").selectOption("box:checkout:replicas");
  await expect(page.getByText("4 points")).toBeVisible();
  await page.getByRole("button", { name: "Run sweep" }).click();
  await expect(finished(page)).toContainText("Sweep finished: 4 points, 0 failed", {
    timeout: 60_000,
  });
}

test("a replicas sweep charts every point and the current value matches the workspace hash", async ({
  page,
}) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Runs" }).click();
  // P10-7: the run is saved after it finishes, so wait for the Runs tab to list it.
  await expect(page.getByTestId("run-hash")).toHaveCount(1);
  const hash = await page.getByTestId("run-hash").first().textContent();
  await sweepReplicas(page);
  await expect(
    page.getByRole("img", { name: /^Oversold units by checkout · Replicas$/ }),
  ).toBeVisible();
  await expect(
    page.getByRole("img", { name: /^p99 latency by checkout · Replicas$/ }),
  ).toBeVisible();
  // Values [1, 2, 3, 4]; index 1 is the current 2 replicas.
  await expect(page.getByTestId("point-hash-1")).toHaveText(hash as string);
});

test("the sweep exports CSV with a header and one row per point", async ({ page }) => {
  await page.goto(naive);
  await sweepReplicas(page);
  const [file] = await Promise.all([
    page.waitForEvent("download"),
    page.getByRole("button", { name: "Export CSV" }).click(),
  ]);
  expect(file.suggestedFilename()).toBe("failcraft-sweep-naive-checkout-000000000000002a.csv");
  const lines = readFileSync((await file.path()) as string, "utf8")
    .split("\r\n")
    .filter((l) => l !== "");
  expect(lines).toHaveLength(5);
  expect(lines[0].startsWith("checkout · Replicas,status,error,orders,")).toBe(true);
});

test("Open in workspace loads the point and runs it, reproducing the sweep hash", async ({
  page,
}) => {
  await page.goto(naive);
  await sweepReplicas(page);
  const pointHash = await page.getByTestId("point-hash-3").textContent();
  await page.getByRole("button", { name: "Open in workspace" }).nth(3).click();
  await expect(page.getByRole("tab", { name: "Workspace" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("heading", { level: 1 })).toContainText("checkout · Replicas = 4");
  // No manual Run: opening a point auto-runs it.
  await expect(oversold(page)).toContainText(/FAIL|PASS/, { timeout: 30_000 });
  await page.getByRole("tab", { name: "Runs" }).click();
  // The page's first run (on open) is listed too; the point's run must match the sweep hash.
  await expect(page.getByTestId("run-hash").filter({ hasText: pointHash as string })).toHaveCount(
    1,
  );
});
