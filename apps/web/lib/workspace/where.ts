import type { CheckId } from "@failcraft/schema-ts";
import { violationMarkers } from "@failcraft/sim-flashsale-ui";
import type { StoreApi } from "zustand";
import type { WorkspaceState } from "./store";

/**
 * Moves the playhead to the check's first violation, pauses, and points the events panel at it.
 * False when the check names no timestamped witness (a summary-only check).
 */
export function showWhereItBroke(store: StoreApi<WorkspaceState>, check: CheckId): boolean {
  const { run, seek, pause, setFocus } = store.getState();
  const m = run.parsed && violationMarkers(run.parsed).find((x) => x.check === check);
  if (!m) return false;
  pause();
  seek(m.t_ns);
  setFocus({ check, group: m.group });
  return true;
}
