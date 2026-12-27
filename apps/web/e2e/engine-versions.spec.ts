import { cp, mkdir, rm } from "node:fs/promises";
import { join } from "node:path";
import { expect, test } from "@playwright/test";
import { ENGINE_VERSION } from "../lib/engine-version.generated";
import { defaultDoc } from "../lib/workspace/load";
import { encodeShare } from "../lib/workspace/share";
import { oversold } from "./helpers";

async function shared(engineVersion: string) {
  const encoded = await encodeShare({ v: 1, engine_version: engineVersion, doc: defaultDoc() });
  return `/sim/flashsale/#d=${encoded}`;
}

test("a share link with a missing engine asks before running the current one", async ({ page }) => {
  await page.goto(await shared("900.0.1"));
  const rerun = page.getByRole("button", { name: "Re-run with the current engine" });
  await expect(rerun).toBeVisible();
  await expect(oversold(page)).toHaveCount(0);
  await rerun.click();
  await expect(oversold(page)).toContainText(/FAIL|PASS/, { timeout: 30_000 });
  await expect(rerun).toHaveCount(0);
});

test("an archive that reports the wrong version never starts a run", async ({
  page,
  browserName,
}) => {
  const versions = { chromium: "900.0.2", firefox: "900.0.3", webkit: "900.0.4" };
  const version = versions[browserName];
  const parent = join(__dirname, "../out/engine");
  const folder = join(parent, version);
  await mkdir(folder);
  try {
    await cp(join(parent, ENGINE_VERSION), folder, { recursive: true });
    await page.goto(await shared(version));
    await expect(
      page.getByRole("button", { name: "Re-run with the current engine" }),
    ).toBeVisible();
    await expect(
      page.getByText(`This link was made with engine ${version},`, { exact: false }),
    ).toContainText("which this site no longer has");
    await expect(oversold(page)).toHaveCount(0);
  } finally {
    await rm(folder, { recursive: true });
  }
});
