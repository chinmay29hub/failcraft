import { WORKSPACE_PATH } from "../site";

export interface Preset {
  id: string;
  title: string;
  teaches: string;
  available: boolean;
}

// Spec §7.2. Moves to `sims/flashsale/ui` once P3a creates that package.
export const PRESETS = [
  {
    id: "01-naive-rmw",
    title: "Naive read-modify-write",
    teaches: "Lost updates → oversell",
    available: true,
  },
  {
    id: "02-select-for-update",
    title: "`SELECT … FOR UPDATE`",
    teaches: "Correct, but throughput collapses as concurrency rises; connection pool exhaustion",
    available: true,
  },
  {
    id: "03-optimistic-retry",
    title: "Optimistic version column + retries",
    teaches: "Retry storms; jitter policies",
    available: true,
  },
  {
    id: "04-conditional-update",
    title: "Conditional atomic `UPDATE … WHERE stock >= q`",
    teaches:
      "Simplest correct baseline. READ COMMITTED vs REPEATABLE READ (40001) on Postgres; MySQL differs",
    available: true,
  },
  {
    id: "05-group-commit",
    title: "Hot-row group commit / single coalescing writer",
    teaches: "Batching N decrements into one",
    available: false,
  },
  {
    id: "06-row-per-unit",
    title: "Row per unit + `SKIP LOCKED` + TTL reservations",
    teaches: "No single hot lock, ACID, no dual write",
    available: false,
  },
  {
    id: "07-bucketed",
    title: "Bucketed / sharded stock",
    teaches: 'Parallelism; uneven drain → false "sold out"',
    available: false,
  },
  {
    id: "08-redis-queue",
    title: "Redis/Valkey Lua reservation + async order queue + outbox + reconciler",
    teaches: "Very fast; dual-write drift; failover loses confirmed writes",
    available: false,
  },
  {
    id: "09-waiting-room",
    title: "Edge admission / waiting room in front of #6 or #8",
    teaches: "Fairness modes; Shopify's random-polling unfairness vs the fair timestamp queue",
    available: false,
  },
  {
    id: "10-lottery",
    title: "Lottery / draw + invite tokens + bot filter",
    teaches: "Decouples demand from inventory",
    available: false,
  },
] as const satisfies readonly Preset[];

export type PresetId = (typeof PRESETS)[number]["id"];
export const PRESET_IDS = PRESETS.map((p) => p.id) as [PresetId, ...PresetId[]];

export const presetById = (id: PresetId): Preset => PRESETS.find((p) => p.id === id) as Preset;

export function workspaceHref(
  id: PresetId,
  scenario: string | null,
  workspacePath: string | null = WORKSPACE_PATH,
): string | null {
  if (workspacePath === null || !presetById(id).available) return null;
  const q = new URLSearchParams({ preset: id });
  if (scenario) q.set("scenario", scenario);
  return `${workspacePath}#${q}`;
}
