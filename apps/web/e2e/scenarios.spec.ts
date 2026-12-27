import { GIANT } from "@failcraft/sim-flashsale-ui";
import { expect, test } from "@playwright/test";
import { PRESETS } from "../lib/content/presets";
import { stories } from "./content";

const all = stories();
const counts = new Map<string, number>();
for (const s of all) for (const t of s.tags) counts.set(t, (counts.get(t) ?? 0) + 1);
const [topTag, topCount] = [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))[0];
const tagLink = (page: import("@playwright/test").Page, t: string) =>
  page
    .getByRole("navigation", { name: "Story tags" })
    .getByRole("link", { name: new RegExp(`^${t}\\s*\\d+$`) });
const soon = (page: import("@playwright/test").Page, id: string) =>
  page.locator(`#preset-${id}`).getByText("Coming soon", { exact: true });

test("library lists every story and every preset", async ({ page }) => {
  await page.goto("/scenarios/");
  await expect(page.getByRole("heading", { level: 1, name: "Scenario library" })).toBeVisible();
  await expect(page.getByTestId("story-card")).toHaveCount(all.length);
  await expect(page.locator('[id^="preset-"]')).toHaveCount(PRESETS.length);
  for (const id of ["09-waiting-room", "10-lottery"]) await expect(soon(page, id)).toHaveCount(1);
  for (const { id } of PRESETS.filter((p) => p.available))
    await expect(soon(page, id)).toHaveCount(0);
});

test("giant scale cards link into the workspace", async ({ page }) => {
  await page.goto("/scenarios/");
  const giant = page.getByRole("region", { name: "Giant scale" });
  await expect(giant.getByRole("listitem")).toHaveCount(GIANT.length);
  for (const { preset, scenario, title, teaches } of GIANT) {
    const card = giant
      .getByRole("listitem")
      .filter({ has: page.getByRole("heading", { name: title, exact: true }) });
    await expect(card.getByText(`Teaches: ${teaches}`, { exact: true })).toBeVisible();
    await expect(card.getByText("Flow engine · estimated", { exact: true })).toBeVisible();
    await expect(card.getByRole("link", { name: "Open in workspace" })).toHaveAttribute(
      "href",
      `/sim/flashsale/#preset=${preset}&scenario=${scenario}`,
    );
  }
});

test("a tag filters the stories and deep-links", async ({ page }) => {
  await page.goto("/scenarios/");
  await tagLink(page, topTag).click();
  await expect(page).toHaveURL(new RegExp(`/scenarios/\\?tag=${topTag}$`));
  await expect(page.getByTestId("story-card")).toHaveCount(topCount);
  await expect(tagLink(page, topTag)).toHaveAttribute("aria-current", "page");
  await page.goto(`/scenarios/?tag=${topTag}`);
  await expect(page.getByTestId("story-card")).toHaveCount(topCount);
});

test("an unknown or hostile tag shows an empty state", async ({ page }) => {
  let dialogs = 0;
  page.on("dialog", (d) => {
    dialogs++;
    void d.dismiss();
  });
  await page.goto(`/scenarios/?tag=${encodeURIComponent("<img src=x onerror=alert(1)>")}`);
  await expect(page.getByTestId("story-card")).toHaveCount(0);
  await expect(page.getByText("No stories tagged")).toBeVisible();
  await expect(page.locator('img[src="x"]')).toHaveCount(0);
  await page.getByRole("link", { name: "Show all stories" }).click();
  await expect(page.getByTestId("story-card")).toHaveCount(all.length);
  expect(dialogs).toBe(0);
});
