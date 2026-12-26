"use client";

import { SIM_ID } from "@failcraft/sim-flashsale-ui";
import { useEffect, useRef } from "react";
import type { StoreApi } from "zustand";
import { fragmentFor } from "./fragment";
import { getDesign, saveDesign } from "./storage";
import type { WorkspaceState } from "./store";

export interface AutosaveOptions {
  delayMs?: number;
  onUnavailable(message: string): void;
}

/**
 * Saves the doc, debounced, after an edit (a change to `doc` while `dirty`). The first save mints
 * the design id and writes `#design=<id>`. The first failure reports once and stops for the session.
 * Unmount saves an edit still waiting out the delay.
 */
export function useAutosave(store: StoreApi<WorkspaceState>, opts: AutosaveOptions): void {
  const latest = useRef(opts);
  latest.current = opts;

  useEffect(() => {
    let timer: ReturnType<typeof setTimeout> | undefined;
    let failed = false;
    let disposed = false;
    let loads = 0; // bumped by every load, so a save can tell its doc was replaced
    let queue: Promise<void> = Promise.resolve();

    const save = async () => {
      const s = store.getState();
      if (failed || !s.dirty) return;
      const gen = loads;
      const { doc } = s;
      const id = s.designId ?? crypto.randomUUID();
      const now = Date.now();
      try {
        const createdAt = s.designId ? ((await getDesign(id))?.createdAt ?? now) : now;
        // The open design was deleted (or replaced) while we read it: don't put it back.
        const after = store.getState();
        if (after.designId !== s.designId || !after.dirty) return;
        await saveDesign({ id, sim: SIM_ID, name: doc.name, doc, createdAt, updatedAt: now });
      } catch (e) {
        failed = true;
        if (!disposed) latest.current.onUnavailable(e instanceof Error ? e.message : String(e));
        return;
      }
      // A load while saving owns the store now (and, after unmount, the URL is another page's).
      if (!s.designId && gen === loads && !disposed) {
        store.getState().setDesignId(id);
        history.replaceState(history.state, "", fragmentFor({ kind: "design", id }));
      }
    };

    const unsubscribe = store.subscribe((s, prev) => {
      if (s.doc === prev.doc) return;
      if (!s.dirty) {
        loads++;
        clearTimeout(timer);
        timer = undefined;
        return;
      }
      if (failed) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        timer = undefined;
        queue = queue.then(save);
      }, latest.current.delayMs ?? 500);
    });
    return () => {
      unsubscribe();
      disposed = true;
      if (timer !== undefined) {
        clearTimeout(timer);
        queue = queue.then(save);
      }
    };
  }, [store]);
}
