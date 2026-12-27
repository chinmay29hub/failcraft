"use client";

import { createContext, type ReactNode, useContext } from "react";
import { type StoreApi, useStore } from "zustand";
import { useShallow } from "zustand/react/shallow";
import type { WorkspaceState } from "@/lib/workspace/store";

const StoreContext = createContext<StoreApi<WorkspaceState> | null>(null);

export function WorkspaceProvider({
  store,
  children,
}: {
  store: StoreApi<WorkspaceState>;
  children: ReactNode;
}) {
  return <StoreContext.Provider value={store}>{children}</StoreContext.Provider>;
}

export function useWorkspaceStore(): StoreApi<WorkspaceState> {
  const store = useContext(StoreContext);
  if (!store) throw new Error("useWorkspaceStore must be used inside <WorkspaceProvider>");
  return store;
}

/** `useShallow` makes selectors that return objects or arrays stable. */
export function useWorkspace<T>(selector: (s: WorkspaceState) => T): T {
  return useStore(useWorkspaceStore(), useShallow(selector));
}
