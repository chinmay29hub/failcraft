import { SIM_ID } from "@failcraft/sim-flashsale-ui";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import { DesignsDialog } from "@/components/workspace/designs-dialog";
import type { WorkspaceDoc } from "@/lib/workspace/doc";
import { encodeFile, toRunFile } from "@/lib/workspace/files";
import { getDesign, saveDesign } from "@/lib/workspace/storage";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { presetDoc, runRecord, wipeStorage, withStore } from "./fixtures";

beforeEach(wipeStorage);
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  history.replaceState(null, "", "/");
});

const doc = presetDoc();
const save = (id: string, name: string, d: WorkspaceDoc = doc) =>
  saveDesign({ id, sim: SIM_ID, name, doc: { ...d, name }, createdAt: 1, updatedAt: Date.now() });

function setup(designId?: string) {
  const store = createWorkspaceStore(doc);
  if (designId) store.getState().loadDoc(doc, { designId });
  render(
    withStore(
      <DesignsDialog open onOpenChange={vi.fn()} onOpen={vi.fn()} onOpenDesign={vi.fn()} />,
      store,
    ),
  );
  return { store, user: userEvent.setup() };
}

// First in the file: storage caches its opened database once a test has opened it.
test("storage unavailable shows one message", async () => {
  vi.stubGlobal("indexedDB", undefined);
  setup();
  const alert = await screen.findByRole("alert");
  expect(alert).toHaveTextContent(
    "Designs can't be saved in this browser: IndexedDB is not available",
  );
  expect(screen.getAllByRole("alert")).toHaveLength(1);
});

test("renaming the open design updates the title and marks it for autosave", async () => {
  await save("open", doc.name);
  const { store, user } = setup("open");
  await screen.findByText("No other designs are saved in this browser.");
  // The open design is not listed twice.
  expect(screen.getAllByRole("button", { name: /^Rename/ })).toHaveLength(1);
  await user.click(screen.getByRole("button", { name: `Rename ${doc.name}` }));
  const input = screen.getByLabelText(`New name for "${doc.name}"`);
  await user.clear(input);
  await user.type(input, "new{Enter}");
  expect(store.getState().doc.name).toBe("new");
  expect(store.getState().dirty).toBe(true);
  expect(screen.queryByLabelText(/^New name for/)).not.toBeInTheDocument();
});

test("renaming a saved design updates storage", async () => {
  await save("s1", "saved one");
  const { store, user } = setup();
  await user.click(await screen.findByRole("button", { name: "Rename saved one" }));
  const input = screen.getByLabelText('New name for "saved one"');
  await user.clear(input);
  await user.type(input, " new ");
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("button", { name: "Rename new" })).toBeVisible();
  const rec = await getDesign("s1");
  expect(rec?.name).toBe("new");
  expect(rec?.doc.name).toBe("new");
  expect(store.getState().dirty).toBe(false);
});

test("an empty or too long name shows the reason and saves nothing", async () => {
  await save("s1", "saved one");
  const { store, user } = setup();
  await user.click(await screen.findByRole("button", { name: "Rename saved one" }));
  const input = screen.getByLabelText('New name for "saved one"');
  await user.clear(input);
  await user.type(input, "   {Enter}");
  expect(await screen.findByRole("alert")).toHaveTextContent("Name can't be empty.");
  await user.clear(input);
  await user.click(input);
  await user.paste("x".repeat(201));
  await user.click(screen.getByRole("button", { name: "Save" }));
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "Name can't be longer than 200 characters.",
  );
  expect((await getDesign("s1"))?.name).toBe("saved one");
  await user.click(screen.getByRole("button", { name: "Cancel" }));
  expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  expect(store.getState().dirty).toBe(false);
});

test("Escape cancels a rename without closing the dialog", async () => {
  await save("s1", "saved one");
  const { user } = setup();
  await user.click(await screen.findByRole("button", { name: "Rename saved one" }));
  await user.type(screen.getByLabelText('New name for "saved one"'), "x{Escape}");
  expect(screen.queryByLabelText(/^New name for/)).not.toBeInTheDocument();
  expect(screen.getByRole("dialog")).toBeVisible();
  expect((await getDesign("s1"))?.name).toBe("saved one");
});

test("deleting a saved design removes it from the list", async () => {
  await save("s1", "saved one");
  await save("s2", "saved two");
  const { user } = setup();
  await user.click(await screen.findByRole("button", { name: "Delete saved one" }));
  const confirm = await screen.findByRole("dialog", { name: "Delete?" });
  expect(confirm).toHaveTextContent('Delete "saved one" from this browser?');
  await user.click(within(confirm).getByRole("button", { name: "Cancel" }));
  expect(await getDesign("s1")).toBeDefined();
  await user.click(screen.getByRole("button", { name: "Delete saved one" }));
  await user.click(
    within(await screen.findByRole("dialog", { name: "Delete?" })).getByRole("button", {
      name: "Delete",
    }),
  );
  await waitFor(() => expect(screen.queryByText("saved one")).not.toBeInTheDocument());
  expect(screen.getByText("saved two")).toBeVisible();
  expect(await getDesign("s1")).toBeUndefined();
});

test("deleting the open design keeps it open and forgets its id", async () => {
  await save("open", doc.name);
  history.replaceState(null, "", "/#design=open");
  const { store, user } = setup("open");
  await user.click(await screen.findByRole("button", { name: `Delete ${doc.name}` }));
  await user.click(
    within(await screen.findByRole("dialog", { name: "Delete?" })).getByRole("button", {
      name: "Delete",
    }),
  );
  await waitFor(() =>
    expect(store.getState().notice).toEqual({
      tone: "info",
      text: `Deleted "${doc.name}" from this browser. It stays open here; edit it to save it again.`,
    }),
  );
  expect(store.getState()).toMatchObject({ designId: undefined, dirty: false });
  expect(store.getState().doc.name).toBe(doc.name);
  expect(await getDesign("open")).toBeUndefined();
  expect(location.hash).toBe("");
});

test("the open design has no Delete until it is saved", async () => {
  setup();
  await screen.findByText("No other designs are saved in this browser.");
  expect(screen.queryByRole("button", { name: /^Delete/ })).not.toBeInTheDocument();
  expect(screen.getByRole("button", { name: `Download design file ${doc.name}` })).toBeVisible();
});

test("a run file is refused here and opens nothing", async () => {
  const onOpenDesign = vi.fn();
  render(
    withStore(
      <DesignsDialog open onOpenChange={vi.fn()} onOpen={vi.fn()} onOpenDesign={onOpenDesign} />,
    ),
  );
  const bytes = await encodeFile(toRunFile(runRecord()), true);
  await userEvent.upload(
    document.querySelector("input[type=file]") as HTMLInputElement,
    new File([bytes as BlobPart], "r.failcraft-run.json.gz"),
  );
  expect(await screen.findByRole("alert")).toHaveTextContent(
    "This is a run file. Import it from the Runs tab.",
  );
  expect(onOpenDesign).not.toHaveBeenCalled();
});
