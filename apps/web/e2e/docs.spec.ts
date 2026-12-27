import { expect, test } from "@playwright/test";
import { REPO_URL } from "../lib/site";
import { boxes } from "./content";

const BOX_H2 = ["What it models", "Settings", "Failure modes", "Real mode", "Sources"];
const LABELS = {
  traffic: "Traffic",
  edge: "Edge",
  kubernetes: "Kubernetes",
  services: "Services",
  data: "Data",
} as const;

test("docs render inside the Failcraft theme", async ({ page }) => {
  await page.goto("/docs/");
  await expect(page.getByRole("heading", { level: 1, name: "Failcraft docs" })).toBeVisible();
  await expect(page.locator("main")).toHaveCount(1);
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe(
    "rgb(0, 0, 0)",
  );
  await expect(page.locator('#nd-sidebar [data-active="true"]').first()).toHaveCSS(
    "color",
    "rgb(34, 211, 238)",
  );
  await expect(page.getByRole("banner")).toHaveCSS("position", "sticky");
  expect(
    await page.locator("#nd-sidebar").evaluate((el) => el.getBoundingClientRect().top),
  ).toBeGreaterThanOrEqual(64);
});

test("sidebar lists the docs sections", async ({ page }) => {
  await page.goto("/docs/");
  for (const name of ["Concepts", "Flow engine", "Run locally", "Box reference", "Contributing"])
    await expect(page.locator("#nd-sidebar").getByText(name, { exact: true })).toBeVisible();
});

test("Flow engine docs show the cross-validation tolerances and known differences", async ({
  page,
}) => {
  await page.goto("/docs/flow-engine/");
  await expect(page.getByRole("heading", { level: 1, name: "Flow engine" })).toBeVisible();
  const tolerances = page.getByRole("table", { name: "Cross-validation tolerances" });
  const confirmed = page.getByRole("rowheader", { name: "orders_confirmed", exact: true });
  await expect(tolerances.getByRole("row").filter({ has: confirmed })).toContainText(
    "max(50, 5% × |Exact|)",
  );
  const gaps = page.getByRole("table", { name: "Known cross-validation differences" });
  await expect(
    gaps.getByRole("rowheader", { name: "100k · p1-rr sell_out_s", exact: true }),
  ).toBeVisible();
});

test("box reference groups every box by category", async ({ page }) => {
  await page.goto("/docs/boxes/");
  const present = (Object.keys(LABELS) as (keyof typeof LABELS)[]).filter((c) =>
    boxes().some((b) => b.category === c),
  );
  await expect(page.getByRole("main").getByRole("heading", { level: 2 })).toHaveText(
    present.map((c) => LABELS[c]),
  );
  for (const b of boxes())
    await expect(
      page.getByRole("main").getByRole("link", { name: b.title, exact: true }).first(),
    ).toHaveAttribute("href", `/docs/boxes/${b.kind}/`);
});

for (const b of boxes()) {
  test(`box ${b.kind} renders with its sources`, async ({ page }) => {
    await page.goto(`/docs/boxes/${b.kind}/`);
    const main = page.getByRole("main");
    await expect(main.getByRole("heading", { level: 1 })).toHaveText(b.title);
    for (const name of BOX_H2)
      await expect(main.getByRole("heading", { level: 2, name })).toBeVisible();
    for (const s of b.sources)
      await expect(main.getByRole("link", { name: s.title, exact: true }).first()).toHaveAttribute(
        "href",
        /^https?:\/\//.test(s.url) ? s.url : `${REPO_URL}/blob/main/${s.url}`,
      );
  });
}

test("search finds a box through the static index", async ({ page }) => {
  const b = boxes()[0];
  await page.goto("/docs/");
  await page.keyboard.press("ControlOrMeta+k");
  await page.getByRole("dialog").locator("input").fill(b.title);
  await page.getByRole("dialog").getByText(b.title, { exact: true }).first().click();
  await expect(page).toHaveURL(new RegExp(`/docs/boxes/${b.kind}/$`));
});

test("run locally is labelled as in development", async ({ page }) => {
  await page.goto("/docs/run-locally/");
  await expect(page.getByRole("heading", { level: 1, name: "Run locally" })).toBeVisible();
  await expect(page.getByRole("main").getByText("In development").first()).toBeVisible();
});

test("search reports no results and supports the keyboard", async ({ page }) => {
  await page.goto("/docs/");
  await page.keyboard.press("ControlOrMeta+k");
  const dialog = page.getByRole("dialog");
  await dialog.locator("input").fill("zzzqqq");
  await expect(dialog.getByText("No results found")).toBeVisible();
  await dialog.locator("input").fill("concepts");
  await expect(dialog.getByRole("option").first()).toBeVisible();
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(page).toHaveURL(/\/docs\//);
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
});

test("code blocks have a copy button and tables scroll inside their wrapper on mobile", async ({
  page,
}) => {
  await page.setViewportSize({ width: 375, height: 800 });
  await page.goto("/docs/run-locally/");
  await expect(page.getByRole("button", { name: "Copy Text" }).first()).toBeAttached();
  await page.goto("/docs/real-catalogue/");
  const table = page.getByRole("main").locator("table").first();
  await expect(table.locator("xpath=..")).toHaveCSS("overflow-x", "auto");
});

// Box pages whose MDX was reworked for rollouts, sagas, gateways and stores.
for (const kind of [
  "deployment",
  "gateway",
  "order_saga",
  "autoscaler",
  "payment",
  "postgres",
  "nosql",
])
  test(`box page ${kind} renders its sections with no raw markup`, async ({ page }) => {
    const errors: string[] = [];
    page.on("pageerror", (e) => errors.push(e.message));
    await page.goto(`/docs/boxes/${kind}/`);
    await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
    await expect(page.getByRole("main").getByRole("heading", { level: 2 })).toHaveText(
      BOX_H2.map((h) => new RegExp(`^${h}`)),
    );
    const text = await page.getByRole("main").evaluate((m) => m.textContent ?? "");
    expect(text).not.toMatch(/```|\*\*|^\|.*\|$|&lt;|\{\/\*/m);
    expect(await page.locator("main").evaluate((m) => m.scrollWidth <= m.clientWidth + 1)).toBe(
      true,
    );
    expect(errors).toEqual([]);
  });

test("the deployment page documents canary and blue-green", async ({ page }) => {
  await page.goto("/docs/boxes/deployment/");
  await expect(page.getByRole("main")).toContainText("auto_promotion_ms");
  await expect(page.getByRole("main")).toContainText("abort_at_ms");
});
