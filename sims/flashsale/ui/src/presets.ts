import type { BoxSpec, Design, RunRequest, Scenario } from "@failcraft/schema-ts";
import boxDefaultsFile from "../../../../testdata/flashsale/box-defaults.json";
import giantFile from "../../../../testdata/flashsale/giant.json";
import s01 from "../../../../testdata/flashsale/presets/01-naive-rmw.json";
import s02 from "../../../../testdata/flashsale/presets/02-select-for-update.json";
import s03 from "../../../../testdata/flashsale/presets/03-optimistic-retry.json";
import s04 from "../../../../testdata/flashsale/presets/04-conditional-update.json";
import s05 from "../../../../testdata/flashsale/presets/05-group-commit.json";
import s06 from "../../../../testdata/flashsale/presets/06-row-per-unit.json";
import s07 from "../../../../testdata/flashsale/presets/07-bucketed.json";
import s08 from "../../../../testdata/flashsale/presets/08-redis-queue.json";
import s09 from "../../../../testdata/flashsale/presets/09-waiting-room.json";
import s10 from "../../../../testdata/flashsale/presets/10-lottery.json";
import s11 from "../../../../testdata/flashsale/presets/11-k8s-hpa-spike.json";
import s12 from "../../../../testdata/flashsale/presets/12-k8s-rolling-headroom.json";
import s13 from "../../../../testdata/flashsale/presets/13-k8s-sidecar-limit.json";
import s14 from "../../../../testdata/flashsale/presets/14-k8s-replica-connections.json";
import s15 from "../../../../testdata/flashsale/presets/15-k8s-deploy-smaller.json";
import s16 from "../../../../testdata/flashsale/presets/16-k8s-liveness-db.json";
import s17 from "../../../../testdata/flashsale/presets/17-k8s-retry-amplification.json";
import alibaba from "../../../../testdata/flashsale/scenarios/alibaba-2012-mini.json";
import double112012 from "../../../../testdata/flashsale/scenarios/double11-2012.json";
import double11Peak from "../../../../testdata/flashsale/scenarios/double11-peak.json";
import double11Waves from "../../../../testdata/flashsale/scenarios/double11-waves.json";
import k8sFlashSpike from "../../../../testdata/flashsale/scenarios/k8s-flash-spike.json";
import k8sSteady from "../../../../testdata/flashsale/scenarios/k8s-steady.json";
import kylie2016 from "../../../../testdata/flashsale/scenarios/kylie-2016-mini.json";
import redisFailover from "../../../../testdata/flashsale/scenarios/redis-failover.json";
import reservationTtlDemo from "../../../../testdata/flashsale/scenarios/reservation-ttl-demo.json";
import snkrsDraw from "../../../../testdata/flashsale/scenarios/snkrs-draw-mini.json";
import type { BoxKind } from "./catalogue";
import { fmtCount } from "./format";

export const SIM_ID = "flashsale";
export const DEFAULT_SEED = "000000000000002a";
export const DEFAULT_DURATION_MS = 10_000;
export const RUN_OPTIONS = { bucket_ms: 100, max_events: 50_000_000 };

export const DEFAULT_SCENARIO = alibaba as Scenario;
/** Scenario ids a P4 deep link may carry in `&scenario=` (scenario file stems). */
export const SCENARIOS: Record<string, Scenario> = {
  "alibaba-2012-mini": DEFAULT_SCENARIO,
  "double11-peak": double11Peak as Scenario,
  "double11-2012": double112012 as Scenario,
  "double11-waves": double11Waves as Scenario,
  "redis-failover": redisFailover as Scenario,
  "reservation-ttl-demo": reservationTtlDemo as Scenario,
  "k8s-steady": k8sSteady as Scenario,
  "k8s-flash-spike": k8sFlashSpike as Scenario,
};

const withBuyerRetry = (s: Scenario): Scenario => ({
  ...s,
  buyers: {
    ...s.buyers,
    retry: { max_attempts: 3, backoff: { kind: "none" } },
  },
});

/** Above this many buyers the exact engine refuses the run (`MAX_BUYERS`), so the flow engine takes it. */
export const EXACT_MAX_BUYERS = 5_000_000;

export interface ScenarioSetup {
  design_patch: Record<string, unknown>;
  duration_ms: number;
  bucket_ms: number;
}

export interface GiantCase extends ScenarioSetup {
  id: string;
  title: string;
  teaches: string;
  preset: string;
  scenario: string;
}

export const GIANT: GiantCase[] = giantFile.cases;

/** What a giant scenario needs besides its buyers: a bigger fleet, and a longer, coarser run. */
export const SCENARIO_SETUP: Record<string, ScenarioSetup> = Object.fromEntries(
  GIANT.map(({ scenario, design_patch, duration_ms, bucket_ms }) => [
    scenario,
    { design_patch, duration_ms, bucket_ms },
  ]),
);

export const ENGINE_LABEL: Record<"exact" | "flow", string> = {
  exact: "Exact engine",
  flow: "Flow engine · estimated",
};

/** A clone of `v` with each JSON pointer in `patch` set to its value; throws if a parent is missing. */
export function applyPatch<T>(v: T, patch: Record<string, unknown>): T {
  const out = structuredClone(v);
  for (const [ptr, value] of Object.entries(patch)) {
    const keys = ptr
      .split("/")
      .slice(1)
      .map((k) => k.replaceAll("~1", "/").replaceAll("~0", "~"));
    const last = keys.pop();
    let node: unknown = out;
    for (const k of keys) node = node && typeof node === "object" ? (node as never)[k] : undefined;
    if (last === undefined || !node || typeof node !== "object") {
      throw new Error(`patch: unknown path ${ptr}`);
    }
    (node as Record<string, unknown>)[last] = value;
  }
  return out;
}

export interface Preset {
  id: string;
  name: string;
  story: string;
  design: Design;
  scenario?: Scenario;
  duration_ms?: number;
}

export const PRESETS: Preset[] = [
  {
    id: "01-naive-rmw",
    name: "naive-checkout",
    story:
      "Checkout reads stock, subtracts one, and writes it back: the same mistake that oversold Alibaba's 2012 sale.",
    design: s01 as Design,
  },
  {
    id: "02-select-for-update",
    name: "select-for-update",
    story:
      "Checkout locks the stock row with SELECT … FOR UPDATE. Nothing oversells, but every buyer queues on one row lock.",
    design: s02 as Design,
  },
  {
    id: "03-optimistic-retry",
    name: "optimistic-retries",
    story:
      "Checkout writes only if the row version is unchanged and retries when it loses the race. Correct, until the retries pile up.",
    design: s03 as Design,
  },
  {
    id: "04-conditional-update",
    name: "conditional-update",
    story:
      "One atomic UPDATE … WHERE stock >= 1 takes a unit or reports sold out. The simplest correct baseline.",
    design: s04 as Design,
  },
  {
    id: "05-group-commit",
    name: "group-commit",
    story: "Concurrent decrements batch through one single-writer group commit queue.",
    design: s05 as Design,
  },
  {
    id: "06-row-per-unit",
    name: "row-per-unit",
    story:
      "Each unit of inventory is its own row claimed with SKIP LOCKED to spread lock contention.",
    design: s06 as Design,
  },
  {
    id: "07-bucketed",
    name: "bucketed",
    story: "Stock is split across N independent row buckets so buyers probe disjoint rows.",
    design: s07 as Design,
  },
  {
    id: "08-redis-queue",
    name: "redis-queue",
    story:
      "Valkey reserves stock in memory while workers process orders asynchronously through a queue and outbox.",
    design: s08 as Design,
  },
  {
    id: "09-waiting-room",
    name: "waiting-room",
    story:
      "A waiting room admits buyers at a steady pace, so a sudden crowd queues at the edge instead of hammering checkout.",
    design: s09 as Design,
    scenario: kylie2016 as Scenario,
    duration_ms: 60_000,
  },
  {
    id: "10-lottery",
    name: "lottery",
    story:
      "A draw replaces the race: entries are filtered for bots, then winners get invite tokens to buy.",
    design: s10 as Design,
    scenario: snkrsDraw as Scenario,
    duration_ms: 60_000,
  },
  {
    id: "11-k8s-hpa-spike",
    name: "k8s-hpa-spike",
    story: "A flash spike hits before CPU HPA and 14-second pod startup can scale the fleet.",
    design: s11 as Design,
    scenario: k8sFlashSpike as Scenario,
    duration_ms: 240_000,
  },
  {
    id: "12-k8s-rolling-headroom",
    name: "k8s-rolling-headroom",
    story: "A rolling update trims ready pods just enough to overload a tightly packed deployment.",
    design: s12 as Design,
    scenario: k8sSteady as Scenario,
    duration_ms: 120_000,
  },
  {
    id: "13-k8s-sidecar-limit",
    name: "k8s-sidecar-limit",
    story:
      "A tight sidecar concurrency cap rejects requests while pod CPU stays below the HPA target.",
    design: s13 as Design,
    scenario: withBuyerRetry(k8sSteady as Scenario),
    duration_ms: 120_000,
  },
  {
    id: "14-k8s-replica-connections",
    name: "k8s-replica-connections",
    story:
      "Sixty scaled pods each keep pool connections open and exhaust Postgres max_connections.",
    design: s14 as Design,
    scenario: k8sSteady as Scenario,
    duration_ms: 60_000,
  },
  {
    id: "15-k8s-deploy-smaller",
    name: "k8s-deploy-smaller",
    story:
      "Rolling out a smaller desired count drops ready capacity sharply during the transition.",
    design: s15 as Design,
    scenario: k8sSteady as Scenario,
    duration_ms: 120_000,
  },
  {
    id: "16-k8s-liveness-db",
    name: "k8s-liveness-db",
    story: "A database liveness probe turns slow storage latency into a coordinated restart storm.",
    design: s16 as Design,
    scenario: k8sSteady as Scenario,
    duration_ms: 150_000,
  },
  {
    id: "17-k8s-retry-amplification",
    name: "k8s-retry-amplification",
    story:
      "Client, gateway, and service-mesh retries multiply backend load during a storage slowdown.",
    design: s17 as Design,
    scenario: withBuyerRetry(k8sSteady as Scenario),
    duration_ms: 90_000,
  },
];

export function presetRequest(
  id: string,
  scenario?: Scenario,
  setup?: ScenarioSetup,
): RunRequest | undefined {
  const p = PRESETS.find((x) => x.id === id);
  if (!p) return undefined;
  const effScenario = scenario ?? p.scenario ?? DEFAULT_SCENARIO;
  return structuredClone({
    schema_version: 1,
    sim: SIM_ID,
    engine: effScenario.buyers.count > EXACT_MAX_BUYERS ? "flow" : "exact",
    seed: DEFAULT_SEED,
    duration_ms: setup?.duration_ms ?? p.duration_ms ?? DEFAULT_DURATION_MS,
    params: {
      design: setup ? applyPatch(p.design, setup.design_patch) : p.design,
      scenario: effScenario,
    },
    options: setup ? { ...RUN_OPTIONS, bucket_ms: setup.bucket_ms } : RUN_OPTIONS,
  });
}

export function lede(s: Scenario, presetId?: string): string {
  const units = s.skus.reduce((n, k) => n + k.stock, 0);
  const head = `${fmtCount(s.buyers.count)} buyers race for ${fmtCount(units)} units.`;
  const story = PRESETS.find((p) => p.id === presetId)?.story;
  return story ? `${head} ${story}` : head;
}

const defaultsMap = boxDefaultsFile as Record<string, Record<string, unknown>>;

/** Defaults (minus `id` and `kind`): first matching preset in order, falling back to `box-defaults.json`. */
function baseBoxDefaults(kind: BoxKind): Record<string, unknown> {
  for (const p of PRESETS) {
    const box = p.design.boxes.find((b) => b.kind === kind);
    if (box) {
      const { id: _id, kind: _kind, ...rest } = structuredClone(box);
      return rest;
    }
  }
  return structuredClone(defaultsMap[kind] ?? {});
}

/** Overrides for presets/defaults whose values are tuned for one demo and bad as a blank starting point. */
const NEW_BOX_OVERRIDES: Partial<Record<BoxKind, (d: Record<string, unknown>) => void>> = {
  // Preset 13's cap of 1 silently drops most buyers on a fresh mesh.
  service_mesh: (d) =>
    Object.assign(d.sidecar as object, { max_concurrency: 1000, max_pending: 1000 }),
  // An entry window as long as the run puts the draw at the very end, so it sells nothing.
  lottery: (d) => {
    d.entry_window_ms = 2000;
  },
};

export function boxDefaults(kind: BoxKind): Record<string, unknown> {
  const d = baseBoxDefaults(kind);
  NEW_BOX_OVERRIDES[kind]?.(d);
  return d;
}

export function newBox(kind: BoxKind, taken: ReadonlySet<string>): BoxSpec {
  const base = kind.replaceAll("_", "-");
  let n = 1;
  while (taken.has(`${base}-${n}`)) n++;
  return { id: `${base}-${n}`, kind, ...boxDefaults(kind) } as BoxSpec;
}
