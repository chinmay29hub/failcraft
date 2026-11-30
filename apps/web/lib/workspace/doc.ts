import type { RunRequest } from "@failcraft/schema-ts";
import { RUN_OPTIONS, SIM_ID } from "@failcraft/sim-flashsale-ui";

export type Layout = Record<string, { x: number; y: number }>;

/** The request is the exact run input; `layout` and `name` never reach the engine. */
export interface WorkspaceDoc {
  v: 1;
  name: string;
  preset?: string;
  request: RunRequest;
  layout: Layout;
}

export class DocError extends Error {
  override name = "DocError";
}

export const toRunRequest = (doc: WorkspaceDoc): RunRequest => structuredClone(doc.request);

/** JSON with object keys sorted recursively. */
export function canonical(v: unknown): string {
  return JSON.stringify(v, (_k, x) =>
    x && typeof x === "object" && !Array.isArray(x)
      ? Object.fromEntries(Object.entries(x).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0)))
      : x,
  );
}

export const sameInputs = (a: RunRequest, b: RunRequest): boolean => canonical(a) === canonical(b);

const DOC_KEYS = ["v", "name", "preset", "request", "layout"];
const REQUEST_KEYS = [
  "schema_version",
  "sim",
  "engine",
  "seed",
  "duration_ms",
  "options",
  "params",
];
export const MAX_DURATION_MS = 9_007_199_254;
/** The engine emits every bucket and the UI keeps them all, so a run stays at most this many. */
export const MAX_BUCKETS = 10_000;
/** The longest run that fits in `MAX_BUCKETS` buckets: `ceil(duration / bucket) <= MAX_BUCKETS`. */
export const maxDurationMs = (bucket_ms: number): number =>
  Math.min(MAX_DURATION_MS, MAX_BUCKETS * bucket_ms);

/** A design name as typed: trimmed, 1-200 characters (the limit `parseDoc` enforces). */
export function checkName(raw: string): { ok: true; name: string } | { ok: false; reason: string } {
  const name = raw.trim();
  if (name.length === 0) return { ok: false, reason: "Name can't be empty." };
  if (name.length > 200) return { ok: false, reason: "Name can't be longer than 200 characters." };
  return { ok: true, name };
}

const isObj = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);
const posInt = (v: unknown): boolean => Number.isInteger(v) && (v as number) > 0;

function noUnknownKeys(o: Record<string, unknown>, allowed: string[], where: string) {
  for (const k of Object.keys(o))
    if (!allowed.includes(k)) throw new DocError(`${where}: unknown field "${k}"`);
}

/** Validates only; never fills in or fixes a value. */
export function parseDoc(v: unknown, validateParams: (p: unknown) => string | null): WorkspaceDoc {
  if (!isObj(v)) throw new DocError("doc must be an object");
  noUnknownKeys(v, DOC_KEYS, "doc");
  if (v.v !== 1) throw new DocError("doc.v must be 1");
  if (typeof v.name !== "string" || v.name.length < 1 || v.name.length > 200)
    throw new DocError("doc.name must be a string of 1-200 characters");
  if (
    v.preset !== undefined &&
    !(typeof v.preset === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(v.preset))
  )
    throw new DocError("doc.preset must match [A-Za-z0-9_-]{1,64}");

  const r = v.request;
  if (!isObj(r)) throw new DocError("doc.request must be an object");
  noUnknownKeys(r, REQUEST_KEYS, "request");
  if (r.schema_version !== 1) throw new DocError("request.schema_version must be 1");
  if (r.sim !== SIM_ID) throw new DocError(`request.sim must be "${SIM_ID}"`);
  if (r.engine !== "exact" && r.engine !== "flow")
    throw new DocError('request.engine must be "exact" or "flow"');
  if (typeof r.seed !== "string" || !/^[0-9a-f]{16}$/.test(r.seed))
    throw new DocError("request.seed must be 16 lowercase hex digits");
  const o = r.options;
  if (!isObj(o)) throw new DocError("request.options must be an object");
  if (!posInt(o.bucket_ms))
    throw new DocError("request.options.bucket_ms must be a positive integer");
  if (!posInt(o.max_events) || (o.max_events as number) > RUN_OPTIONS.max_events)
    throw new DocError(
      `request.options.max_events must be an integer in [1, ${RUN_OPTIONS.max_events}]`,
    );
  const maxMs = maxDurationMs(o.bucket_ms as number);
  if (
    !Number.isInteger(r.duration_ms) ||
    (r.duration_ms as number) < 1 ||
    (r.duration_ms as number) > maxMs
  )
    throw new DocError(`request.duration_ms must be an integer in [1, ${maxMs}]`);
  const bad = validateParams(r.params);
  if (bad !== null) throw new DocError(`request.params: ${bad}`);

  if (!isObj(v.layout)) throw new DocError("doc.layout must be an object");
  for (const [id, p] of Object.entries(v.layout))
    if (!isObj(p) || !Number.isFinite(p.x) || !Number.isFinite(p.y))
      throw new DocError(`doc.layout["${id}"] must be { x, y } with finite numbers`);

  return v as unknown as WorkspaceDoc;
}
