"use client";

import { SIM_ID } from "@failcraft/sim-flashsale-ui";
import { type ReactNode, useCallback, useEffect, useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { useConfirm } from "@/components/workspace/confirm";
import { ImportButton } from "@/components/workspace/import-button";
import { useWorkspace, useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { checkName, type WorkspaceDoc } from "@/lib/workspace/doc";
import { download, encodeFile, exportName, toDesignFile } from "@/lib/workspace/files";
import {
  type DesignRecord,
  deleteDesign,
  listDesigns,
  renameDesign,
} from "@/lib/workspace/storage";
import { relativeTime } from "@/lib/workspace/time";

/** `id: null` is the open design, which renames through the store (autosave writes it). */
type Editing = { id: string | null; name: string; draft: string; error?: string } | null;

const message = (e: unknown) => (e instanceof Error ? e.message : String(e));
const H3 = "mb-2 text-xs font-medium text-gray-900";

const downloadDoc = async (doc: WorkspaceDoc) =>
  download(
    exportName(doc.name, "design"),
    await encodeFile(toDesignFile(doc), false),
    "application/json",
  );

export function DesignsDialog({
  open,
  onOpenChange,
  onOpen,
  onOpenDesign,
}: {
  open: boolean;
  onOpenChange(open: boolean): void;
  onOpen(id: string): void;
  onOpenDesign(doc: WorkspaceDoc): void;
}) {
  const store = useWorkspaceStore();
  const { name, designId } = useWorkspace((s) => ({ name: s.doc.name, designId: s.designId }));
  const [designs, setDesigns] = useState<DesignRecord[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [editing, setEditing] = useState<Editing>(null);
  const input = useRef<HTMLInputElement>(null);

  const fail = useCallback(
    (e: unknown) => setError(`Designs can't be saved in this browser: ${message(e)}`),
    [],
  );
  const load = useCallback(() => {
    listDesigns(SIM_ID).then(setDesigns, fail);
  }, [fail]);
  useEffect(() => {
    if (!open) return;
    setEditing(null);
    setError(null);
    setDesigns(null);
    load();
  }, [open, load]);
  const editingKey = editing && (editing.id ?? "");
  useEffect(() => {
    if (editingKey !== null) input.current?.focus();
  }, [editingKey]);

  const saveName = async () => {
    if (!editing) return;
    const r = checkName(editing.draft);
    if (!r.ok) return setEditing({ ...editing, error: r.reason });
    setEditing(null);
    if (editing.id === null) return store.getState().rename(r.name);
    try {
      await renameDesign(editing.id, r.name);
      load();
    } catch (e) {
      fail(e);
    }
  };

  const { ask, dialog: confirmDialog } = useConfirm();
  const remove = async (id: string, label: string) => {
    if (!(await ask(`Delete "${label}" from this browser?`))) return;
    const isOpen = id === designId;
    try {
      // Forget first, so a pending autosave finds nothing to save.
      if (isOpen) store.getState().forgetDesign();
      await deleteDesign(id);
    } catch (e) {
      return fail(e);
    }
    if (!isOpen) return load();
    history.replaceState(history.state, "", location.pathname);
    store.getState().setNotice({
      tone: "info",
      text: `Deleted "${label}" from this browser. It stays open here; edit it to save it again.`,
    });
    // Close, so the notice on the page is what the reader sees next.
    onOpenChange(false);
  };

  const row = (id: string | null, label: string, when: string | null, actions: ReactNode) => (
    <li key={id ?? ""} className="py-3">
      {editing && editing.id === id ? (
        <form
          className="grid gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            saveName();
          }}
        >
          <div className="flex gap-2">
            <input
              ref={input}
              type="text"
              autoComplete="off"
              spellCheck={false}
              aria-label={`New name for "${editing.name}"`}
              aria-invalid={editing.error ? true : undefined}
              aria-describedby={editing.error ? "rename-error" : undefined}
              value={editing.draft}
              onChange={(e) => setEditing({ ...editing, draft: e.target.value, error: undefined })}
              className="h-8 min-w-0 flex-1 rounded-md bg-bg-100 px-2.5 text-sm shadow-[var(--line)]"
            />
            <Button type="submit" size="sm">
              Save
            </Button>
            <Button type="button" variant="ghost" size="sm" onClick={() => setEditing(null)}>
              Cancel
            </Button>
          </div>
          {editing.error && (
            <p id="rename-error" role="alert" className="text-sm text-red">
              {editing.error}
            </p>
          )}
        </form>
      ) : (
        <>
          <div className="flex items-baseline justify-between gap-4">
            <span className="truncate text-sm font-medium">{label}</span>
            {when && <span className="shrink-0 text-xs text-gray-900">{when}</span>}
          </div>
          <div className="mt-2 flex flex-wrap gap-2">{actions}</div>
        </>
      )}
    </li>
  );

  const renameButton = (id: string | null, label: string) => (
    <Button
      variant="outline"
      size="sm"
      aria-label={`Rename ${label}`}
      onClick={() => setEditing({ id, name: label, draft: label })}
    >
      Rename
    </Button>
  );
  const deleteButton = (id: string, label: string) => (
    <Button
      variant="outline"
      size="sm"
      className="text-red hover:bg-red-bg"
      aria-label={`Delete ${label}`}
      onClick={() => remove(id, label)}
    >
      Delete
    </Button>
  );
  const downloadButton = (label: string, doc: () => WorkspaceDoc) => (
    <Button
      variant="outline"
      size="sm"
      aria-label={`Download design file ${label}`}
      onClick={() => downloadDoc(doc()).catch(fail)}
    >
      Download design file
    </Button>
  );

  const saved = designs?.filter((d) => d.id !== designId) ?? [];

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        onEscapeKeyDown={(e) => {
          // Escape leaves a rename, not the dialog.
          if (editing) {
            e.preventDefault();
            setEditing(null);
          }
        }}
      >
        <DialogHeader>
          <DialogTitle>Your designs</DialogTitle>
          <DialogDescription>
            Designs are saved automatically in this browser only. Download one to keep a backup or
            open it in another browser; clearing site data deletes them.
          </DialogDescription>
        </DialogHeader>
        {confirmDialog}
        {error && (
          <p role="alert" className="text-sm text-red">
            {error}
          </p>
        )}
        <section aria-labelledby="designs-open-now">
          <h3 id="designs-open-now" className={H3}>
            Open now
          </h3>
          <ul>
            {row(
              null,
              name,
              null,
              <>
                {renameButton(null, name)}
                {downloadButton(name, () => store.getState().doc)}
                {designId && deleteButton(designId, name)}
              </>,
            )}
          </ul>
        </section>
        <section aria-labelledby="designs-saved">
          <h3 id="designs-saved" className={H3}>
            Saved in this browser
          </h3>
          {designs !== null && saved.length === 0 && (
            <p className="text-sm text-gray-900">No other designs are saved in this browser.</p>
          )}
          <ul className="max-h-[40vh] divide-y divide-gray-300 overflow-y-auto">
            {saved.map((d) =>
              row(
                d.id,
                d.name,
                relativeTime(d.updatedAt),
                <>
                  <Button
                    variant="outline"
                    size="sm"
                    aria-label={`Open ${d.name}`}
                    onClick={() => {
                      onOpen(d.id);
                      onOpenChange(false);
                    }}
                  >
                    Open
                  </Button>
                  {renameButton(d.id, d.name)}
                  {downloadButton(d.name, () => d.doc)}
                  {deleteButton(d.id, d.name)}
                </>,
              ),
            )}
          </ul>
        </section>
        <div className="border-t pt-4">
          <ImportButton
            label="Import file"
            accept="design"
            onImported={(i) => {
              if (i.kind !== "design") return;
              onOpenDesign(i.doc);
              onOpenChange(false);
            }}
          />
        </div>
      </DialogContent>
    </Dialog>
  );
}
