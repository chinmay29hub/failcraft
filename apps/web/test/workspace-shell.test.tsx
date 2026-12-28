import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { Workspace } from "@/components/workspace/workspace";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import * as files from "@/lib/workspace/files";
import type { RunController } from "@/lib/workspace/run-controller";
import { saveRun } from "@/lib/workspace/storage";
import { presetDoc, runRecord, wipeStorage } from "./fixtures";

const fakeCtl = (): RunController => ({
  run: vi.fn(),
  cancel: vi.fn(),
  checkEngine: vi.fn(async () => ({ ok: true as const, version: ENGINE_VERSION })),
});

beforeEach(wipeStorage);
afterEach(() => history.replaceState(null, "", location.pathname));

test("workspace tabs render with Workspace selected and arrow keys move between tabs", async () => {
  const user = userEvent.setup();
  render(<Workspace />);
  const tabs = screen.getAllByRole("tab");
  expect(tabs.map((t) => t.textContent)).toEqual([
    "Workspace",
    "Experiments",
    "Compare",
    "Runs",
    "Calibration",
    "Report",
  ]);
  expect(screen.getByRole("tab", { name: "Workspace" })).toHaveAttribute("aria-selected", "true");
  await user.click(tabs[0]);
  await user.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: "Experiments" })).toHaveAttribute("aria-selected", "true");
  expect(await screen.findByRole("heading", { level: 1, name: "Experiments" })).toBeVisible();
  expect(screen.queryByText("Not available yet.")).toBeNull();
});

test("Calibration links to the local-run guide and Runs", async () => {
  const user = userEvent.setup();
  render(<Workspace />);
  await user.click(screen.getByRole("tab", { name: "Calibration" }));
  expect(await screen.findByRole("link", { name: "Run locally" })).toHaveAttribute(
    "href",
    "/docs/run-locally/",
  );
  await user.click(screen.getByRole("button", { name: "Open Runs" }));
  expect(screen.getByRole("tab", { name: "Runs" })).toHaveAttribute("aria-selected", "true");
});

test("Report's download labels a flow run's file as flow", async () => {
  const doc = presetDoc();
  doc.request.engine = "flow";
  await saveRun(runRecord({ id: "flowed", createdAt: Date.now(), doc }));
  const user = userEvent.setup();
  URL.createObjectURL = vi.fn(() => "blob:report");
  URL.revokeObjectURL = vi.fn();
  const click = vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(() => {});
  const encode = vi.spyOn(files, "encodeFile");
  try {
    history.replaceState(null, "", "#run=flowed");
    render(<Workspace controller={fakeCtl()} />);
    await user.click(screen.getByRole("tab", { name: "Report" }));
    // The Report tab loads lazily and offers the run file once the saved run has opened.
    await user.click(await screen.findByRole("button", { name: "Download run file" }));
    await waitFor(() => expect(encode).toHaveBeenCalledOnce());
    expect(encode.mock.calls[0][0]).toMatchObject({ mode: "flow" });
  } finally {
    click.mockRestore();
    encode.mockRestore();
  }
});

test("Ctrl+Z undoes a design edit, but not while typing in a field", async () => {
  const user = userEvent.setup();
  render(<Workspace controller={fakeCtl()} />);
  const exact = screen.getByRole("radio", { name: "Exact" });
  expect(screen.getByRole("button", { name: "Undo" })).toBeDisabled();
  await user.click(screen.getByRole("radio", { name: "Flow (estimated)" }));
  expect(exact).not.toBeChecked();
  expect(screen.getByRole("button", { name: "Undo" })).toBeEnabled();
  await user.keyboard("{Control>}z{/Control}");
  expect(exact).toBeChecked();
  await user.keyboard("{Control>}{Shift>}z{/Shift}{/Control}");
  expect(exact).not.toBeChecked();
  const field = document.body.appendChild(document.createElement("input"));
  field.focus();
  await user.keyboard("{Control>}z{/Control}");
  expect(exact).not.toBeChecked();
});
