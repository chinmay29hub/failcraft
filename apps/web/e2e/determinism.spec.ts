import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { expect, test } from "@playwright/test";

interface GoldenCase {
  name: string;
  request: { seed: string };
  result_hash: string;
  output_hash: string;
  events_processed: number;
}

// Every case of every golden file, run through the generic runner page.
const dir = join(__dirname, "../../../testdata/goldens");
const files = readdirSync(dir)
  .filter((f) => f.endsWith(".json"))
  .sort();
const load = (f: string) =>
  (JSON.parse(readFileSync(join(dir, f), "utf8")) as { cases: GoldenCase[] }).cases;

for (const f of files) {
  for (const c of load(f)) {
    test(`golden ${f}: ${c.name} matches in this browser`, async ({ page }) => {
      const fragment = Buffer.from(JSON.stringify(c.request)).toString("base64url");
      await page.goto(`/lab/run/#${fragment}`);
      await expect(page.getByTestId("status")).toHaveText("Done", { timeout: 30_000 });
      await expect(page.getByTestId("result-hash")).toHaveText(c.result_hash);
      await expect(page.getByTestId("output-hash")).toHaveText(c.output_hash);
      await expect(page.getByTestId("events")).toHaveText(String(c.events_processed));
    });
  }
}

test("toy lab form runs the first toy golden", async ({ page }) => {
  const c = load("toy-single-queue.json")[0];
  await page.goto("/lab/toy/");
  await page.getByLabel("Seed").fill(c.request.seed);
  await page.getByRole("button", { name: "Run" }).click();
  await expect(page.getByTestId("status")).toHaveText("Done", { timeout: 30_000 });
  await expect(page.getByTestId("result-hash")).toHaveText(c.result_hash);
  await expect(page.getByTestId("events")).toHaveText(String(c.events_processed));
});

test("toy lab cancels a long run", async ({ page }) => {
  await page.goto("/lab/toy/");
  await page.getByLabel("Duration (ms)").fill("100000000");
  await page.getByRole("button", { name: "Run" }).click();
  await expect(page.getByTestId("status")).toHaveText("Running");
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByTestId("status")).toHaveText("Cancelled");
  await expect(page.getByRole("button", { name: "Cancel" })).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Run" })).toBeEnabled();
});

test("invalid seed shows an inline error and does not run", async ({ page }) => {
  await page.goto("/lab/toy/");
  await page.getByLabel("Seed").fill("xyz");
  await page.getByRole("button", { name: "Run" }).click();
  await expect(page.getByRole("alert").filter({ hasText: "Seed" })).toContainText(
    "16 lowercase hex",
  );
  await expect(page.getByTestId("status")).toHaveText("Idle");
});
