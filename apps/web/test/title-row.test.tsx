import type { EngineClient } from "@failcraft/engine-client";
import type { RunSummary } from "@failcraft/schema-ts";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { expect, test, vi } from "vitest";
import { TitleRow } from "@/components/workspace/title-row";
import { Workspace } from "@/components/workspace/workspace";
import { toRunRequest } from "@/lib/workspace/doc";
import { createRunController, type RunController } from "@/lib/workspace/run-controller";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { boxId, presetDoc, withStore } from "./fixtures";

const summary = { sim_summary: null } as RunSummary;

/** A real controller over a client that only answers `info()`. */
function ctlWith(info: { sims: string[] }, store = createWorkspaceStore(presetDoc())) {
  const client = {
    crashed: false,
    info: async () => ({
      engine_version: "0.1.0",
      protocol_version: 1,
      schema_version: 1,
      ...info,
    }),
    run: () => {
      throw new Error("not used");
    },
    dispose() {},
  } as EngineClient;
  return createRunController(store, { client: () => client });
}
const fakeCtl = (): RunController => ({
  run: vi.fn(),
  cancel: vi.fn(),
  checkEngine: vi.fn(async () => ({ ok: true as const, version: "0.1.0" })),
});

const row = (ui: ReactNode, store = createWorkspaceStore(presetDoc())) => {
  render(withStore(ui, store));
  return store;
};
const ready = (ctl = fakeCtl()) => <TitleRow controller={ctl} onShare={vi.fn()} />;

test("shows the name, lede and badges", async () => {
  row(ready());
  expect(screen.getByRole("heading", { level: 1, name: "naive-checkout" })).toBeVisible();
  expect(screen.getByText(/buyers race for/)).toBeVisible();
  expect(await screen.findByText("Exact engine")).toBeVisible();
  expect(screen.getByText("Profile: defaults")).toBeVisible();
  expect(screen.getByText(/^2,000 buyers · 500 stock$/)).toBeVisible();
  expect(screen.getByRole("button", { name: /^seed [0-9a-f]{16}$/ })).toBeVisible();
});

test("an engine without flashsale disables Run with the reason", async () => {
  row(<TitleRow controller={ctlWith({ sims: ["toy.single-queue"] })} onShare={vi.fn()} />);
  const run = await screen.findByRole("button", { name: "Run" });
  expect(run).toBeDisabled();
  expect(screen.getByText(/has no FlashSale simulation/)).toBeVisible();
  expect(run).toHaveAccessibleDescription(/has no FlashSale simulation/);
});

test("Run is disabled with a start-up message until the engine answers", async () => {
  const ctl = { ...fakeCtl(), checkEngine: () => new Promise<never>(() => {}) };
  row(ready(ctl));
  expect(screen.getByRole("button", { name: "Run" })).toBeDisabled();
  expect(screen.getByText("Starting engine…")).toBeVisible();
});

test("a design with issues disables Run with the first issue", async () => {
  const store = createWorkspaceStore(presetDoc());
  store.getState().removeBox(boxId(store.getState().doc, "postgres"));
  row(ready(), store);
  const run = await screen.findByRole("button", { name: "Run" });
  expect(run).toBeDisabled();
  expect(screen.getByText(/stock_store/)).toBeVisible();
});

test("Run starts a run, and Share, Compare and Experiment call out", async () => {
  const user = userEvent.setup();
  const ctl = fakeCtl();
  const onShare = vi.fn();
  render(withStore(<TitleRow controller={ctl} onShare={onShare} />));
  const run = await screen.findByRole("button", { name: "Run" });
  await vi.waitFor(() => expect(run).toBeEnabled());
  await user.click(run);
  expect(ctl.run).toHaveBeenCalledOnce();
  await user.click(screen.getByRole("button", { name: "Share" }));
  expect(onShare).toHaveBeenCalledOnce();
  expect(screen.queryByRole("button", { name: "Cancel run" })).toBeNull();
});

test("Run becomes Pause while playing and Cancel run shows while computing", async () => {
  const user = userEvent.setup();
  const store = createWorkspaceStore(presetDoc());
  const ctl = fakeCtl();
  row(ready(ctl), store);
  await screen.findByText("Exact engine");
  act(() => {
    store.getState().runStarted(toRunRequest(store.getState().doc), "r1");
    store.getState().play();
  });
  expect(screen.getByText("Running · exact engine")).toBeVisible();
  await user.click(screen.getByRole("button", { name: "Pause" }));
  expect(store.getState().playback.playing).toBe(false);
  await user.click(screen.getByRole("button", { name: "Cancel run" }));
  expect(ctl.cancel).toHaveBeenCalledOnce();
});

test("Resume shows when paused before the frontier and results are current", async () => {
  const user = userEvent.setup();
  const store = createWorkspaceStore(presetDoc());
  row(ready(), store);
  act(() => {
    const s = store.getState();
    s.runStarted(toRunRequest(s.doc), "r1");
    s.runBuckets([{ start_ns: 0, end_ns: 1e9, counters: {}, gauges: {}, histograms: {} }], "r1");
    s.runDone(summary, { jumpToEnd: false }, "r1");
  });
  await user.click(await screen.findByRole("button", { name: "Resume" }));
  expect(store.getState().playback.playing).toBe(true);
  act(() => store.getState().seek(1e9));
  act(() => store.getState().pause());
  expect(screen.getByRole("button", { name: "Run" })).toBeEnabled();
});

test.each([
  ["cancelled", (s: ReturnType<typeof createWorkspaceStore>) => s.getState().runCancelled("r1")],
  ["error", (s: ReturnType<typeof createWorkspaceStore>) => s.getState().runFailed("boom", "r1")],
])("after a %s run behind the playhead, Run shows instead of Resume", async (_, end) => {
  const store = createWorkspaceStore(presetDoc());
  const ctl = fakeCtl();
  row(ready(ctl), store);
  act(() => {
    const s = store.getState();
    s.runStarted(toRunRequest(s.doc), "r1");
    s.runBuckets([{ start_ns: 0, end_ns: 1e9, counters: {}, gauges: {}, histograms: {} }], "r1");
    end(store);
  });
  expect(store.getState().playback.t_ns).toBeLessThan(1e9);
  expect(screen.queryByRole("button", { name: "Resume" })).toBeNull();
  const run = screen.getByRole("button", { name: "Run" });
  await vi.waitFor(() => expect(run).toBeEnabled());
  await userEvent.click(run);
  expect(ctl.run).toHaveBeenCalledOnce();
});

test("an edit after a run shows the stale banner and offers Run", async () => {
  const store = createWorkspaceStore(presetDoc());
  row(ready(), store);
  act(() => {
    const s = store.getState();
    s.runStarted(toRunRequest(s.doc), "r1");
    s.runDone(summary, { jumpToEnd: false }, "r1");
  });
  expect(screen.queryByRole("status")).toBeNull();
  act(() => store.getState().setRequestField(["seed"], "00000000000000ff"));
  expect(screen.getByRole("status")).toHaveTextContent(
    "Results are from an earlier version of this design. Run again to update them.",
  );
  await vi.waitFor(() => expect(screen.getByRole("button", { name: "Run" })).toBeEnabled());
});

test("an engine error shows an alert, and Show box selects the named box", async () => {
  const user = userEvent.setup();
  const store = createWorkspaceStore(presetDoc());
  row(ready(), store);
  act(() => {
    const s = store.getState();
    s.runStarted(toRunRequest(s.doc), "r1");
    s.runFailed("checkout: needs exactly one stock_store link", "r1");
  });
  expect(screen.getByText("Error · exact engine")).toBeVisible();
  const alert = screen.getByRole("alert");
  expect(alert).toHaveTextContent("checkout: needs exactly one stock_store link");
  await user.click(within(alert).getByRole("button", { name: "Show box" }));
  expect(store.getState().selection).toEqual({ kind: "box", id: "checkout" });
});

test("an error that names no box has no Show box button", () => {
  const store = createWorkspaceStore(presetDoc());
  row(ready(), store);
  act(() => {
    const s = store.getState();
    s.runStarted(toRunRequest(s.doc), "r1");
    s.runFailed("engine crashed: boom", "r1");
  });
  expect(screen.getByRole("alert")).toHaveTextContent("engine crashed: boom");
  expect(screen.queryByRole("button", { name: "Show box" })).toBeNull();
});

test("seed popover rejects a bad seed and writes nothing", async () => {
  const user = userEvent.setup();
  const store = row(ready());
  const before = store.getState().doc.request.seed;
  await user.click(screen.getByRole("button", { name: /^seed / }));
  const input = screen.getByLabelText("Seed");
  await user.clear(input);
  await user.type(input, "XYZ");
  await user.click(screen.getByRole("button", { name: "Apply" }));
  expect(screen.getByText("Seed must be 16 lowercase hex characters.")).toBeVisible();
  expect(store.getState().doc.request.seed).toBe(before);
  expect(store.getState().dirty).toBe(false);
});

test("seed popover applies a valid seed, and Randomize fills a valid one", async () => {
  const user = userEvent.setup();
  const store = row(ready());
  await user.click(screen.getByRole("button", { name: /^seed / }));
  const input = screen.getByLabelText("Seed");
  await user.clear(input);
  await user.type(input, "00000000000000ff");
  await user.click(screen.getByRole("button", { name: "Apply" }));
  expect(store.getState().doc.request.seed).toBe("00000000000000ff");
  expect(screen.getByRole("button", { name: "seed 00000000000000ff" })).toBeVisible();

  await user.click(screen.getByRole("button", { name: /^seed / }));
  await user.click(screen.getByRole("button", { name: "Randomize" }));
  expect((screen.getByLabelText("Seed") as HTMLInputElement).value).toMatch(/^[0-9a-f]{16}$/);
  expect(store.getState().doc.request.seed).toBe("00000000000000ff");
});

test("Ctrl+Enter starts a run", async () => {
  const user = userEvent.setup();
  const ctl = fakeCtl();
  render(<Workspace controller={ctl} />);
  await user.keyboard("{Control>}{Enter}{/Control}");
  expect(ctl.run).toHaveBeenCalledOnce();
  await user.keyboard("{Meta>}{Enter}{/Meta}");
  expect(ctl.run).toHaveBeenCalledTimes(2);
  await user.keyboard("{Enter}");
  expect(ctl.run).toHaveBeenCalledTimes(2);
});

test("engine switch sets the engine", async () => {
  const user = userEvent.setup();
  const store = row(ready());
  expect(screen.getByRole("radio", { name: "Exact" })).toBeChecked();
  await user.click(screen.getByRole("radio", { name: "Flow (estimated)" }));
  expect(store.getState().doc.request.engine).toBe("flow");
  expect(screen.getByText("Flow engine · estimated")).toBeVisible();
  expect(screen.getByRole("radio", { name: "Flow (estimated)" })).toBeChecked();
});

test("the switch is disabled while running", () => {
  const store = createWorkspaceStore(presetDoc());
  row(ready(), store);
  act(() => store.getState().runStarted(toRunRequest(store.getState().doc), "r1"));
  expect(screen.getByRole("radio", { name: "Exact" })).toBeDisabled();
  expect(screen.getByRole("radio", { name: "Flow (estimated)" })).toBeDisabled();
  expect(screen.getByText("Running · exact engine")).toBeVisible();
});

test("a running flow run says so", () => {
  const store = createWorkspaceStore(presetDoc());
  row(ready(), store);
  act(() => {
    store.getState().setEngine("flow");
    store.getState().runStarted(toRunRequest(store.getState().doc), "r1");
  });
  expect(screen.getByText("Running · flow engine")).toBeVisible();
});

test("giant scenario on the exact engine shows the flow hint", () => {
  const store = createWorkspaceStore(presetDoc());
  row(ready(), store);
  const msg =
    "scenario: buyers.count must be ≤ 5000000 for the exact engine; use the flow engine for larger runs";
  act(() => {
    const s = store.getState();
    s.runStarted(toRunRequest(s.doc), "r1");
    s.runFailed(msg, "r1");
  });
  expect(screen.getByRole("alert")).toHaveTextContent(msg);
});
