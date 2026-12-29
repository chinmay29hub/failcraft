import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import { GuideStrip, ResultHeadline } from "@/components/workspace/guide";
import { WorkspaceTabsContext } from "@/components/workspace/workspace";
import { WorkspaceProvider } from "@/components/workspace/workspace-provider";
import { defaultDoc } from "@/lib/workspace/load";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { fixtureRun, presetDoc } from "./fixtures";

afterEach(() => localStorage.clear());

const wrap = (ui: React.ReactNode) => (
  <WorkspaceProvider store={createWorkspaceStore(defaultDoc())}>
    <WorkspaceTabsContext.Provider value={{ tab: "workspace", setTab: () => {} }}>
      {ui}
    </WorkspaceTabsContext.Provider>
  </WorkspaceProvider>
);

test("with no run, the headline says how to start", () => {
  render(wrap(<ResultHeadline />));
  expect(screen.getByText("No results yet")).toBeVisible();
});

test("the guide lists three steps and stays dismissed", async () => {
  const user = userEvent.setup();
  const { unmount } = render(wrap(<GuideStrip onRun={() => {}} />));
  expect(await screen.findAllByRole("listitem")).toHaveLength(3);
  await user.click(screen.getByRole("button", { name: "Dismiss getting started" }));
  expect(screen.queryByTestId("guide")).toBeNull();
  unmount();
  render(wrap(<GuideStrip onRun={() => {}} />));
  expect(screen.queryByTestId("guide")).toBeNull();
});

const fixture = fixtureRun(presetDoc());
const failing = () => {
  const store = createWorkspaceStore(presetDoc());
  store.getState().loadRun(presetDoc(), fixture.summary, fixture.buckets, "r1");
  return store;
};
const wrapWith = (store: ReturnType<typeof failing>, ui: React.ReactNode) => (
  <WorkspaceProvider store={store}>
    <WorkspaceTabsContext.Provider value={{ tab: "workspace", setTab: () => {} }}>
      {ui}
    </WorkspaceTabsContext.Provider>
  </WorkspaceProvider>
);

test("an edit greys the verdict and offers Run; a failing oversell offers the fix", async () => {
  const user = userEvent.setup();
  const store = failing();
  const onTryFix = vi.fn();
  const onRun = vi.fn();
  render(wrapWith(store, <ResultHeadline onRun={onRun} onTryFix={onTryFix} />));
  await user.click(screen.getByRole("button", { name: /Try the fix/ }));
  expect(onTryFix).toHaveBeenCalledWith("04-conditional-update");
  act(() => store.getState().setRequestField(["seed"], "00000000000000ff"));
  expect(screen.getByRole("status")).toHaveTextContent("Edited. Re-run");
  await user.click(screen.getByRole("button", { name: "Run" }));
  expect(onRun).toHaveBeenCalled();
});

test("partway through playback the headline says Running, not the verdict", () => {
  const store = failing();
  act(() => {
    store.setState({
      playback: { t_ns: 0, playing: true, speed: 1 },
    });
  });
  render(wrapWith(store, <ResultHeadline />));
  expect(screen.getByRole("status")).toHaveTextContent("Replaying the run");
});

test("step 3 does not tick from opening Compare with no runs", async () => {
  render(
    <WorkspaceProvider store={createWorkspaceStore(defaultDoc())}>
      <WorkspaceTabsContext.Provider value={{ tab: "workspace", setTab: () => {}, compared: true }}>
        <GuideStrip onRun={() => {}} />
      </WorkspaceTabsContext.Provider>
    </WorkspaceProvider>,
  );
  expect(await screen.findAllByRole("listitem")).toHaveLength(3);
  expect(screen.queryByText("(done)")).toBeNull();
});

test("opening on another preset does not tick step 2; the first open step is marked next", async () => {
  render(wrapWith(createWorkspaceStore(presetDoc()), <GuideStrip onRun={() => {}} />));
  expect(await screen.findAllByRole("listitem")).toHaveLength(3);
  expect(screen.queryByText("(done)")).toBeNull();
  expect(screen.getByText("(next step)")).toBeInTheDocument();
});

test("progress survives the strip unmounting (tab switch)", async () => {
  const store = failing();
  const guide = { ranPresets: [] as string[], doneRuns: [] as string[] };
  const ui = (
    <WorkspaceProvider store={store}>
      <WorkspaceTabsContext.Provider value={{ tab: "workspace", setTab: () => {}, guide }}>
        <GuideStrip onRun={() => {}} />
      </WorkspaceTabsContext.Provider>
    </WorkspaceProvider>
  );
  const first = render(ui);
  await screen.findAllByRole("listitem");
  expect(guide.doneRuns).toHaveLength(1);
  first.unmount();
  render(ui);
  await screen.findAllByRole("listitem");
  expect(guide.doneRuns).toHaveLength(1);
  expect(screen.getAllByText("(done)").length).toBeGreaterThan(0);
});

test("Show where it broke seeks to the first violation, pauses and focuses the events", async () => {
  const user = userEvent.setup();
  const store = failing();
  act(() => {
    store.getState().seek(0);
    store.getState().play();
    store.getState().setFocus(null);
  });
  // Paused at 0 the verdict still shows, so the button is there.
  act(() => store.getState().pause());
  render(wrapWith(store, <ResultHeadline />));
  await user.click(screen.getByRole("button", { name: "Show where it broke" }));
  expect(store.getState()).toMatchObject({
    focus: { check: "oversold", group: 0 },
    playback: { t_ns: 2_406_377_000, playing: false },
  });
});

test("a check with no timestamp says so instead of staying silent", async () => {
  const user = userEvent.setup();
  const store = failing();
  act(() => {
    const p = store.getState().run.parsed;
    if (!p) throw new Error("no parsed run");
    store.setState({
      run: {
        ...store.getState().run,
        parsed: { ...p, checks: p.checks.map((c) => ({ ...c, witnesses: [] })) },
      },
    });
  });
  render(wrapWith(store, <ResultHeadline />));
  await user.click(screen.getByRole("button", { name: "Show where it broke" }));
  expect(screen.getByText(/no single moment to jump to/)).toBeVisible();
});

test("correct but slow: the headline counts the latency warning", () => {
  const doc = presetDoc();
  const store = createWorkspaceStore(doc);
  const summary = {
    ...fixture.summary,
    sim_summary: {
      ...(fixture.summary.sim_summary as object),
      checks: [{ id: "oversold", status: "pass", value: 0, witnesses: [] }],
    },
  };
  store.getState().loadRun(doc, summary as typeof fixture.summary, fixture.buckets, "r1");
  render(wrapWith(store, <ResultHeadline />));
  expect(screen.getByRole("status")).toHaveTextContent(
    "PASS Correct, with 1 warning: latency p99 992ms over the 500ms target.",
  );
});
