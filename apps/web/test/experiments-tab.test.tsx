import type { EngineClient, RunHandle } from "@failcraft/engine-client";
import type { RunRequest, RunSummary } from "@failcraft/schema-ts";
import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test, vi } from "vitest";
import { ExperimentsTab } from "@/components/workspace/experiments/experiments-tab";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import { createExperimentStore } from "@/lib/experiments/store";
import { download } from "@/lib/workspace/files";
import type { EngineStatus } from "@/lib/workspace/run-controller";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { presetDoc, withStore } from "./fixtures";

vi.mock("@/lib/workspace/files", async (orig) => ({
  ...(await orig<typeof import("@/lib/workspace/files")>()),
  download: vi.fn(),
}));

const replicasOf = (req: RunRequest) =>
  (req.params as { design: { boxes: { replicas?: number }[] } }).design.boxes[2].replicas;

const summaryOf = (req: RunRequest): RunSummary => ({
  end_time_ns: 1,
  engine_version: ENGINE_VERSION,
  events_processed: 7,
  output_hash: "0".repeat(16),
  result_hash: `hash-${replicasOf(req)}`,
  seed: "000000000000002a",
  sim: "flashsale",
  sim_summary: null,
  truncated: false,
});

/** `defer`: runs wait for `release()`; otherwise they resolve on the next tick. */
function fakes({ defer = false } = {}) {
  const pending: (() => void)[] = [];
  const newClient = (): EngineClient => ({
    crashed: false,
    info: vi.fn(),
    dispose: vi.fn(),
    run(req: RunRequest): RunHandle {
      let reject = (_e: Error) => {};
      const done = new Promise<RunSummary>((res, rej) => {
        reject = rej;
        const go = () => res(summaryOf(req));
        if (defer) pending.push(go);
        else setTimeout(go, 0);
      });
      return { done, cancel: () => reject(new Error("run cancelled")) };
    },
  });
  const release = async () => {
    while (pending.length) {
      for (const go of pending.splice(0)) go();
      await new Promise((r) => setTimeout(r, 0));
    }
  };
  return { newClient, release };
}

const ok = async (): Promise<EngineStatus> => ({ ok: true, version: ENGINE_VERSION });

let exp: ReturnType<typeof createExperimentStore>;
beforeEach(() => {
  exp = createExperimentStore({ newClient: fakes().newClient, hardwareConcurrency: () => 8 });
  vi.mocked(download).mockClear();
});

async function addReplicas(user: ReturnType<typeof userEvent.setup>) {
  await user.click(screen.getByRole("button", { name: "Add parameter" }));
  await user.selectOptions(screen.getByLabelText("Parameter 1"), "box:checkout:replicas");
}

async function runSweep(user: ReturnType<typeof userEvent.setup>) {
  await addReplicas(user);
  const run = screen.getByRole("button", { name: "Run sweep" });
  await waitFor(() => expect(run).toBeEnabled());
  await user.click(run);
  expect(await screen.findByText("Sweep finished: 4 points, 0 failed")).toHaveAttribute(
    "role",
    "status",
  );
}

test("adding a parameter shows a default range that includes the current value", async () => {
  const user = userEvent.setup();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  expect(screen.getByRole("heading", { level: 1, name: "Experiments" })).toBeInTheDocument();
  await addReplicas(user);
  expect(screen.getByLabelText("From")).toHaveValue(1);
  expect(screen.getByLabelText("To")).toHaveValue(4);
  expect(screen.getByLabelText("Steps")).toHaveValue(4);
  expect(screen.getByText("4 points")).toBeInTheDocument();
});

test("Add parameter is disabled at two, and Remove drops a parameter", async () => {
  const user = userEvent.setup();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  const add = screen.getByRole("button", { name: "Add parameter" });
  await user.click(add);
  await user.click(add);
  expect(add).toBeDisabled();
  expect(screen.getByLabelText("Parameter 2")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Remove second parameter" }));
  expect(screen.queryByLabelText("Parameter 2")).toBeNull();
  expect(add).toBeEnabled();
});

test("Run sweep is disabled with the reason when the range is invalid", async () => {
  const user = userEvent.setup();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  expect(screen.getByRole("button", { name: "Run sweep" })).toBeDisabled();
  expect(screen.getByText("Add a parameter to sweep.")).toBeInTheDocument();
  await addReplicas(user);
  await user.clear(screen.getByLabelText("To"));
  await user.type(screen.getByLabelText("To"), "0");
  expect(screen.getByRole("alert")).toHaveTextContent(
    "checkout · Replicas: from must be less than to",
  );
  expect(screen.getByRole("button", { name: "Run sweep" })).toBeDisabled();
});

test("Run sweep is disabled with the engine's reason", async () => {
  const user = userEvent.setup();
  const reason = `This engine build (v${ENGINE_VERSION}) has no FlashSale simulation.`;
  const broken = async (): Promise<EngineStatus> => ({ ok: false, reason });
  render(withStore(<ExperimentsTab store={exp} checkEngine={broken} onOpenPoint={vi.fn()} />));
  await addReplicas(user);
  expect(await screen.findByText(reason)).toBeInTheDocument();
  expect(screen.getByRole("button", { name: "Run sweep" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Run sweep" })).toHaveAccessibleDescription(reason);
});

test("a finished sweep shows one chart per chosen metric and a row per point", async () => {
  const user = userEvent.setup();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  await runSweep(user);
  expect(screen.getAllByRole("img", { name: /^.+ by checkout · Replicas$/ })).toHaveLength(2);
  expect(
    screen.getByRole("img", { name: "Oversold units by checkout · Replicas" }),
  ).toBeInTheDocument();
  expect(screen.getByRole("img", { name: "p99 latency by checkout · Replicas" })).toBeVisible();
  expect(screen.getAllByText("Exact (modelled) · seed 000000000000002a · 4 points")).toHaveLength(
    2,
  );
  const table = screen.getByRole("table", { name: "Sweep results" });
  const rows = within(table).getAllByRole("row").slice(1);
  expect(rows).toHaveLength(4);
  expect(screen.getByTestId("point-hash-1")).toHaveTextContent("hash-2");
});

test("a metric toggle adds a chart", async () => {
  const user = userEvent.setup();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  const orders = screen.getByRole("button", { name: "Orders confirmed" });
  expect(orders).toHaveAttribute("aria-pressed", "false");
  await user.click(orders);
  expect(orders).toHaveAttribute("aria-pressed", "true");
  await runSweep(user);
  expect(screen.getAllByRole("img", { name: /by checkout · Replicas$/ })).toHaveLength(3);
});

test("an enum parameter charts bars, and two parameters chart a heatmap", async () => {
  const user = userEvent.setup();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  await user.click(screen.getByRole("button", { name: "Add parameter" }));
  await user.selectOptions(screen.getByLabelText("Parameter 1"), "box:checkout:idempotency");
  expect(screen.getByRole("checkbox", { name: "On" })).toBeChecked();
  expect(screen.getByText("2 points")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Add parameter" }));
  await user.selectOptions(screen.getByLabelText("Parameter 2"), "box:checkout:replicas");
  expect(screen.getByText("8 points")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Run sweep" }));
  await screen.findByText("Sweep finished: 8 points, 0 failed");
  expect(
    screen.getByRole("img", {
      name: "Oversold units by checkout · Idempotency keys and checkout · Replicas",
    }),
  ).toBeInTheDocument();
  expect(document.querySelectorAll("[data-cell]")).toHaveLength(16);
});

test("Open in workspace passes that point's request and label", async () => {
  const user = userEvent.setup();
  const onOpenPoint = vi.fn();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={onOpenPoint} />));
  await runSweep(user);
  await user.click(screen.getAllByRole("button", { name: "Open in workspace" })[2]);
  expect(onOpenPoint).toHaveBeenCalledWith(
    exp.getState().points[2].request,
    "checkout · Replicas = 3",
  );
  expect(replicasOf(onOpenPoint.mock.calls[0][0])).toBe(3);
});

test("results are marked stale when the design changes after the sweep", async () => {
  const user = userEvent.setup();
  const ws = createWorkspaceStore(presetDoc());
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />, ws));
  await runSweep(user);
  const stale = "The design changed after this sweep. These results describe the design as it was.";
  expect(screen.queryByText(stale)).toBeNull();
  act(() => ws.getState().setRequestField(["seed"], "000000000000002b"));
  expect(screen.getByText(stale)).toBeInTheDocument();
});

test("Export CSV downloads failcraft-sweep-naive-checkout-000000000000002a.csv", async () => {
  const user = userEvent.setup();
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  await runSweep(user);
  await user.click(screen.getByRole("button", { name: "Export CSV" }));
  expect(download).toHaveBeenCalledOnce();
  const [name, bytes, type] = vi.mocked(download).mock.calls[0];
  expect(name).toBe("failcraft-sweep-naive-checkout-000000000000002a.csv");
  expect(type).toBe("text/csv");
  const lines = new TextDecoder().decode(bytes).trim().split("\r\n");
  expect(lines).toHaveLength(5);
  expect(lines[0]).toMatch(/^checkout · Replicas,status,error,orders,/);
});

test("a running sweep survives a tab switch", async () => {
  const user = userEvent.setup();
  const { newClient, release } = fakes({ defer: true });
  exp = createExperimentStore({ newClient, hardwareConcurrency: () => 8 });
  const ws = createWorkspaceStore(presetDoc());
  const tab = () => <ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />;
  const view = render(withStore(tab(), ws));
  await addReplicas(user);
  const run = screen.getByRole("button", { name: "Run sweep" });
  await waitFor(() => expect(run).toBeEnabled());
  await user.click(run);
  expect(await screen.findByRole("button", { name: "Stop" })).toBeInTheDocument();
  expect(screen.getByText("0 of 4 points · 4 workers")).toBeInTheDocument();
  view.unmount();
  await act(release);
  render(withStore(tab(), ws));
  expect(await screen.findByText("Sweep finished: 4 points, 0 failed")).toBeInTheDocument();
  const table = screen.getByRole("table", { name: "Sweep results" });
  expect(within(table).getAllByRole("row").slice(1)).toHaveLength(4);
});

test("Stop cancels the sweep and keeps finished points", async () => {
  const user = userEvent.setup();
  const { newClient } = fakes({ defer: true });
  exp = createExperimentStore({ newClient, hardwareConcurrency: () => 8 });
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  await addReplicas(user);
  const run = screen.getByRole("button", { name: "Run sweep" });
  await waitFor(() => expect(run).toBeEnabled());
  await user.click(run);
  await user.click(await screen.findByRole("button", { name: "Stop" }));
  expect(await screen.findByText("Sweep stopped: 0 of 4 points")).toHaveAttribute("role", "status");
  expect(exp.getState().results).toEqual([undefined, undefined, undefined, undefined]);
});

test("a failed point shows its message and offers no Open in workspace", async () => {
  const user = userEvent.setup();
  const good = fakes().newClient;
  const newClient = (): EngineClient => {
    const c = good();
    return {
      ...c,
      run(req, ...rest) {
        if (replicasOf(req) !== 2) return c.run(req, ...rest);
        return { done: Promise.reject(new Error("engine exploded")), cancel: () => {} };
      },
    };
  };
  exp = createExperimentStore({ newClient, hardwareConcurrency: () => 8 });
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  await addReplicas(user);
  await user.click(screen.getByRole("button", { name: "Run sweep" }));
  expect(await screen.findByText("Sweep finished: 4 points, 1 failed")).toBeInTheDocument();
  expect(screen.getByText("engine exploded")).toBeVisible();
  expect(screen.getAllByRole("button", { name: "Open in workspace" })).toHaveLength(3);
});
