import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test } from "vitest";
import CalibrationTab from "@/components/workspace/calibration-tab";
import { MAX_PROFILE_BYTES } from "@/lib/workspace/profiles";
import { listProfiles } from "@/lib/workspace/storage";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { presetDoc, wipeStorage, withStore } from "./fixtures";
import profile from "./fixtures/profile-calibrated.json";

beforeEach(wipeStorage);

function openTab() {
  const store = createWorkspaceStore(presetDoc("04-conditional-update"));
  render(withStore(<CalibrationTab />, store));
  return { store, user: userEvent.setup() };
}

function fileOf(value: unknown) {
  return new File([JSON.stringify(value)], "profile.json", { type: "application/json" });
}

async function input() {
  const file = screen.getByLabelText("Profile file");
  await waitFor(() => expect(file).toBeEnabled());
  return file;
}

test("lists the published profile and offers its settings", () => {
  openTab();
  const published = screen.getByRole("article", { name: "Published defaults" });
  expect(within(published).getByText("From published benchmarks and docs")).toBeVisible();
  expect(within(published).getByRole("button", { name: "Apply to design" })).toBeEnabled();
  expect(within(published).queryByRole("button", { name: "Delete" })).toBeNull();
});

test("imports a calibrated profile and shows feedback when applied", async () => {
  const { user } = openTab();
  await user.upload(await input(), fileOf(profile));
  const local = await screen.findByRole("article", { name: profile.name });
  expect(within(local).getByText(/Calibrated on darwin\/arm64/)).toBeVisible();
  await user.click(within(local).getByRole("button", { name: "Apply to design" }));
  expect(screen.getByRole("status")).toHaveTextContent(
    'Applied "Local benchmark": 3 settings changed.',
  );
  expect((await listProfiles()).map((r) => r.id)).toEqual([profile.id]);
});

test("an invalid or oversized profile shows an error and stores nothing", async () => {
  const { user } = openTab();
  await user.upload(await input(), fileOf({ ...profile, sim: "other" }));
  expect(await screen.findByRole("alert")).toHaveTextContent('profile is for sim "other"');
  const oversized = new File([" ".repeat(MAX_PROFILE_BYTES + 1)], "big.json", {
    type: "application/json",
  });
  await user.upload(await input(), oversized);
  expect(await screen.findByRole("alert")).toHaveTextContent("This profile is larger than 1 MB.");
  expect(await listProfiles()).toEqual([]);
});

test("source links require HTTP or HTTPS and imported profiles can be deleted", async () => {
  const { user } = openTab();
  await user.upload(
    await input(),
    fileOf({
      ...profile,
      components: [
        {
          ...profile.components[0],
          sources: [
            { title: "Local benchmark notes", url: "https://example.com/calibration" },
            { title: "Repository notes", url: "docs/notes.md" },
            { title: "Unsafe address", url: "javascript:alert(1)" },
          ],
        },
      ],
    }),
  );
  const local = await screen.findByRole("article", { name: profile.name });
  await user.click(within(local).getByText("Profile details"));
  expect(within(local).getByRole("link", { name: "Local benchmark notes" })).toHaveAttribute(
    "href",
    "https://example.com/calibration",
  );
  expect(within(local).getByText("Repository notes")).toBeVisible();
  expect(within(local).queryByRole("link", { name: "Unsafe address" })).toBeNull();
  await user.click(within(local).getByRole("button", { name: "Delete" }));
  await waitFor(() => expect(screen.queryByRole("article", { name: profile.name })).toBeNull());
  expect(await listProfiles()).toEqual([]);
});

test("measured latencies and throughput show in the profile details", async () => {
  const { user } = openTab();
  await user.upload(await input(), fileOf(profile));
  const local = await screen.findByRole("article", { name: profile.name });
  await user.click(within(local).getByText("Profile details"));
  const table = within(local).getByRole("table", { name: "Calibration measurements" });
  const row = within(table).getAllByRole("row")[1];
  expect(
    within(row)
      .getAllByRole("cell")
      .map((c) => c.textContent),
  ).toEqual(["postgres", "stmt_ns", "1", "0.18ms", "0.73ms", "556"]);
  expect(screen.getByText(/predicted and measured results/)).toBeVisible();
});
