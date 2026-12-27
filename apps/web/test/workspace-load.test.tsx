import { act, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { Workspace } from "@/components/workspace/workspace";
import { ENGINE_VERSION } from "@/lib/engine-version.generated";
import type { RunController } from "@/lib/workspace/run-controller";
import { encodeShare } from "@/lib/workspace/share";
import { saveRun } from "@/lib/workspace/storage";
import { presetDoc, runRecord, wipeStorage } from "./fixtures";

const fakeCtl = (ok = true): RunController => ({
  run: vi.fn(),
  cancel: vi.fn(),
  checkEngine: vi.fn(async () =>
    ok
      ? { ok: true as const, version: ENGINE_VERSION }
      : { ok: false as const, reason: "no engine" },
  ),
});
const go = (hash: string) => {
  history.replaceState(null, "", hash || location.pathname);
};

beforeEach(wipeStorage);
afterEach(() => go(""));

test("a preset link opens the preset, shows a dismissible notice and does not auto-run", async () => {
  go("#preset=02-select-for-update&scenario=nope");
  const ctl = fakeCtl();
  render(<Workspace controller={ctl} />);
  expect(await screen.findByRole("alert")).toHaveTextContent('Unknown scenario "nope"');
  expect(await screen.findByRole("heading", { level: 1, name: "select-for-update" })).toBeVisible();
  await userEvent.click(screen.getByRole("button", { name: "Dismiss" }));
  expect(screen.queryByRole("alert")).toBeNull();
  expect(ctl.run).not.toHaveBeenCalled();
});

test("a share link auto-runs once the engine is ready, and hashchange opens the next link", async () => {
  const doc = presetDoc("04-conditional-update");
  const payload = await encodeShare({ v: 1, engine_version: ENGINE_VERSION, doc });
  go(`#d=${payload}`);
  const ctl = fakeCtl();
  render(<Workspace controller={ctl} />);
  expect(
    await screen.findByRole("heading", { level: 1, name: "conditional-update" }),
  ).toBeVisible();
  await waitFor(() => expect(ctl.run).toHaveBeenCalledOnce());

  go("#preset=03-optimistic-retry");
  act(() => {
    window.dispatchEvent(new HashChangeEvent("hashchange"));
  });
  expect(
    await screen.findByRole("heading", { level: 1, name: "optimistic-retries" }),
  ).toBeVisible();
  expect(ctl.cancel).toHaveBeenCalled();
  // Opening a preset by link also runs it, so results show at once.
  await waitFor(() => expect(ctl.run).toHaveBeenCalledTimes(2));
});

test("an unavailable share engine waits for an explicit rerun", async () => {
  go(`#d=${await encodeShare({ v: 1, engine_version: "0.0.1", doc: presetDoc() })}`);
  const ctl = fakeCtl();
  render(<Workspace controller={ctl} />);
  const rerun = await screen.findByRole("button", { name: "Re-run with the current engine" });
  expect(ctl.run).not.toHaveBeenCalled();
  await userEvent.click(rerun);
  expect(ctl.run).toHaveBeenCalledOnce();
  expect(screen.queryByRole("button", { name: "Re-run with the current engine" })).toBeNull();
});

test("unmounting the workspace cancels the run in flight", async () => {
  const ctl = fakeCtl();
  const view = render(<Workspace controller={ctl} />);
  await waitFor(() => expect(ctl.checkEngine).toHaveBeenCalled());
  expect(ctl.cancel).not.toHaveBeenCalled();
  view.unmount();
  expect(ctl.cancel).toHaveBeenCalledOnce();
});

test("opening a saved run cancels the run in flight", async () => {
  await saveRun(runRecord({ id: "saved", createdAt: Date.now() }));
  const user = userEvent.setup();
  const ctl = fakeCtl();
  render(<Workspace controller={ctl} />);
  await user.click(screen.getByRole("tab", { name: "Runs" }));
  const open = await screen.findByRole("button", { name: /^Open/ });
  vi.mocked(ctl.cancel).mockClear();
  await user.click(open);
  await waitFor(() => expect(location.hash).toBe("#run=saved"));
  expect(ctl.cancel).toHaveBeenCalled();
});

test("a share link does not auto-run when the engine is unavailable", async () => {
  go(`#d=${await encodeShare({ v: 1, engine_version: ENGINE_VERSION, doc: presetDoc() })}`);
  const ctl = fakeCtl(false);
  render(<Workspace controller={ctl} />);
  await waitFor(() => expect(ctl.checkEngine).toHaveBeenCalled());
  await new Promise((r) => setTimeout(r, 50));
  expect(ctl.run).not.toHaveBeenCalled();
});
