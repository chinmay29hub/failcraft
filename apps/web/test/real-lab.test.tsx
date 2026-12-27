import { act, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, test, vi } from "vitest";
import RealLab from "@/app/lab/real/page";

const mocks = vi.hoisted(() => ({ onWaiting: undefined as undefined | ((w: boolean) => void) }));

vi.mock("@failcraft/engine-client/real", () => ({
  createRealClient: () => ({
    session: async () => ({
      stack: {
        design_id: "d1",
        services: [],
        default_request: { params: { design: { boxes: [{ id: "b", kind: "buyers" }] } } },
      },
    }),
    run: (_r: unknown, _u: unknown, _f: unknown, onWaiting: (w: boolean) => void) => {
      mocks.onWaiting = onWaiting;
      return { done: new Promise(() => {}), cancel() {} };
    },
    dispose() {},
  }),
}));

test("shows 'the previous run is still stopping' while the start is retried, and hides it after", async () => {
  render(<RealLab />);
  const run = await screen.findByRole("button", { name: "Run" });
  await vi.waitFor(() => expect(run).toBeEnabled());
  await userEvent.setup().click(run);
  expect(screen.queryByTestId("stopping")).toBeNull();
  const w = mocks.onWaiting as (w: boolean) => void;
  await vi.waitFor(() => expect(w).toBeTypeOf("function"));
  act(() => w(true));
  expect(await screen.findByTestId("stopping")).toHaveTextContent(
    "The previous run is still stopping",
  );
  act(() => w(false));
  expect(screen.queryByTestId("stopping")).toBeNull();
});

test("without a CLI it shows the run-locally panel and keeps Run disabled", async () => {
  vi.resetModules();
  vi.doMock("@failcraft/engine-client/real", () => ({
    createRealClient: () => ({
      session: () => Promise.reject(new Error("Real mode runs from the failcraft CLI")),
      dispose() {},
    }),
  }));
  const { default: Lab } = await import("@/app/lab/real/page");
  render(<Lab />);
  expect(await screen.findByTestId("run-locally")).toHaveTextContent("failcraft up flashsale");
  expect(screen.getByRole("button", { name: "Run" })).toBeDisabled();
  expect(screen.getByRole("link", { name: /run-locally guide/ })).toHaveAttribute(
    "href",
    expect.stringMatching(/^\/docs\/run-locally\/?$/),
  );
});
