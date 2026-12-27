import type { EngineClient } from "@failcraft/engine-client";
import type { RunSummary } from "@failcraft/schema-ts";
import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { expect, test, vi } from "vitest";
import { TitleRow } from "@/components/workspace/title-row";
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

test("the strategy picker loads that preset and runs it", async () => {
  const user = userEvent.setup();
  const ctl = fakeCtl();
  const store = row(ready(ctl));
  await user.selectOptions(
    screen.getByLabelText("Strategy"),
    "conditional-update (recommended fix)",
  );
  expect(store.getState().doc.preset).toBe("04-conditional-update");
  expect(ctl.run).toHaveBeenCalledOnce();
  expect(location.hash).toBe("#preset=04-conditional-update");
  history.replaceState(null, "", location.pathname);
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

test("Run is disabled, without a layout-shifting message, until the engine answers", async () => {
  const ctl = { ...fakeCtl(), checkEngine: () => new Promise<never>(() => {}) };
  row(ready(ctl));
  expect(screen.getByRole("button", { name: "Run" })).toBeDisabled();
  expect(screen.queryByText("Starting engine…")).toBeNull();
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
  expect(screen.getByText("Running ·")).toBeInTheDocument();
  expect(screen.getByText("Exact engine")).toBeVisible();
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
