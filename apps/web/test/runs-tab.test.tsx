import { SIM_ID } from "@failcraft/sim-flashsale-ui";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { RunsTab } from "@/components/workspace/runs-tab";
import { encodeFile, toDesignFile, toRunFile } from "@/lib/workspace/files";
import * as storage from "@/lib/workspace/storage";
import { fixtureRun, presetDoc, runRecord, wipeStorage, withStore } from "./fixtures";

beforeEach(wipeStorage);
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

const doc = presetDoc();
const { summary } = fixtureRun(doc);
const passing = {
  ...summary,
  sim_summary: {
    ...(summary.sim_summary as object),
    checks: [{ id: "oversold", status: "pass", value: 0, witnesses: [] }],
  },
};
const noChecks = { ...summary, output_hash: "n".repeat(16), sim_summary: undefined };
const hour = 3_600_000;

async function seed() {
  const now = Date.now();
  await storage.saveRun(runRecord({ id: "failing", createdAt: now - 2 * hour }));
  await storage.saveRun(runRecord({ id: "passing", createdAt: now - 3 * hour, summary: passing }));
  await storage.saveRun(runRecord({ id: "bare", createdAt: now - 4 * hour, summary: noChecks }));
}

test("runs tab shows text check status and the full hash, and Open calls back", async () => {
  await seed();
  const onOpen = vi.fn();
  render(withStore(<RunsTab onOpen={onOpen} onOpenDesign={vi.fn()} />));
  const rows = await screen.findAllByRole("row");
  const [head, failing, passingRow, bare] = rows;
  for (const col of ["Run", "Mode", "Engine", "Seed", "Checks", "Events", "Result hash", "Version"])
    expect(within(head).getByRole("columnheader", { name: col })).toBeInTheDocument();

  expect(failing).toHaveTextContent("1 failing");
  expect(failing).toHaveTextContent(doc.name);
  expect(failing).toHaveTextContent("2 hours ago");
  expect(failing).toHaveTextContent("000000000000002a");
  expect(failing).toHaveTextContent("123.4K");
  expect(failing).toHaveTextContent("0.1.0");
  expect(within(failing).getByTestId("run-hash")).toHaveTextContent(/^1{16}$/);
  expect(passingRow).toHaveTextContent("All pass");
  expect(bare).toHaveTextContent("—");
  expect(bare).not.toHaveTextContent("All pass");

  await userEvent.click(within(passingRow).getByRole("button", { name: /^Open/ }));
  expect(onOpen).toHaveBeenCalledExactlyOnceWith("passing");
});

test("Delete asks for confirmation", async () => {
  await seed();
  const user = userEvent.setup();
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  const [, first] = await screen.findAllByRole("row");
  await user.click(within(first).getByRole("button", { name: /^Delete/ }));
  const dialog = await screen.findByRole("dialog", { name: "Delete?" });
  await user.click(within(dialog).getByRole("button", { name: "Cancel" }));
  expect(await storage.listRuns(SIM_ID)).toHaveLength(3);

  await user.click(within(first).getByRole("button", { name: /^Delete/ }));
  await user.click(
    within(await screen.findByRole("dialog", { name: "Delete?" })).getByRole("button", {
      name: "Delete",
    }),
  );
  await waitFor(() => expect(screen.getAllByRole("row")).toHaveLength(3));
  expect((await storage.listRuns(SIM_ID)).map((r) => r.id)).toEqual(["passing", "bare"]);
});

test("an empty list explains itself", async () => {
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  expect(
    await screen.findByText(
      "No runs yet. Run a design in the Workspace tab, or import a run file.",
    ),
  ).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Import file" })).toBeVisible();
  expect(screen.queryByRole("table")).not.toBeInTheDocument();
});

test("a saved real run opens its accuracy table from the listing", async () => {
  await storage.saveRun(
    runRecord({
      mode: "real",
      profile: {
        id: "local",
        name: "Local setup",
        source: "calibrated",
        created: "2026-12-01T00:00:00Z",
      },
      predictions: [
        {
          engine: "exact",
          result_hash: "e".repeat(16),
          engine_version: "test",
          metrics: [{ metric: "ok", predicted: 9, measured: 10, accuracy: 0.9 }],
        },
      ],
    }),
  );
  await storage.saveRun(runRecord({ id: "legacy", name: "Legacy real run", mode: "real" }));
  const readBuckets = vi.spyOn(storage, "getRun");
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  const user = userEvent.setup();
  const record = await screen.findByRole("row", { name: /naive-checkout/ });
  await user.click(within(record).getByRole("button", { name: "Accuracy" }));
  const dialog = await screen.findByRole("dialog", { name: "Accuracy" });
  expect(await within(dialog).findByText("90.0%")).toBeVisible();
  expect(within(dialog).getByText("Profile: Local setup · calibrated")).toBeVisible();
  expect(readBuckets).not.toHaveBeenCalled();
  await user.keyboard("{Escape}");
  const legacy = screen.getByRole("row", { name: /Legacy real run/ });
  await user.click(within(legacy).getByRole("button", { name: "Accuracy" }));
  expect(await screen.findByText("This run file has no prediction.")).toBeVisible();
});

test("unavailable storage shows its message", async () => {
  vi.spyOn(storage, "listRuns").mockRejectedValue(new storage.StorageUnavailable("no IndexedDB"));
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  expect(await screen.findByText("no IndexedDB")).toBeInTheDocument();
});

function stubDownloads() {
  const urls: Blob[] = [];
  const names: string[] = [];
  vi.stubGlobal(
    "URL",
    Object.assign(URL, {
      createObjectURL: (b: Blob) => {
        urls.push(b);
        return "blob:x";
      },
      revokeObjectURL: vi.fn(),
    }),
  );
  vi.spyOn(HTMLAnchorElement.prototype, "click").mockImplementation(function (
    this: HTMLAnchorElement,
  ) {
    names.push(this.download);
  });
  return { urls, names };
}

const fileOf = (bytes: Uint8Array, name: string) => new File([bytes as BlobPart], name);

test("each run shows its mode in words", async () => {
  await storage.saveRun(runRecord({ id: "a", createdAt: 3 }));
  await storage.saveRun(runRecord({ id: "b", createdAt: 2, mode: "real" }));
  await storage.saveRun(runRecord({ id: "c", createdAt: 1, mode: "flow" }));
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  const [, a, b, c] = await screen.findAllByRole("row");
  expect(a).toHaveTextContent("exact (modelled)");
  expect(b).toHaveTextContent("measured (real)");
  expect(c).toHaveTextContent("estimated (flow)");
});

test("real runs have no Open button but can be exported", async () => {
  await storage.saveRun(runRecord({ id: "real", mode: "real" }));
  await storage.saveRun(runRecord({ id: "exact", createdAt: 0 }));
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  const [, real, exact] = await screen.findAllByRole("row");
  expect(within(real).queryByRole("button", { name: /^Open/ })).toBeNull();
  expect(within(real).getByRole("button", { name: /^Export run/ })).toBeVisible();
  expect(within(exact).getByRole("button", { name: /^Open/ })).toBeVisible();
});

test("Export downloads a gzip run file named after the run and seed", async () => {
  await storage.saveRun(runRecord());
  const { urls, names } = stubDownloads();
  const user = userEvent.setup();
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  await user.click(await screen.findByRole("button", { name: /^Export run/ }));
  await waitFor(() => expect(names).toHaveLength(1));
  expect(names[0]).toBe("naive-checkout-000000000000002a.failcraft-run.json.gz");
  expect(urls[0].type).toBe("application/gzip");
  expect(urls[0].size).toBeGreaterThan(0);
});

test("importing a run file adds it to the list", async () => {
  await storage.saveRun(runRecord({ id: "mine" }));
  const user = userEvent.setup();
  const { container } = render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  await screen.findAllByRole("row");
  const bytes = await encodeFile(toRunFile(runRecord({ mode: "real" })), true);
  await user.upload(
    container.querySelector("input[type=file]") as HTMLInputElement,
    fileOf(bytes, "measured.failcraft-run.json.gz"),
  );
  await waitFor(() => expect(screen.getAllByRole("row")).toHaveLength(3));
  expect(await screen.findByRole("status")).toHaveTextContent('Imported "measured".');
  expect(
    screen.getAllByRole("row").some((r) => /measured \(real\)/.test(r.textContent ?? "")),
  ).toBe(true);
  expect(await storage.listRuns(SIM_ID)).toHaveLength(2);
});

test("a bad file shows the reason and adds nothing", async () => {
  await storage.saveRun(runRecord());
  const user = userEvent.setup();
  const { container } = render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  await screen.findAllByRole("row");
  await user.upload(
    container.querySelector("input[type=file]") as HTMLInputElement,
    new File(["nope"], "bad.json"),
  );
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "This file is not valid JSON or gzip-compressed JSON.",
  );
  expect(screen.getAllByRole("row")).toHaveLength(2);
  expect(await storage.listRuns(SIM_ID)).toHaveLength(1);
});

test("an imported design file opens in the workspace", async () => {
  const user = userEvent.setup();
  const onOpenDesign = vi.fn();
  const { container } = render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={onOpenDesign} />));
  const file = await encodeFile(toDesignFile({ ...presetDoc(), name: "Shared" }), false);
  await screen.findByText(/No runs yet/);
  await user.upload(
    container.querySelector("input[type=file]") as HTMLInputElement,
    fileOf(file, "shared.failcraft-design.json"),
  );
  await waitFor(() => expect(onOpenDesign).toHaveBeenCalledOnce());
  expect(onOpenDesign.mock.calls[0][0]).toMatchObject({ name: "Shared" });
  expect(await storage.listRuns(SIM_ID)).toHaveLength(0);
});

test("runs tab names each run's engine", async () => {
  const flowDoc = structuredClone(doc);
  flowDoc.request.engine = "flow";
  const now = Date.now();
  await storage.saveRun(runRecord({ id: "exact", createdAt: now - hour }));
  await storage.saveRun(runRecord({ id: "flow", createdAt: now - 2 * hour, doc: flowDoc }));
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  const [head, exact, flow] = await screen.findAllByRole("row");
  expect(within(head).getByRole("columnheader", { name: "Engine" })).toBeInTheDocument();
  expect(within(exact).getByRole("cell", { name: "Exact" })).toBeInTheDocument();
  expect(within(flow).getByRole("cell", { name: "Flow (estimated)" })).toBeInTheDocument();
});

test("a flow run saved without a mode reads as estimated and can be opened", async () => {
  const flowDoc = structuredClone(doc);
  flowDoc.request.engine = "flow";
  await storage.saveRun(runRecord({ id: "flow", doc: flowDoc }));
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  const [, flow] = await screen.findAllByRole("row");
  expect(flow).toHaveTextContent("estimated (flow)");
  expect(flow).not.toHaveTextContent("exact (modelled)");
  expect(within(flow).getByRole("button", { name: /^Open/ })).toBeVisible();
});

test("a run saved while the tab is open appears without reopening it", async () => {
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  await screen.findByText(/No runs yet/);
  await storage.saveRun(runRecord({ id: "late" }));
  expect(await screen.findByTestId("run-hash")).toBeInTheDocument();
});

test("50 runs with a very long name render as 50 rows with reachable actions", async () => {
  const long = "x".repeat(200);
  for (let i = 0; i < 50; i++)
    await storage.saveRun(
      runRecord({
        id: `r${i}`,
        name: i === 0 ? long : `run-${i}`,
        createdAt: i,
        summary: { ...summary, output_hash: String(i).padStart(16, "0") },
      }),
    );
  render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  await waitFor(() => expect(screen.getAllByRole("row")).toHaveLength(51));
  expect(screen.getByRole("button", { name: new RegExp(`^Delete run ${long}`) })).toBeVisible();
});

test("a file that is not a run or design shows an error and adds nothing", async () => {
  const user = userEvent.setup();
  const { container } = render(withStore(<RunsTab onOpen={vi.fn()} onOpenDesign={vi.fn()} />));
  await screen.findByText(/No runs yet/);
  await user.upload(
    container.querySelector("input[type=file]") as HTMLInputElement,
    new File(["not json"], "bad.json", { type: "application/json" }),
  );
  expect(await screen.findByRole("alert")).toBeVisible();
  expect(await storage.listRuns(SIM_ID)).toHaveLength(0);
});
