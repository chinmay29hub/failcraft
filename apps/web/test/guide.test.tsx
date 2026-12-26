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
  expect(screen.getByRole("status")).toHaveTextContent("Running the sale");
});

test("step 3 ticks once the Compare tab has been opened", async () => {
  render(
    <WorkspaceProvider store={createWorkspaceStore(defaultDoc())}>
      <WorkspaceTabsContext.Provider value={{ tab: "workspace", setTab: () => {}, compared: true }}>
        <GuideStrip onRun={() => {}} />
      </WorkspaceTabsContext.Provider>
    </WorkspaceProvider>,
  );
  expect(await screen.findByText("(done)")).toBeInTheDocument();
});
