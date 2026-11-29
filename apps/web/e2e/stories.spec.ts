import { expect, test } from "@playwright/test";
import { WORKSPACE_PATH } from "../lib/site";
import { stories } from "./content";

const H2 = [
  "What happened",
  "Why it broke",
  "How they fixed it",
  "Reproduce it in Failcraft",
  "Sources",
];

for (const s of stories()) {
  test(`story ${s.slug} renders`, async ({ page }) => {
    await page.goto(`/stories/${s.slug}/`);
    const main = page.getByRole("main");
    await expect(main.getByRole("heading", { level: 1 })).toHaveText(s.title);
    for (const name of H2)
      await expect(main.getByRole("heading", { level: 2, name })).toBeVisible();
    await expect(main.getByText("Failcraft is not affiliated with")).toBeVisible();
    await expect(main.getByText("Some claims unverified")).toHaveCount(s.verified ? 0 : 1);
    await expect(main.getByText("Workspace coming soon")).toHaveCount(
      WORKSPACE_PATH === null && s.presets.length ? 1 : 0,
    );
    expect(await page.getByTestId("story-header").innerText()).not.toMatch(
      /\b(null|undefined|NaN)\b/,
    );
    await expect(main.getByRole("link", { name: "Scenario library" })).toHaveAttribute(
      "href",
      "/scenarios/",
    );
    for (const tag of s.tags)
      await expect(main.getByRole("link", { name: tag, exact: true })).toHaveAttribute(
        "href",
        `/scenarios/?tag=${tag}`,
      );
  });
}
