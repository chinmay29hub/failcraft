import { expect, test } from "@playwright/test";
import preset01 from "../../../testdata/flashsale/presets/01-naive-rmw.json";
import calibratedProfile from "../test/fixtures/profile-calibrated.json";
import { stories } from "./content";
import { canvasReady, naive, notice, oversold, runAndWait } from "./helpers";

// Preset 01's checkout id, and the id `newBox` gives a second load balancer (`lb` is taken).
const co = preset01.boxes.find((b) => b.kind === "checkout")?.id as string;
const lbNew = "load-balancer-1";
const giantPeak = "/sim/flashsale/#preset=04-conditional-update&scenario=double11-peak";

// The slot is checked here: rendering TopBar in jsdom needs the App Router.
test("workspace route renders tabs and the top-bar slot", async ({ page }) => {
  await page.goto("/sim/flashsale/");
  await expect(page.getByRole("tab", { name: "Workspace" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.locator("#topbar-slot")).toHaveCount(1);
  await page.getByRole("tab", { name: "Calibration" }).click();
  await expect(page.getByRole("heading", { name: "Calibration", exact: true })).toBeVisible();
  await expect(page.getByRole("heading", { name: "Published defaults" })).toBeVisible();
});

test("calibration imports and applies a profile", async ({ page }) => {
  await page.goto("/sim/flashsale/#preset=04-conditional-update");
  await page.getByRole("tab", { name: "Calibration" }).click();
  const input = page.getByLabel("Profile file");
  await expect(input).toBeEnabled();
  await input.setInputFiles({
    name: "profile.json",
    mimeType: "application/json",
    buffer: Buffer.from(JSON.stringify(calibratedProfile)),
  });
  await page
    .getByRole("article", { name: calibratedProfile.name })
    .getByRole("button", { name: "Apply to design" })
    .click();
  await expect(page.getByRole("status")).toContainText("3 settings changed");
  await page.getByRole("tab", { name: "Workspace" }).click();
  await canvasReady(page);
  await page.getByTestId("node-pg").click();
  await expect(
    page.getByRole("complementary", { name: "Inspector" }).getByLabel("CPU cores"),
  ).toHaveValue("2");
});

test("canvas draws every box and link in a real browser", async ({ page }) => {
  await page.goto("/sim/flashsale/");
  await expect(page.locator(".react-flow__node")).toHaveCount(5);
  await expect(page.locator(".react-flow__edge")).toHaveCount(4);
  await expect(
    page.getByTestId("node-checkout-1").or(page.locator("[data-testid^=node-]").first()),
  ).toBeVisible();
  const d = await page.locator(".react-flow__edge-path").first().getAttribute("d");
  expect(d).toMatch(/^M[-\d.]/);
  await page.keyboard.press("Control+k");
  await page.getByRole("option", { name: /Load balancer/ }).click();
  await expect(page.getByTestId("node-load-balancer-1")).toBeVisible();
  await expect(page.locator(".react-flow__node")).toHaveCount(6);
});

test("keyboard focus on a segmented control is visible", async ({ page }) => {
  await page.goto("/sim/flashsale/");
  await canvasReady(page);
  const group = page.getByRole("radiogroup", { name: "Arrival pattern" });
  await group.getByRole("radio", { checked: true }).focus();
  // A script `.focus()` alone is not keyboard focus: a real key press first puts the browser in
  // keyboard modality, as it is for a real keyboard user.
  await page.keyboard.press("Escape");
  await page.keyboard.press("ArrowRight"); // Radix moves focus a tick later
  await expect(group.getByRole("radio", { name: "Uniform" })).toBeFocused();
  const item = group.locator(":focus");
  const outline = await item.evaluate((el) => {
    const s = getComputedStyle(el);
    return { w: s.outlineWidth, o: s.outlineOffset, st: s.outlineStyle };
  });
  expect(outline).toEqual({ w: "2px", o: "-2px", st: "solid" });
});

test("the breadcrumb lists presets, and the Runs tab starts empty", async ({ page }) => {
  await page.goto("/sim/flashsale/");
  const nav = page.getByRole("navigation", { name: "Breadcrumb" });
  await nav.getByRole("button", { name: /naive-checkout/ }).click();
  await expect(page.getByRole("menuitemradio")).toHaveCount(15);
  await expect(page.getByRole("menuitemradio", { name: "naive-checkout" })).toBeChecked();
  await expect(page.getByRole("menuitem", { name: "No saved designs yet" })).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("tab", { name: "Runs" }).click();
  await expect(page.getByText("No runs yet.")).toBeVisible();
});

test("naive preset oversells and explains why", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await expect(oversold(page)).toContainText("FAIL");
  await expect(page.getByRole("heading", { name: "Why it oversold" })).toBeVisible();
  await expect(page.getByRole("table")).toContainText("OVERSOLD");
  await expect(page.getByRole("button", { name: /Oversold violation at/ }).first()).toBeVisible();
});

test("conditional UPDATE stops the oversell", async ({ page }) => {
  await page.goto(naive);
  await page.locator(".react-flow__node").filter({ hasText: "Postgres" }).click();
  await page.getByRole("radio", { name: /Conditional UPDATE/ }).click();
  await runAndWait(page);
  await expect(oversold(page)).toContainText("PASS");
});

test("share link reproduces the same result hash", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("button", { name: "Share" }).click();
  const link = await page.getByLabel("Share link").inputValue();
  // Open the link as a fresh visit (a same-page hash change would leave the dialog open).
  await page.goto("about:blank");
  await page.goto(link); // auto-runs; the Runs tab lists the run once it is saved
  await page.getByRole("tab", { name: "Runs" }).click();
  const hashes = page.getByTestId("run-hash");
  await expect(hashes).toHaveCount(2, { timeout: 30_000 });
  expect(await hashes.nth(0).textContent()).toBe(await hashes.nth(1).textContent());
});

test("damaged share link shows a message and opens the default preset", async ({ page }) => {
  await page.goto("/sim/flashsale/#d=AAAA");
  await expect(notice(page)).toContainText("damaged or incomplete");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
});

test("keyboard only: add a box, connect it, delete it and run", async ({ page }) => {
  await page.goto(naive);
  await canvasReady(page);
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("Load balancer");
  await page.keyboard.press("Enter");
  // The inspector shows the new box.
  await expect(page.getByRole("heading", { name: "Load balancer" })).toBeVisible();
  await page.getByLabel("Connect to").selectOption({ label: `${co} (HTTP)` });
  await page.getByRole("button", { name: "Add link" }).press("Enter");
  await expect(page.getByRole("button", { name: `Remove link ${lbNew} to ${co}` })).toBeVisible();
  await page.getByRole("button", { name: "Delete box" }).press("Enter");
  await expect(page.getByTestId(`node-${lbNew}`)).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(oversold(page)).toContainText("FAIL", {
    timeout: 30_000,
  });
});

test("invalid design blocks Run with the reason", async ({ page }) => {
  await page.goto(naive);
  await canvasReady(page);
  await page.getByTestId("node-buyers").click();
  // The buyers box is the scenario, so it has no "Delete box" button: the Delete key removes it.
  await page.keyboard.press("Delete");
  await expect(page.getByTestId("node-buyers")).toHaveCount(0);
  await expect(page.getByRole("button", { name: "Run" })).toBeDisabled();
  await expect(page.getByText("design: expected exactly one buyers box, found 0")).toBeVisible();
});

test("edits survive a reload", async ({ page }) => {
  await page.goto(naive);
  await page.locator(".react-flow__pane").click(); // clear selection: scenario panel
  await page.getByLabel("Buyers", { exact: true }).fill("5000");
  await expect(page).toHaveURL(/#design=/, { timeout: 5_000 });
  await page.reload();
  await expect(page.getByLabel("Buyers", { exact: true })).toHaveValue("5000");
});

test("runs tab lists runs and reopens one", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Runs" }).click();
  await expect(page.getByTestId("run-hash")).toHaveCount(1);
  await page.getByRole("button", { name: /^Open run/ }).click();
  await expect(page.getByRole("tab", { name: "Workspace" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(oversold(page)).toContainText("FAIL");
  await expect(page).toHaveURL(/#run=/);
});

test("a story's Open in workspace link opens its preset and scenario", async ({ page }) => {
  const s = stories().find((x) => x.scenario && x.presets.includes("01-naive-rmw"));
  if (!s) throw new Error("no story links preset 01 with a scenario");
  await page.goto(`/stories/${s.slug}/`);
  await page.getByRole("main").getByRole("link", { name: "Open in workspace" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
  await expect(notice(page)).toHaveCount(0);
});

test("reduced motion lands a run on its final state", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(naive);
  await runAndWait(page);
  await expect(page.getByText("10.000s / 10.000s")).toBeVisible();
  await expect(page.getByRole("button", { name: "Play", exact: true })).toBeVisible();
});

test("canvas nodes show a visible accent focus ring", async ({ page }) => {
  await page.goto(naive);
  await canvasReady(page);
  const node = page.locator(".react-flow__node").first();
  await node.focus();
  expect(await node.evaluate((el) => getComputedStyle(el).outlineColor)).toBe("rgb(34, 211, 238)");
});

test("a run file exported from Runs imports back with the same result hash", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Runs" }).click();
  await expect(page.getByTestId("run-hash")).toHaveCount(1);
  const dl = page.waitForEvent("download");
  await page.getByRole("button", { name: /^Export run/ }).click();
  const file = await (await dl).path();
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("button", { name: "Import file" }).click();
  await (await chooser).setFiles(file);
  const hashes = page.getByTestId("run-hash");
  await expect(hashes).toHaveCount(2);
  expect(await hashes.nth(0).textContent()).toBe(await hashes.nth(1).textContent());
});

test("a design file downloaded from Share opens as a new design", async ({ page }) => {
  await page.goto(naive);
  await canvasReady(page);
  await page.getByRole("button", { name: "Share" }).click();
  const dl = page.waitForEvent("download");
  await page.getByRole("button", { name: "Download design file" }).click();
  const download = await dl;
  expect(download.suggestedFilename()).toBe("naive-checkout.failcraft-design.json");
  const file = await download.path();
  await page.keyboard.press("Escape");
  await page.getByRole("tab", { name: "Runs" }).click();
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("button", { name: "Import file" }).click();
  await (await chooser).setFiles(file);
  await expect(page.getByRole("tab", { name: "Workspace" })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
  await expect(
    page.getByRole("status").filter({ hasText: 'Imported "naive-checkout".' }),
  ).toBeVisible();
  await expect(page).toHaveURL(/#design=/, { timeout: 5_000 });
});

test("rename and delete a design from the designs dialog", async ({ page }) => {
  await page.goto(naive);
  await page.locator(".react-flow__pane").click();
  await page.getByLabel("Buyers", { exact: true }).fill("5000");
  await expect(page).toHaveURL(/#design=/, { timeout: 5_000 });
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("button").click();
  await page.getByRole("menuitem", { name: "Manage designs…" }).click();
  await page
    .getByRole("button", { name: /^Rename/ })
    .first()
    .click();
  await page.getByLabel(/^New name for/).fill("My checkout");
  await page.keyboard.press("Enter");
  // The modal hides the page from the accessibility tree, so the h1 is checked once it closes.
  await expect(page.getByRole("button", { name: "Rename My checkout" })).toBeVisible();
  page.once("dialog", (d) => d.accept());
  await page
    .getByRole("button", { name: /^Delete/ })
    .first()
    .click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("My checkout");
  await expect(page.getByRole("status").filter({ hasText: 'Deleted "My checkout"' })).toBeVisible();
  await expect(page).not.toHaveURL(/#design=/);
});

test("request tokens move during playback", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "headless WebGL is reliable in chromium only");
  await page.goto(naive);
  await page.getByRole("button", { name: "Run" }).click();
  const layer = page.getByTestId("token-layer");
  await expect(layer).toHaveAttribute("data-state", "ready");
  await expect
    .poll(async () => Number(await layer.getAttribute("data-token-count")))
    .toBeGreaterThan(0);
});

test("reduced motion shows no token layer", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(naive);
  await runAndWait(page);
  await expect(page.getByTestId("token-layer")).toHaveCount(0);
});

test("compare two runs with different seeds", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("button", { name: /^seed / }).click();
  await page.getByLabel("Seed").fill("00000000000000ff");
  await page.getByRole("button", { name: "Apply" }).click();
  await runAndWait(page);
  // Compare reloads its list when the second run is saved.
  await page.getByRole("tab", { name: "Compare" }).click();
  await expect(
    page.getByText(/^Seeds differ \(A 000000000000002a, B 00000000000000ff\)/),
  ).toBeVisible();
  await expect(page.locator("figure canvas")).toHaveCount(3); // one per COMPARE_SERIES entry
  await expect(page.getByRole("table").first()).toContainText("Oversold units");
});

test("a flow run is labelled estimated in Runs and Compare", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.locator("label").filter({ hasText: "Flow (estimated)" }).click();
  await page.getByRole("button", { name: "Run" }).click();
  await page.getByRole("tab", { name: "Runs" }).click();
  await expect(page.getByTestId("run-hash")).toHaveCount(2, { timeout: 30_000 });
  const [, flow, exact] = await page.getByRole("row").all(); // newest first
  await expect(flow).toContainText("estimated (flow)");
  await expect(flow.getByRole("button", { name: /^Open run/ })).toBeVisible();
  await expect(exact).toContainText("exact (modelled)");
  await page.getByRole("tab", { name: "Compare" }).click();
  await expect(
    page.getByText(/^Engines differ \(A exact \(modelled\), B estimated \(flow\)\)/),
  ).toBeVisible();
  await expect(page.getByRole("list", { name: "Legend" })).toContainText("estimated (flow)");
});

test.describe("Flow workspace runs", () => {
  test.use({ reducedMotion: "reduce" });

  test("flow run is labelled estimated", async ({ page }) => {
    await page.goto(naive);
    await page.getByText("Flow (estimated)", { exact: true }).click();
    await expect(page.getByRole("radio", { name: "Flow (estimated)" })).toBeChecked();
    await page.getByRole("button", { name: "Run", exact: true }).click();

    await expect(page.getByRole("status").filter({ hasText: /^Run finished:/ })).toHaveText(
      /^Run finished:/,
      { timeout: 15_000 },
    );
    await expect(page.getByText("Flow engine · estimated", { exact: true })).toBeVisible();
    const checks = page.getByRole("heading", { name: "Correctness checks" }).locator("..");
    await expect(checks.getByText("Estimated", { exact: true })).toBeVisible();
    await expect(oversold(page)).toContainText("≈");
    await expect(oversold(page)).toContainText("90% interval");
  });

  test("a giant flow run can be cancelled", async ({ page }) => {
    await page.goto(giantPeak);
    await expect(page.getByRole("radio", { name: "Flow (estimated)" })).toBeChecked();
    const run = page.getByRole("button", { name: "Run", exact: true });
    const cancel = page.getByRole("button", { name: "Cancel run" });
    await run.click();
    await cancel.click({ timeout: 300 });

    await expect(run).toBeEnabled({ timeout: 2_000 });
    await expect(cancel).toHaveCount(0);
    await expect(page.getByText("Run the design to check correctness.")).toBeVisible();
  });

  test("giant deep link runs on flow", async ({ page }) => {
    await page.goto(giantPeak);
    await expect(page.getByRole("radio", { name: "Flow (estimated)" })).toBeChecked();
    await page.getByRole("button", { name: "Run", exact: true }).click();

    await expect(page.getByRole("status").filter({ hasText: /^Run finished:/ })).toHaveText(
      /^Run finished:/,
      { timeout: 15_000 },
    );
    await expect(oversold(page)).toContainText("PASS");
    await expect(page.getByText("Flow engine · estimated", { exact: true })).toBeVisible();
    await expect(page.getByText("Exact engine", { exact: true })).toHaveCount(0);
  });
});
