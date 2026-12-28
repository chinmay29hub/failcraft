import { WORKSPACE_PATH } from "../site";

/** What a preset is for: a bug to see, a fix, a fix with a cost, or a re-enacted outage. */
export type PresetRole = "breaks" | "fixes" | "trade-off" | "incident";

export interface Preset {
  id: string;
  title: string;
  teaches: string;
  available: boolean;
  role: PresetRole;
  /** What a default run should show, in beginner words. Checked against the engine by hand: see presets.test.ts. */
  expect: string;
}

export const ROLE_LABEL: Record<PresetRole, string> = {
  breaks: "Broken baseline",
  fixes: "Fix",
  "trade-off": "Trade-off",
  incident: "Kubernetes incident",
};

/** Dropdown group titles, in display order. */
export const ROLE_GROUP: Record<PresetRole, string> = {
  breaks: "Broken baseline",
  fixes: "Fixes",
  "trade-off": "Trade-offs",
  incident: "Kubernetes incidents",
};

export const ROLE_ORDER: readonly PresetRole[] = ["breaks", "fixes", "trade-off", "incident"];

const INCIDENT_EXPECT =
  "Incident replay: the sale still ends with every check passing. The damage shows in the latency, rejected-request and pod charts instead.";

// Spec §7.2. Moves to `sims/flashsale/ui` once P3a creates that package.
export const PRESETS = [
  {
    id: "01-naive-rmw",
    title: "Naive read-modify-write",
    teaches: "Lost updates → oversell",
    available: true,
    role: "breaks",
    expect:
      "Starting point: this design is expected to fail so you can see the bug. Expect FAIL on Oversold.",
  },
  {
    id: "02-select-for-update",
    title: "SELECT … FOR UPDATE",
    teaches: "Correct, but throughput collapses as concurrency rises; connection pool exhaustion",
    available: true,
    role: "fixes",
    expect:
      "Fixes the oversell: expect every check to pass. It is slow, because buyers queue on one row.",
  },
  {
    id: "03-optimistic-retry",
    title: "Optimistic version column + retries",
    teaches: "Retry storms; jitter policies",
    available: true,
    role: "fixes",
    expect: "Fixes the oversell: expect every check to pass. Watch the retries pile up under load.",
  },
  {
    id: "04-conditional-update",
    title: "Conditional atomic UPDATE … WHERE stock >= q",
    teaches:
      "Simplest correct baseline. READ COMMITTED vs REPEATABLE READ (40001) on Postgres; MySQL differs",
    available: true,
    role: "fixes",
    expect: "The simplest correct fix: expect every check to pass.",
  },
  {
    id: "05-group-commit",
    title: "Hot-row group commit / single coalescing writer",
    teaches: "Batching N decrements into one",
    available: true,
    role: "fixes",
    expect: "The simplest correct fix: expect every check to pass.",
  },
  {
    id: "06-row-per-unit",
    title: "Row per unit + SKIP LOCKED + TTL reservations",
    teaches: "No single hot lock, ACID, no dual write",
    available: true,
    role: "fixes",
    expect: "Fixes the oversell: expect every check to pass.",
  },
  {
    id: "07-bucketed",
    title: "Bucketed / sharded stock",
    teaches: 'Parallelism; uneven drain → false "sold out"',
    available: true,
    role: "trade-off",
    expect:
      "Trade-off: never oversells, but some buyers are told sold out while stock remains in another bucket. Expect FAIL on Undersold.",
  },
  {
    id: "08-redis-queue",
    title: "Redis/Valkey Lua reservation + async order queue + outbox + reconciler",
    teaches: "Very fast; dual-write drift; failover loses confirmed writes",
    available: true,
    role: "trade-off",
    expect:
      "Trade-off: very fast, but the Valkey script queues during the spike, so buyers are told sold out while a returned unit is still waiting for its INCR. Expect FAIL on Undersold.",
  },
  {
    id: "09-waiting-room",
    title: "Edge admission / waiting room in front of #6 or #8",
    teaches: "Fairness modes; Shopify's random-polling unfairness vs the fair timestamp queue",
    available: true,
    role: "fixes",
    expect:
      "Adds an edge waiting room: expect it to flatten the checkout queue. Delete the Waiting room box and re-run to compare p99.",
  },
  {
    id: "10-lottery",
    title: "Lottery / draw + invite tokens + bot filter",
    teaches: "Decouples demand from inventory",
    available: true,
    role: "fixes",
    expect:
      "Replaces the race with a draw and a bot filter: expect fewer bot orders than without the filter. A few bot orders still get through, so Per-user limit can still FAIL.",
  },
  {
    id: "11-k8s-hpa-spike",
    title: "HPA versus a flash spike",
    teaches: "Autoscaling lead time: metric window + 15 s loop + pod startup",
    available: true,
    role: "incident",
    expect: INCIDENT_EXPECT,
  },
  {
    id: "12-k8s-rolling-headroom",
    title: "Rolling update at high utilisation",
    teaches: "A 25% unavailable rollout removes headroom",
    available: true,
    role: "incident",
    expect:
      "Incident replay: the 25% rollout drops capacity below demand at 30 s, so timeouts and rejected requests climb in the latency, error and pod charts.",
  },
  {
    id: "13-k8s-sidecar-limit",
    title: "Sidecar concurrency limit",
    teaches: "A limit the CPU autoscaler never sees",
    available: true,
    role: "incident",
    expect: INCIDENT_EXPECT,
  },
  {
    id: "14-k8s-replica-connections",
    title: "Sixty replicas, one database",
    teaches: "Connections multiply with replicas",
    available: true,
    role: "incident",
    expect: INCIDENT_EXPECT,
  },
  {
    id: "15-k8s-deploy-smaller",
    title: "New version smaller than the scaled old one",
    teaches: "A rollout that resets replicas shrinks capacity",
    available: true,
    role: "incident",
    expect: INCIDENT_EXPECT,
  },
  {
    id: "16-k8s-liveness-db",
    title: "Liveness probe that checks the database",
    teaches: "One DB hiccup restarts every pod",
    available: true,
    role: "incident",
    expect: INCIDENT_EXPECT,
  },
  {
    id: "17-k8s-retry-amplification",
    title: "Retries at every hop",
    teaches: "Gateway × mesh × client retries multiply load",
    available: true,
    role: "incident",
    expect: INCIDENT_EXPECT,
  },
] as const satisfies readonly Preset[];

export const CONTENT_PRESETS_BY_ID: ReadonlyMap<string, Preset> = new Map(
  PRESETS.map((p) => [p.id, p]),
);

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
