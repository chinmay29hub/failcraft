import type {
  BucketSnapshot,
  FlashSaleParams,
  RunMode,
  RunSummary,
  Scenario,
} from "@failcraft/schema-ts";
import {
  autoLayout,
  PRESETS,
  presetRequest,
  SCENARIO_SETUP,
  SCENARIOS,
  type ScenarioSetup,
  SIM_ID,
  validateParams,
} from "@failcraft/sim-flashsale-ui";
import { engineAvailable, unavailableEngineNotice } from "../engine";
import { ENGINE_VERSION } from "../engine-version.generated";
import { DocError, parseDoc, type WorkspaceDoc } from "./doc";
import type { FragmentState } from "./fragment";
import { decodeShare, ShareError } from "./share";
import {
  type DesignRecord,
  getDesign,
  getRun,
  modeOf,
  type RunRecord,
  recentDesigns,
} from "./storage";

export function docFromPreset(
  id: string,
  scenario?: Scenario,
  setup?: ScenarioSetup,
): WorkspaceDoc | undefined {
  const preset = PRESETS.find((p) => p.id === id);
  const request = presetRequest(id, scenario, setup);
  if (!preset || !request) return undefined;
  return reconcileScenario({
    v: 1,
    name: preset.name,
    preset: id,
    request,
    layout: autoLayout(preset.design),
  });
}

/**
 * Drops scenario parts the design cannot run: `scenario.bots` without a bots
 * box, and faults whose target role has no box in this design. The engine
 * rejects both, and a carried or saved scenario can outlive its boxes.
 * Fault kinds the target box does not support still surface as engine errors.
 */
export function reconcileScenario(doc: WorkspaceDoc): WorkspaceDoc {
  const p = params(doc);
  const scenario = { ...p.scenario };
  let changed = false;
  if (scenario.bots != null && !p.design.boxes.some((b) => b.kind === "bots")) {
    delete scenario.bots;
    changed = true;
  }
  if (scenario.faults?.length) {
    const played = new Set(p.design.links.map((l) => l.role));
    const faults = scenario.faults.filter((f) => f.target !== "http" && played.has(f.target));
    if (faults.length !== scenario.faults.length) {
      scenario.faults = faults;
      changed = true;
    }
  }
  if (!changed) return doc;
  return { ...doc, request: { ...doc.request, params: { ...p, scenario } } };
}

export function defaultDoc(): WorkspaceDoc {
  const doc = docFromPreset("01-naive-rmw");
  if (!doc) throw new Error("preset 01-naive-rmw is missing");
  return doc;
}

/** A typed view of `doc.request.params` (the request keeps it `unknown`). */
export const params = (doc: WorkspaceDoc): FlashSaleParams => doc.request.params as FlashSaleParams;

/** Adds `autoLayout` positions for boxes the layout lacks; never touches `request`. */
export function withLayout(doc: WorkspaceDoc): WorkspaceDoc {
  const { design } = params(doc);
  if (design.boxes.every((b) => b.id in doc.layout)) return doc;
  const auto = autoLayout(design);
  const layout = { ...doc.layout };
  for (const b of design.boxes) layout[b.id] ??= auto[b.id];
  return { ...doc, layout };
}

export interface LoadResult {
  doc: WorkspaceDoc;
  designId?: string;
  run?: { runId: string; summary: RunSummary; buckets: BucketSnapshot[]; mode?: RunMode };
  engineVersion?: string;
  notice?: { tone: "info" | "error"; text: string; action?: "rerun-current" };
}

export interface LoadDeps {
  getDesign(id: string): Promise<DesignRecord | undefined>;
  getRun(id: string): Promise<RunRecord | undefined>;
  recentDesigns(sim: string, limit: number): Promise<DesignRecord[]>;
  engineAvailable(version: string): Promise<boolean>;
}

// Arrows, so storage is touched only when called.
const DEPS: LoadDeps = {
  getDesign: (id) => getDesign(id),
  getRun: (id) => getRun(id),
  recentDesigns: (sim, n) => recentDesigns(sim, n),
  engineAvailable,
};

const fallback = (text: string): LoadResult => ({
  doc: defaultDoc(),
  notice: { tone: "error", text },
});

const SHARE_TEXT = {
  malformed: () => "This share link is damaged or incomplete.",
  too_large: () => "This share link is too large to open.",
  unsupported_version: () => "This share link was made by a newer version of Failcraft.",
  invalid: (m: string) => `This share link doesn't contain a valid FlashSale design: ${m}`,
};

const STALE_FORMAT = "A saved design could not be opened because its format changed.";

async function fromShare(payload: string, deps: LoadDeps): Promise<LoadResult> {
  try {
    const p = await decodeShare(payload, validateParams);
    const result: LoadResult = { doc: reconcileScenario(p.doc) };
    if (p.engine_version === ENGINE_VERSION) return result;
    if (!(await deps.engineAvailable(p.engine_version))) {
      return { ...result, notice: unavailableEngineNotice(p.engine_version) };
    }
    return {
      ...result,
      engineVersion: p.engine_version,
      notice: {
        tone: "info",
        text: `This link was made with engine ${p.engine_version}. It replays on that engine, so the results match the original.`,
      },
    };
  } catch (e) {
    const code = e instanceof ShareError ? e.code : "malformed";
    return fallback(SHARE_TEXT[code](e instanceof Error ? e.message : String(e)));
  }
}

function fromPreset(id: string, scenario: string | undefined): LoadResult {
  if (!PRESETS.some((p) => p.id === id)) return fallback(`Unknown preset "${id}".`);
  // `hasOwn`: a link may name "constructor"; only SCENARIOS' own keys are scenarios.
  const known = scenario === undefined || Object.hasOwn(SCENARIOS, scenario);
  const named = known && scenario !== undefined ? scenario : undefined;
  const doc = docFromPreset(
    id,
    named === undefined ? undefined : SCENARIOS[named],
    named === undefined ? undefined : SCENARIO_SETUP[named],
  );
  if (!doc) return fallback(`Unknown preset "${id}".`);
  return known
    ? { doc }
    : {
        doc,
        notice: {
          tone: "error",
          text: `Unknown scenario "${scenario}". Showing the default scenario.`,
        },
      };
}

/** Opens what the URL fragment names. Every failure opens the default preset with a notice. */
export async function loadFromFragment(
  state: FragmentState,
  deps: LoadDeps = DEPS,
): Promise<LoadResult> {
  switch (state.kind) {
    case "share":
      return fromShare(state.payload, deps);
    case "preset":
      return fromPreset(state.id, state.scenario);
    case "run": {
      const rec = await deps.getRun(state.id).catch(() => undefined);
      if (!rec) return fallback("That saved run no longer exists in this browser.");
      // The canvas replays modelled runs only; a measured run is compared, not replayed.
      if (modeOf(rec) === "real")
        return fallback(
          "A measured run can't be opened on the canvas. Compare it with other runs in the Compare tab.",
        );
      try {
        const doc = reconcileScenario(parseDoc(rec.doc, validateParams));
        return {
          doc,
          run: { runId: rec.id, summary: rec.summary, buckets: rec.buckets, mode: rec.mode },
        };
      } catch (e) {
        if (e instanceof DocError) return fallback(STALE_FORMAT);
        throw e;
      }
    }
    case "design": {
      const rec = await deps.getDesign(state.id).catch(() => undefined);
      if (!rec) return fallback("That saved design no longer exists in this browser.");
      return openDesign(rec);
    }
    case "none": {
      // Storage errors fall back silently: a first visit or a private window is not an error.
      const [rec] = await deps.recentDesigns(SIM_ID, 1).catch(() => []);
      return rec ? openDesign(rec) : { doc: defaultDoc() };
    }
  }
}

function openDesign(rec: DesignRecord): LoadResult {
  try {
    return { doc: reconcileScenario(parseDoc(rec.doc, validateParams)), designId: rec.id };
  } catch (e) {
    if (e instanceof DocError) return fallback(STALE_FORMAT);
    throw e;
  }
}
