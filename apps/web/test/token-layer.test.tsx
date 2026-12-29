import { render, screen, waitFor } from "@testing-library/react";
import { ReactFlowProvider } from "@xyflow/react";
import { expect, test, vi } from "vitest";
import TokenLayer from "@/components/workspace/canvas/token-layer";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { framesBuffer, presetDoc, withStore } from "./fixtures";

vi.mock("pixi.js", () => ({
  Application: class {
    init() {
      return Promise.reject(new Error("no webgl"));
    }
  },
}));
vi.mock("pixi.js/unsafe-eval", () => ({}));

function storeWithTokens() {
  const store = createWorkspaceStore(presetDoc());
  store.getState().runStarted(store.getState().doc.request, "r1");
  store.getState().runFrames(framesBuffer([[0, 1, 0, 0]]), "r1");
  return store;
}

test("when Pixi fails to start, the layer marks itself unavailable and nothing throws", async () => {
  const info = vi.spyOn(console, "info").mockImplementation(() => {});
  const onState = vi.fn();
  render(
    withStore(
      <ReactFlowProvider>
        <TokenLayer onState={onState} />
      </ReactFlowProvider>,
      storeWithTokens(),
    ),
  );
  const layer = screen.getByTestId("token-layer");
  expect(layer).toHaveAttribute("aria-hidden", "true");
  await waitFor(() => expect(layer).toHaveAttribute("data-state", "unavailable"));
  expect(info).toHaveBeenCalledTimes(1);
  await waitFor(() => expect(onState).toHaveBeenLastCalledWith("unavailable"));
  info.mockRestore();
});
