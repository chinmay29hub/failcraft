import type { BoxKind } from "./catalogue";

export const STORE_CAPABILITIES: Partial<
  Record<BoxKind, { strategies: string[]; isolations: string[] }>
> = {
  postgres: {
    strategies: ["naive_rmw", "select_for_update", "optimistic", "conditional_update"],
    isolations: ["read_committed", "repeatable_read", "serializable"],
  },
};

export const supportedStrategies = (kind: BoxKind): string[] =>
  STORE_CAPABILITIES[kind]?.strategies ?? [];

export const supportedIsolations = (kind: BoxKind): string[] =>
  STORE_CAPABILITIES[kind]?.isolations ?? [];

export const STRATEGY_LABEL: Record<string, string> = {
  naive_rmw: "Naive read-modify-write",
  select_for_update: "SELECT … FOR UPDATE",
  optimistic: "Optimistic version + retries",
  conditional_update: "Conditional UPDATE",
};
