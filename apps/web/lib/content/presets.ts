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
    title: "SELECT … FOR UPDATE",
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
    title: "Conditional atomic UPDATE … WHERE stock >= q",
    teaches:
      "Simplest correct baseline. READ COMMITTED vs REPEATABLE READ (40001) on Postgres; MySQL differs",
    available: true,
  },
  {
    id: "05-group-commit",
    title: "Hot-row group commit / single coalescing writer",
    teaches: "Batching N decrements into one",
    available: true,
  },
  {
    id: "06-row-per-unit",
    title: "Row per unit + SKIP LOCKED + TTL reservations",
    teaches: "No single hot lock, ACID, no dual write",
    available: true,
  },
  {
    id: "07-bucketed",
    title: "Bucketed / sharded stock",
    teaches: 'Parallelism; uneven drain → false "sold out"',
    available: true,
  },
  {
    id: "08-redis-queue",
    title: "Redis/Valkey Lua reservation + async order queue + outbox + reconciler",
    teaches: "Very fast; dual-write drift; failover loses confirmed writes",
    available: true,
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
  {
    id: "11-k8s-hpa-spike",
    title: "HPA versus a flash spike",
    teaches: "Autoscaling lead time: metric window + 15 s loop + pod startup",
    available: true,
  },
  {
    id: "12-k8s-rolling-headroom",
    title: "Rolling update at high utilisation",
    teaches: "A 25% unavailable rollout removes headroom",
    available: true,
  },
  {
    id: "13-k8s-sidecar-limit",
    title: "Sidecar concurrency limit",
    teaches: "A limit the CPU autoscaler never sees",
    available: true,
  },
  {
    id: "14-k8s-replica-connections",
    title: "Sixty replicas, one database",
    teaches: "Connections multiply with replicas",
    available: true,
  },
  {
    id: "15-k8s-deploy-smaller",
    title: "New version smaller than the scaled old one",
    teaches: "A rollout that resets replicas shrinks capacity",
    available: true,
  },
  {
    id: "16-k8s-liveness-db",
    title: "Liveness probe that checks the database",
    teaches: "One DB hiccup restarts every pod",
    available: true,
  },
  {
    id: "17-k8s-retry-amplification",
    title: "Retries at every hop",
    teaches: "Gateway × mesh × client retries multiply load",
    available: true,
  },
] as const satisfies readonly Preset[];

export type PresetId = (typeof PRESETS)[number]["id"];
export const PRESET_IDS = PRESETS.map((p) => p.id) as [PresetId, ...PresetId[]];

export const presetById = (id: PresetId): Preset => PRESETS.find((p) => p.id === id) as Preset;

export function workspaceHref(
  id: PresetId,
  scenario: string | null,
  workspacePath: string | null = WORKSPACE_PATH,
  autorun = false,
): string | null {
  if (workspacePath === null || !presetById(id).available) return null;
  const q = new URLSearchParams({ preset: id });
  if (scenario) q.set("scenario", scenario);
  if (autorun) q.set("autorun", "1");
  return `${workspacePath}#${q}`;
}
