import { renderHook } from "@testing-library/react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { useAutosave } from "@/lib/workspace/autosave";
import { getDesign, saveDesign } from "@/lib/workspace/storage";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { boxId, presetDoc } from "./fixtures";

vi.mock("@/lib/workspace/storage", () => ({ saveDesign: vi.fn(), getDesign: vi.fn() }));

const doc = presetDoc();
const buyers = boxId(doc, "buyers");

beforeEach(() => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
  vi.mocked(saveDesign).mockReset().mockResolvedValue();
  vi.mocked(getDesign).mockReset();
  history.replaceState(null, "", "/");
});
afterEach(() => vi.useRealTimers());

function setup() {
  const store = createWorkspaceStore(doc);
  const onUnavailable = vi.fn();
  const view = renderHook(() => useAutosave(store, { onUnavailable }));
  const edit = (x: number) => store.getState().moveBox(buyers, { x, y: 0 });
  const wait = (ms = 500) => vi.advanceTimersByTimeAsync(ms);
  return { store, onUnavailable, edit, wait, view };
}

test("autosave ignores an untouched preset", async () => {
  const { store, wait } = setup();
  await wait(5000);
  expect(saveDesign).not.toHaveBeenCalled();
  store.getState().loadDoc(presetDoc("02-select-for-update"));
  await wait(5000);
  expect(saveDesign).not.toHaveBeenCalled();
});

test("loading a doc cancels a save that an edit scheduled", async () => {
  const { store, edit, wait } = setup();
  edit(1);
  store.getState().loadDoc(presetDoc("02-select-for-update"));
  await wait();
  expect(saveDesign).not.toHaveBeenCalled();
});

test("the first edit creates a design and writes #design=<id>", async () => {
  const { store, edit, wait } = setup();
  edit(1);
  await wait(499);
  expect(saveDesign).not.toHaveBeenCalled();
  await wait(1);
  expect(saveDesign).toHaveBeenCalledTimes(1);
  const rec = vi.mocked(saveDesign).mock.calls[0][0];
  expect(rec).toMatchObject({ sim: "flashsale", name: doc.name, doc: store.getState().doc });
  expect(rec.id).toMatch(/^[0-9a-f-]{36}$/);
  expect(store.getState().designId).toBe(rec.id);
  expect(location.hash).toBe(`#design=${rec.id}`);
});

test("edits inside the delay make one save", async () => {
  const { edit, wait } = setup();
  edit(1);
  await wait(300);
  edit(2);
  await wait(300);
  expect(saveDesign).not.toHaveBeenCalled();
  await wait(200);
  expect(saveDesign).toHaveBeenCalledTimes(1);
});

test("later edits update the same record", async () => {
  const { edit, wait } = setup();
  edit(1);
  await wait();
  const first = vi.mocked(saveDesign).mock.calls[0][0];
  vi.mocked(getDesign).mockResolvedValue(first);
  edit(2);
  await wait();
  expect(saveDesign).toHaveBeenCalledTimes(2);
  const second = vi.mocked(saveDesign).mock.calls[1][0];
  expect(second.id).toBe(first.id);
  expect(second.createdAt).toBe(first.createdAt);
  expect(second.doc.layout[buyers]).toEqual({ x: 2, y: 0 });
});

test("a storage failure reports once and stops retrying", async () => {
  vi.mocked(saveDesign).mockRejectedValue(new Error("quota exceeded"));
  const { store, onUnavailable, edit, wait } = setup();
  edit(1);
  await wait();
  expect(onUnavailable).toHaveBeenCalledExactlyOnceWith("quota exceeded");
  edit(2);
  await wait();
  expect(saveDesign).toHaveBeenCalledTimes(1);
  expect(onUnavailable).toHaveBeenCalledTimes(1);
  expect(store.getState().designId).toBeUndefined();
});

test("a doc loaded while the first save is in flight keeps its own (absent) design id", async () => {
  let release = () => {};
  vi.mocked(saveDesign).mockImplementationOnce(
    () =>
      new Promise<void>((r) => {
        release = r;
      }),
  );
  const { store, edit, wait } = setup();
  edit(1);
  await wait();
  expect(saveDesign).toHaveBeenCalledTimes(1);
  store.getState().loadDoc(presetDoc("02-select-for-update"));
  release();
  await wait(0);
  expect(store.getState().designId).toBeUndefined();
  expect(location.hash).toBe("");
});

test("an edit inside the delay is saved on unmount, without touching the URL", async () => {
  const { edit, wait, view } = setup();
  edit(7);
  await wait(100);
  view.unmount();
  await wait(0);
  expect(saveDesign).toHaveBeenCalledTimes(1);
  expect(vi.mocked(saveDesign).mock.calls[0][0].doc.layout[buyers]).toEqual({ x: 7, y: 0 });
  expect(location.hash).toBe("");
});

test("a save in flight when the open design is deleted does not recreate it", async () => {
  let found = (_: undefined) => {};
  vi.mocked(getDesign).mockImplementationOnce(
    () =>
      new Promise((r) => {
        found = r;
      }),
  );
  const { store, edit, wait } = setup();
  store.getState().setDesignId("d1");
  edit(1);
  await wait();
  expect(getDesign).toHaveBeenCalledWith("d1");
  store.getState().forgetDesign();
  found(undefined);
  await wait(0);
  expect(saveDesign).not.toHaveBeenCalled();
});
