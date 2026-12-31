import { Validator } from "@cfworker/json-schema";
import type { Design, Dist, Profile } from "@failcraft/schema-ts";
import profileSchema from "../../../../schema/generated/profile.schema.json";
import publishedProfile from "../../../../testdata/flashsale/profiles/published.json";
import { fmtDuration } from "./format";
import type { JsonSchema } from "./schema";

export class ProfileError extends Error {
  override name = "ProfileError";
}

const profileShape = structuredClone(profileSchema);
const [postgres] = profileShape.$defs.ComponentProfile.oneOf;
// Timing distributions are checked on the resulting design by validateParams.
Object.assign(postgres.properties, { stmt_time: {}, commit_time: {} });
const validator = new Validator(profileShape as JsonSchema, "2020-12", false);

const idPattern = /^[a-z0-9][a-z0-9-]{0,63}$/;
const timestampPattern = /^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})$/;

function isObject(v: unknown): v is Record<string, unknown> {
  return typeof v === "object" && v !== null && !Array.isArray(v);
}

/** First negative or non-finite number in a timing distribution, as `"mean_ns"`; the schema leaves these to validateParams. */
function badNumber(v: unknown, path = ""): string | undefined {
  if (typeof v === "number") return Number.isFinite(v) && v >= 0 ? undefined : path;
  if (!isObject(v)) return undefined;
  for (const [k, x] of Object.entries(v)) {
    const bad = badNumber(x, path ? `${path}.${k}` : k);
    if (bad) return bad;
  }
}

function quoted(v: unknown): string {
  return JSON.stringify(typeof v === "string" ? v : "");
}

export function parseProfile(v: unknown): Profile {
  if (!isObject(v)) throw new ProfileError("profile must be a JSON object");
  if (v.schema_version !== 1) {
    throw new ProfileError(
      `profile schema_version ${String(v.schema_version)} is not supported (want 1)`,
    );
  }
  if (v.sim !== "flashsale") {
    throw new ProfileError(`profile is for sim ${quoted(v.sim)}, not "flashsale"`);
  }
  if (typeof v.id !== "string" || !idPattern.test(v.id)) {
    throw new ProfileError(`profile id ${quoted(v.id)} must match ${idPattern.source}`);
  }
  if (typeof v.name !== "string" || v.name.length === 0 || [...v.name].length > 200) {
    throw new ProfileError("profile name must be 1–200 characters");
  }
  if (v.source !== "published" && v.source !== "calibrated") {
    throw new ProfileError(
      `profile source ${quoted(v.source)} must be "published" or "calibrated"`,
    );
  }
  if (
    typeof v.created !== "string" ||
    !timestampPattern.test(v.created) ||
    Number.isNaN(Date.parse(v.created))
  ) {
    throw new ProfileError(`profile created ${quoted(v.created)} is not an RFC 3339 time`);
  }
  if (Array.isArray(v.components)) {
    let seenPostgres = false;
    for (const c of v.components) {
      if (!isObject(c)) continue;
      if (c.kind !== "postgres") throw new ProfileError(`unknown component kind ${quoted(c.kind)}`);
      if (seenPostgres) throw new ProfileError('component "postgres" appears twice');
      seenPostgres = true;
      for (const f of ["stmt_time", "commit_time"]) {
        const bad = badNumber(c[f]);
        if (bad) throw new ProfileError(`${f}.${bad} must not be negative`);
      }
      if (c.cpu_cores_cap === 0) throw new ProfileError("cpu_cores_cap must be at least 1");
    }
  }
  const result = validator.validate(v);
  if (!result.valid) {
    const additional = result.errors.find((error) => error.keyword === "additionalProperties");
    const unknown = additional?.error.match(
      /^Property "(.*)" does not match additional properties schema\.$/s,
    );
    if (unknown) throw new ProfileError(`unknown field ${quoted(unknown[1])}`);
    const error = result.errors[0];
    throw new ProfileError(`${error.instanceLocation}: ${error.error}`);
  }
  return v as unknown as Profile;
}

export const PUBLISHED_PROFILE: Profile = parseProfile(publishedProfile);

function equalJSON(a: unknown, b: unknown): boolean {
  if (a === b) return true;
  if (typeof a !== "object" || a === null || typeof b !== "object" || b === null) return false;
  if (Array.isArray(a) !== Array.isArray(b)) return false;
  const fields = Object.entries(a);
  return (
    fields.length === Object.keys(b).length &&
    fields.every(
      ([key, v]) => Object.hasOwn(b, key) && equalJSON(v, (b as Record<string, unknown>)[key]),
    )
  );
}

/** What the engine charges per HTTP hop when a design sets no `http_hop_ns`. */
const DEFAULT_HTTP_HOP_NS = 1_000_000;

export function applyProfile(design: Design, p: Profile): { design: Design; changed: number } {
  let changed = 0;
  let next = design;
  if (p.http_hop_ns != null && (design.http_hop_ns ?? DEFAULT_HTTP_HOP_NS) !== p.http_hop_ns) {
    next = { ...design, http_hop_ns: p.http_hop_ns };
    changed++;
  }
  const postgres = p.components.find((c) => c.kind === "postgres");
  if (!postgres) return { design: next, changed };
  let boxChanges = 0;
  const boxes = design.boxes.map((box) => {
    if (box.kind !== "postgres") return box;
    const nextBox = { ...box };
    for (const field of ["stmt_time", "commit_time"] as const) {
      const value = postgres[field];
      if (value != null && !equalJSON(box[field], value)) {
        nextBox[field] = structuredClone(value);
        boxChanges++;
      }
    }
    if (postgres.cpu_cores_cap != null && box.cpu_cores > postgres.cpu_cores_cap) {
      nextBox.cpu_cores = postgres.cpu_cores_cap;
      boxChanges++;
    }
    return nextBox;
  });
  return { design: boxChanges ? { ...next, boxes } : next, changed: changed + boxChanges };
}

export function profileSourceLabel(p: Profile): string {
  if (p.source === "published") return "From published benchmarks and docs";
  const date = p.created.slice(0, 10);
  if (!p.machine) return `Calibrated ${date}`;
  const { own_postgres, host_os, host_arch, docker_cpus } = p.machine;
  if (own_postgres) return `Calibrated on your Postgres ${own_postgres}, ${date}`;
  return `Calibrated on ${host_os}/${host_arch}, ${docker_cpus} CPUs, ${date}`;
}

export function fmtDist(d: Dist): string {
  switch (d.kind) {
    case "constant":
      return fmtDuration(d.ns);
    case "exponential":
      return `exponential, mean ${fmtDuration(d.mean_ns)}`;
    case "uniform":
      return `uniform ${fmtDuration(d.min_ns)}–${fmtDuration(d.max_ns)}`;
    case "log_normal":
      return `log-normal, median ${fmtDuration(d.median_ns)}, σ ${d.sigma}`;
  }
}
