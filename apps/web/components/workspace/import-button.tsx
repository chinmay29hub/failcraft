"use client";

import { useRef, useState } from "react";
import { Button } from "@/components/ui/button";
import { useWorkspaceStore } from "@/components/workspace/workspace-provider";
import { FileError, type Imported, readImport } from "@/lib/workspace/files";

/** Shown when a file of the other kind is chosen where only one kind is accepted. */
const WRONG_KIND = {
  run: "This is a design file. Open it from the Runs tab.",
  design: "This is a run file. Import it from the Runs tab.",
} as const;

/** Opens a file chooser, reads the file and hands what it holds to `onImported`. */
export function ImportButton({
  label,
  accept,
  onImported,
}: {
  label: string;
  /** Only this kind of file; absent accepts both. */
  accept?: "run" | "design";
  onImported(i: Imported): void | Promise<void>;
}) {
  const store = useWorkspaceStore();
  const input = useRef<HTMLInputElement>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const onChange = async (e: React.ChangeEvent<HTMLInputElement>) => {
    const file = e.currentTarget.files?.[0];
    // Reset so the same file can be chosen again.
    e.currentTarget.value = "";
    if (!file) return;
    setBusy(true);
    setError(null);
    try {
      const imported = await readImport(file, store.getState().doc);
      if (accept && imported.kind !== accept) setError(WRONG_KIND[accept]);
      else await onImported(imported);
    } catch (err) {
      setError(
        err instanceof FileError
          ? err.message
          : `Couldn't import this file: ${(err as Error).message}`,
      );
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="flex flex-wrap items-center gap-3">
      <Button variant="outline" disabled={busy} onClick={() => input.current?.click()}>
        {busy ? "Importing…" : label}
      </Button>
      <input
        ref={input}
        type="file"
        hidden
        tabIndex={-1}
        accept=".json,.gz,application/json,application/gzip"
        onChange={onChange}
      />
      {error && (
        <p role="alert" className="text-sm text-red">
          {error}
        </p>
      )}
    </div>
  );
}
