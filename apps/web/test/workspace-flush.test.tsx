import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test, vi } from "vitest";
import { Workspace } from "@/components/workspace/workspace";
import * as storage from "@/lib/workspace/storage";
import { wipeStorage } from "./fixtures";

const summary = {
  end_time_ns: 1,
  engine_version: "0.1.0",
  events_processed: 1,
  output_hash: "0".repeat(16),
  result_hash: "0".repeat(16),
  seed: "000000000000002a",
  sim: "flashsale",
  sim_summary: null,
  truncated: false,
};

vi.mock("@/lib/engine", async (orig) => ({
  ...(await orig<object>()),
  getEngineClient: () => ({
    crashed: false,
    info: async () => ({
      engine_version: "0.1.0",
      sims: ["flashsale"],
      protocol_version: 1,
      schema_version: 1,
    }),
    dispose() {},
    run: () => ({ done: Promise.resolve(summary), cancel() {} }),
  }),
}));

beforeEach(wipeStorage);

test("a finished run whose save failed is saved again when the page is hidden", async () => {
  const save = vi.spyOn(storage, "saveRun").mockRejectedValue(new Error("quota"));
  render(<Workspace />);
  const run = await screen.findByTitle("Run (Ctrl or Cmd + Enter)");
  await waitFor(() => expect(run).toBeEnabled());
  await userEvent.click(run);
  await waitFor(() => expect(save).toHaveBeenCalledTimes(1));
  const id = save.mock.calls[0][0].id;

  window.dispatchEvent(new Event("pagehide"));
  expect(save).toHaveBeenCalledTimes(2);
  expect(save.mock.calls[1][0].id).toBe(id);

  Object.defineProperty(document, "visibilityState", { value: "hidden", configurable: true });
  document.dispatchEvent(new Event("visibilitychange"));
  expect(save).toHaveBeenCalledTimes(3);
  expect(save.mock.calls[2][0].id).toBe(id);
  Object.defineProperty(document, "visibilityState", { value: "visible", configurable: true });
});
