import type { BoxSpec, Design, RunRequest, Scenario } from "@failcraft/schema-ts";
import giantFile from "../../../../testdata/flashsale/giant.json";
import s01 from "../../../../testdata/flashsale/presets/01-naive-rmw.json";
import s02 from "../../../../testdata/flashsale/presets/02-select-for-update.json";
import s03 from "../../../../testdata/flashsale/presets/03-optimistic-retry.json";
import s04 from "../../../../testdata/flashsale/presets/04-conditional-update.json";
import alibaba from "../../../../testdata/flashsale/scenarios/alibaba-2012-mini.json";
import double112012 from "../../../../testdata/flashsale/scenarios/double11-2012.json";
import double11Peak from "../../../../testdata/flashsale/scenarios/double11-peak.json";
import double11Waves from "../../../../testdata/flashsale/scenarios/double11-waves.json";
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
};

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
];

export function presetRequest(
  id: string,
  scenario: Scenario = DEFAULT_SCENARIO,
  setup?: ScenarioSetup,
): RunRequest | undefined {
  const p = PRESETS.find((x) => x.id === id);
  if (!p) return undefined;
  return structuredClone({
    schema_version: 1,
    sim: SIM_ID,
    engine: scenario.buyers.count > EXACT_MAX_BUYERS ? "flow" : "exact",
    seed: DEFAULT_SEED,
    duration_ms: setup?.duration_ms ?? DEFAULT_DURATION_MS,
    params: { design: setup ? applyPatch(p.design, setup.design_patch) : p.design, scenario },
    options: setup ? { ...RUN_OPTIONS, bucket_ms: setup.bucket_ms } : RUN_OPTIONS,
  });
}

export function lede(s: Scenario, presetId?: string): string {
  const units = s.skus.reduce((n, k) => n + k.stock, 0);
  const head = `${fmtCount(s.buyers.count)} buyers race for ${fmtCount(units)} units.`;
  const story = PRESETS.find((p) => p.id === presetId)?.story;
  return story ? `${head} ${story}` : head;
}

/** The config (minus `id` and `kind`) of the first box of that kind in preset 04, so no number is invented. */
export function boxDefaults(kind: BoxKind): Record<string, unknown> {
  const box = PRESETS[3].design.boxes.find((b) => b.kind === kind);
  if (!box) return {};
  const { id: _id, kind: _kind, ...rest } = structuredClone(box);
  return rest;
}

export function newBox(kind: BoxKind, taken: ReadonlySet<string>): BoxSpec {
  const stem = kind.replaceAll("_", "-");
  let n = 1;
  while (taken.has(`${stem}-${n}`)) n++;
  return { id: `${stem}-${n}`, ...boxDefaults(kind), kind } as BoxSpec;
}
