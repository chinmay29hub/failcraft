import type { FlashSaleSummary } from "@failcraft/schema-ts";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test, vi } from "vitest";
import { CompareTab } from "@/components/workspace/compare/compare-tab";
import { encodeFile, toRunFile } from "@/lib/workspace/files";
import { type RunRecord, saveRun } from "@/lib/workspace/storage";
import { presetDoc, runRecord, wipeStorage, withStore } from "./fixtures";

vi.mock("@/components/workspace/compare/compare-charts", () => ({
  default: () => <div data-testid="charts" />,
}));

beforeEach(wipeStorage);

const save = (...recs: RunRecord[]) => Promise.all(recs.map(saveRun));
const named = (name: string, createdAt: number, over: Partial<RunRecord> = {}) =>
  runRecord({ id: name, name, createdAt, ...over });

test("shows the empty state with fewer than two runs", async () => {
  await save(named("only", 1));
  render(withStore(<CompareTab />));
  expect(
    await screen.findByText(
      "Compare needs at least two saved runs. Run a design twice with one setting changed, or import a run file.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Go to Workspace" })).toBeVisible();
  expect(screen.getByRole("button", { name: "Import run file" })).toBeVisible();
  expect(screen.queryByRole("table")).toBeNull();
});

test("an imported run file is saved and the list reloads", async () => {
  await save(named("only", 1));
  const user = userEvent.setup();
  const { container } = render(withStore(<CompareTab />));
  await screen.findByRole("button", { name: "Import run file" });
  const bytes = await encodeFile(toRunFile(named("imported", 2)), true);
  await user.upload(
    container.querySelector("input[type=file]") as HTMLInputElement,
    new File([bytes as BlobPart], "imported.failcraft-run.json.gz"),
  );
  expect(await screen.findByRole("group", { name: "Runs to compare" })).toBeVisible();
  expect(await screen.findByTestId("charts")).toBeInTheDocument();
});

test("picks the two newest runs, oldest as A", async () => {
  await save(named("first", 1), named("second", 2), named("third", 3));
  render(withStore(<CompareTab />));
  await screen.findByTestId("charts");
  expect(screen.getByRole("checkbox", { name: /^first/ })).not.toBeChecked();
  expect(screen.getByRole("checkbox", { name: /^second/ })).toBeChecked();
  expect(screen.getByRole("checkbox", { name: /^third/ })).toBeChecked();
  const [metrics] = screen.getAllByRole("table");
  const heads = within(metrics).getAllByRole("columnheader");
  expect(heads.map((h) => h.textContent)).toEqual(["Metric", "Asecond", "Bthird"]);
  const legend = within(screen.getByRole("list", { name: "Legend" })).getAllByRole("listitem");
  expect(legend).toHaveLength(2);
  expect(legend[0]).toHaveTextContent(/^Asecond/);
  expect(legend[1]).toHaveTextContent(/^Bthird/);
});

test("shows the seed warning when seeds differ", async () => {
  const doc = presetDoc();
  doc.request.seed = "00000000000000ff";
  await save(named("a", 1), named("b", 2, { doc }));
  render(withStore(<CompareTab />));
  const warning = await screen.findByText(/^Seeds differ \(A /);
  expect(warning).toHaveAttribute("role", "status");
  expect(warning).toHaveTextContent("A 000000000000002a, B 00000000000000ff");
});

test("limits the selection to four runs", async () => {
  await save(...[1, 2, 3, 4, 5].map((t) => named(`run${t}`, t)));
  const user = userEvent.setup();
  render(withStore(<CompareTab />));
  await screen.findByTestId("charts");
  expect(
    screen.getAllByRole("checkbox").filter((c) => (c as HTMLInputElement).checked),
  ).toHaveLength(2);
  await user.click(screen.getByRole("checkbox", { name: /^run3/ }));
  await user.click(screen.getByRole("checkbox", { name: /^run2/ }));
  expect(screen.getByRole("checkbox", { name: /^run1/ })).toBeDisabled();
  expect(screen.getByRole("checkbox", { name: /^run2/ })).toBeEnabled();
  await waitFor(() =>
    expect(
      within(screen.getByRole("list", { name: "Legend" })).getAllByRole("listitem"),
    ).toHaveLength(4),
  );
  await user.click(screen.getByRole("checkbox", { name: /^run5/ }));
  expect(screen.getByRole("checkbox", { name: /^run1/ })).toBeEnabled();
  for (const n of ["run2", "run3"]) {
    await user.click(screen.getByRole("checkbox", { name: new RegExp(`^${n}`) }));
  }
  expect(await screen.findByText("Pick two to four runs.")).toBeInTheDocument();
  expect(screen.queryByTestId("charts")).toBeNull();
});

test("check differences are labelled in text", async () => {
  const failing = named("naive", 1);
  const passing = named("conditional", 2, { doc: presetDoc("04-conditional-update") });
  const sim = passing.summary.sim_summary as FlashSaleSummary;
  passing.summary = {
    ...passing.summary,
    sim_summary: {
      ...sim,
      checks: sim.checks.map((c) =>
        c.id === "oversold" ? { ...c, status: "pass", value: 0, witnesses: [] } : c,
      ),
    },
  };
  await save(failing, passing);
  render(withStore(<CompareTab />));
  await screen.findByTestId("charts");
  const [, checks] = screen.getAllByRole("table");
  const row = within(checks).getByRole("row", { name: /^Oversold/ });
  expect(row).toHaveTextContent("FAIL");
  expect(row).toHaveTextContent("PASS");
  expect(row).toHaveTextContent("Differs");
  expect(within(checks).getByRole("row", { name: /^Duplicate orders/ })).not.toHaveTextContent(
    "Differs",
  );
});

test("real runs are labelled measured (real)", async () => {
  await save(named("model", 1), named("measured", 2, { mode: "real" }));
  render(withStore(<CompareTab />));
  const legend = await screen.findByRole("list", { name: "Legend" });
  expect(legend).toHaveTextContent("measured (real)");
  expect(legend).toHaveTextContent("exact (modelled)");
});

test("a storage error shows its message", async () => {
  const storage = await import("@/lib/workspace/storage");
  const spy = vi
    .spyOn(storage, "listRuns")
    .mockRejectedValue(new storage.StorageUnavailable("no IndexedDB"));
  render(withStore(<CompareTab />));
  expect(await screen.findByText("no IndexedDB")).toBeInTheDocument();
  spy.mockRestore();
});

test("a flow run saved without a mode is labelled estimated, with an engines warning", async () => {
  const flowDoc = presetDoc();
  flowDoc.request.engine = "flow";
  await save(named("model", 1), named("flowed", 2, { doc: flowDoc }));
  render(withStore(<CompareTab />));
  const legend = await screen.findByRole("list", { name: "Legend" });
  expect(legend).toHaveTextContent("estimated (flow)");
  expect(screen.getByRole("checkbox", { name: /^flowed/ }).parentElement).toHaveTextContent(
    "estimated (flow)",
  );
  expect(
    screen.getByText(/^Engines differ \(A exact \(modelled\), B estimated \(flow\)\)/),
  ).toBeVisible();
});

test("a run saved while Compare is open joins the list", async () => {
  await save(named("first", 1));
  render(withStore(<CompareTab />));
  await screen.findByText(/^Compare needs at least two saved runs/);
  await saveRun(named("second", 2));
  expect(await screen.findByTestId("charts")).toBeInTheDocument();
});

test("two identical runs compare without a differing-seeds or engines warning", async () => {
  await save(named("a", 1), named("b", 2));
  render(withStore(<CompareTab />));
  expect(await screen.findByTestId("charts")).toBeInTheDocument();
  expect(screen.queryByText(/^Seeds differ/)).not.toBeInTheDocument();
  expect(screen.queryByText(/Engines differ/)).not.toBeInTheDocument();
});
