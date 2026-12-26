import { expect, test } from "@playwright/test";
import { ENGINE_VERSION } from "../lib/engine-version.generated";
import { docFromPreset } from "../lib/workspace/load";
import { encodeShare } from "../lib/workspace/share";
import { canvasReady, oversold } from "./helpers";

test.skip(({ browserName }) => browserName !== "chromium", "checked once");

test("an order saga design runs on the exact and flow engines", async ({ page }) => {
  const doc = docFromPreset("04-conditional-update");
  if (!doc) throw new Error("missing preset");
  const design = (doc.request.params as { design: { boxes: unknown[]; links: { role: string }[] } })
    .design;
  design.boxes.push({
    id: "saga",
    kind: "order_saga",
    retry: { max_attempts: 3, backoff: { kind: "fixed", ms: 50 } },
  });
  design.links = design.links.filter((l) => l.role !== "payment_provider");
  design.links.push(
    { from: "checkout", to: "saga", role: "saga" } as never,
    { from: "saga", to: "pay", role: "payment_provider" } as never,
  );
  const encoded = await encodeShare({ v: 1, engine_version: ENGINE_VERSION, doc });
  await page.goto(`/sim/flashsale/#d=${encoded}`);
  await canvasReady(page);
  await expect(page.getByTestId("node-saga")).toBeVisible();
  for (const engine of ["Exact", "Flow (estimated)"]) {
    await page.getByRole("radio", { name: engine }).check({ force: true });
    await page.getByRole("button", { name: "Run", exact: true }).first().click();
    await expect(oversold(page)).toContainText(/FAIL|PASS/, { timeout: 30_000 });
  }
});

test("the order_saga box page renders", async ({ page }) => {
  await page.goto("/docs/boxes/order_saga/");
  await expect(page.getByRole("heading", { level: 1 })).toContainText(/saga/i);
});
