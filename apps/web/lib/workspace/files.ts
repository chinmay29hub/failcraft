import type {
  BucketSnapshot,
  Design,
  DesignFile,
  FlashSaleParams,
  RunFile,
  RunSummary,
} from "@failcraft/schema-ts";
import {
  autoLayout,
  parseSummary,
  SIM_ID,
  validateDesignFile,
  validateParams,
  validateRunFile,
} from "@failcraft/sim-flashsale-ui";
import { DocError, parseDoc, type WorkspaceDoc } from "./doc";
import { params, reconcileScenario } from "./load";
import { modeOf, type RunRecord } from "./storage";

export const MAX_FILE_BYTES = 16 * 1024 * 1024;
export const MAX_FILE_DECODED_BYTES = 64 * 1024 * 1024;

export class FileError extends Error {
  override name = "FileError";
  constructor(
    readonly code: "too_large" | "malformed" | "unsupported_version" | "invalid" | "unknown_kind",
    message: string,
  ) {
    super(message);
  }
}

export type Imported = { kind: "run"; record: RunRecord } | { kind: "design"; doc: WorkspaceDoc };

export function toDesignFile(doc: WorkspaceDoc): DesignFile {
  return {
    schema_version: 1,
    name: doc.name,
    ...(doc.preset !== undefined && { preset: doc.preset }),
    request: doc.request,
    layout: doc.layout,
  };
}

export function toRunFile(
  r: Pick<
    RunRecord,
    | "doc"
    | "summary"
    | "buckets"
    | "mode"
    | "environment"
    | "ledger_summary"
    | "profile"
    | "predictions"
  >,
): RunFile {
  return {
    schema_version: 1,
    mode: modeOf(r),
    request: r.doc.request,
    summary: r.summary,
    buckets: r.buckets,
    ...(r.environment && { environment: r.environment }),
    ...(r.ledger_summary && { ledger_summary: r.ledger_summary }),
    ...(r.profile && { profile: r.profile }),
    ...(r.predictions && { predictions: r.predictions }),
  };
}

// Response/ReadableStream rather than Blob.stream(), as in share.ts: jsdom's Blob has no stream().
const toStream = (b: Uint8Array) =>
  new Response(b as BodyInit).body as ReadableStream<Uint8Array<ArrayBuffer>>;

/** JSON, gzip-compressed when `gzip`. */
export async function encodeFile(value: unknown, gzip: boolean): Promise<Uint8Array> {
  const bytes = new TextEncoder().encode(JSON.stringify(value));
  if (!gzip) return bytes;
  const packed = toStream(bytes).pipeThrough(new CompressionStream("gzip"));
  return new Uint8Array(await new Response(packed).arrayBuffer());
}

const MALFORMED = "This file is not valid JSON or gzip-compressed JSON.";

/** Inflates gzip, stopping past `MAX_FILE_DECODED_BYTES`. */
async function gunzip(bytes: Uint8Array): Promise<Uint8Array> {
  const reader = toStream(bytes).pipeThrough(new DecompressionStream("gzip")).getReader();
  const chunks: Uint8Array[] = [];
  let n = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    n += value.length;
    if (n > MAX_FILE_DECODED_BYTES) {
      await reader.cancel().catch(() => {});
      throw new FileError("too_large", "This file unpacks to more than 64 MB.");
    }
    chunks.push(value);
  }
  const all = new Uint8Array(n);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.length;
  }
  return all;
}

async function readJson(file: File): Promise<unknown> {
  try {
    let bytes: Uint8Array = new Uint8Array(await file.arrayBuffer());
    if (bytes[0] === 0x1f && bytes[1] === 0x8b) bytes = await gunzip(bytes);
    return JSON.parse(new TextDecoder("utf-8", { fatal: true }).decode(bytes));
  } catch (e) {
    if (e instanceof FileError) throw e;
    throw new FileError("malformed", MALFORMED);
  }
}

const isObj = (v: unknown): v is Record<string, unknown> =>
  typeof v === "object" && v !== null && !Array.isArray(v);

/** The file name minus the first matching suffix, trimmed and cut to 200 characters. */
function nameOf(file: File, suffixes: string[], fallback: string): string {
  let n = file.name;
  const s = suffixes.find((x) => n.endsWith(x));
  if (s) n = n.slice(0, -s.length);
  return n.trim().slice(0, 200) || fallback;
}

const invalid = (message: string) => new FileError("invalid", message);

/** `parseDoc` with an `autoLayout` layout, added once the params are known to be valid. */
function docWithAutoLayout(v: Omit<WorkspaceDoc, "layout">, prefix: string): WorkspaceDoc {
  let doc: WorkspaceDoc;
  try {
    doc = parseDoc({ ...v, layout: {} }, validateParams);
  } catch (e) {
    if (e instanceof DocError) throw invalid(prefix + e.message);
    throw e;
  }
  doc.layout = autoLayout(params(doc).design);
  return doc;
}

const ENGINE_VERSION_RE = /^[0-9A-Za-z.+-]{1,32}$/;

function importRun(v: Record<string, unknown>, file: File, now: () => number): Imported {
  const bad = validateRunFile(v);
  if (bad !== null) throw invalid(`This run file is not valid: ${bad}`);
  const f = v as unknown as RunFile;
  const { request, summary, buckets } = f;
  if (request.sim !== SIM_ID)
    throw invalid(`This run is for the "${request.sim}" simulation, not FlashSale.`);
  if ((f.mode === "flow") !== (request.engine === "flow"))
    throw invalid("This run file's mode does not match the engine in its request.");
  if (summary.sim !== request.sim || summary.seed !== request.seed)
    throw invalid("This run file's summary does not match its request.");
  if (parseSummary(summary.sim_summary) === null)
    throw invalid("This run file has no readable FlashSale checks.");
  if (!ENGINE_VERSION_RE.test(summary.engine_version))
    throw invalid("This run file's engine version is not readable.");
  for (let i = 1; i < buckets.length; i++)
    if (buckets[i].start_ns < buckets[i - 1].start_ns)
      throw invalid("This run file's metric buckets are out of order.");
  const name = nameOf(file, [".failcraft-run.json.gz", ".json.gz", ".json"], "Imported run");
  const doc = docWithAutoLayout({ v: 1, name, request }, "");
  // parseDoc checked bucket_ms is a positive integer.
  const { bucket_ms } = doc.request.options as { bucket_ms: number };
  // Real runs collect metrics while active requests settle after the planned load ends.
  const measuredMS = f.mode === "real" ? summary.end_time_ns / 1e6 : 0;
  if (buckets.length > Math.ceil(Math.max(doc.request.duration_ms, measuredMS) / bucket_ms))
    throw invalid("This run file has more metric buckets than its run length allows.");
  const record: RunRecord = {
    id: crypto.randomUUID(),
    sim: SIM_ID,
    name,
    createdAt: now(),
    doc,
    summary: summary as RunSummary,
    buckets: buckets as BucketSnapshot[],
    mode: f.mode,
    ...(f.environment && { environment: f.environment }),
    ...(f.ledger_summary && { ledger_summary: f.ledger_summary }),
    ...(f.profile && { profile: f.profile }),
    ...(f.predictions && { predictions: f.predictions }),
  };
  return { kind: "run", record };
}

const DESIGN_INVALID = "This design file is not valid: ";

/** Reads a run file, a design file or a CLI design; validates, never fills in or fixes. */
export async function readImport(
  file: File,
  current: WorkspaceDoc,
  now: () => number = Date.now,
): Promise<Imported> {
  if (file.size > MAX_FILE_BYTES)
    throw new FileError("too_large", "This file is larger than 16 MB.");
  const v = await readJson(file);
  const unknownKind = () =>
    new FileError("unknown_kind", "This file is not a Failcraft run or design file.");
  if (!isObj(v)) throw unknownKind();
  const kind =
    "summary" in v
      ? "run"
      : "request" in v && "layout" in v
        ? "design"
        : "boxes" in v && "links" in v && !("request" in v)
          ? "cli"
          : null;
  if (kind === null) throw unknownKind();
  if (typeof v.schema_version === "number" && v.schema_version > 1)
    throw new FileError(
      "unsupported_version",
      "This file was made by a newer version of Failcraft.",
    );
  if (kind !== "cli" && v.schema_version !== 1)
    throw new FileError("unsupported_version", "This file's format version is not supported.");

  if (kind === "run") return importRun(v, file, now);
  if (kind === "design") {
    const bad = validateDesignFile(v);
    if (bad !== null) throw invalid(DESIGN_INVALID + bad);
    const doc = { v: 1, name: v.name, request: v.request, layout: v.layout };
    try {
      const parsed = parseDoc("preset" in v ? { ...doc, preset: v.preset } : doc, validateParams);
      return { kind: "design", doc: reconcileScenario(parsed) };
    } catch (e) {
      if (e instanceof DocError) throw invalid(DESIGN_INVALID + e.message);
      throw e;
    }
  }
  // A CLI design: the current scenario, seed and run options with this design.
  const request = structuredClone(current.request);
  request.params = { ...(request.params as FlashSaleParams), design: v as unknown as Design };
  const name = nameOf(file, [".json"], "Imported design");
  return {
    kind: "design",
    doc: reconcileScenario(docWithAutoLayout({ v: 1, name, request }, DESIGN_INVALID)),
  };
}

/** Lowercase runs of `[a-z0-9]` joined by `-`, at most 60 characters; `"failcraft"` when empty. */
export const fileSlug = (name: string): string =>
  (name.toLowerCase().match(/[a-z0-9]+/g) ?? []).join("-").slice(0, 60).replace(/-+$/, "") ||
  "failcraft";

/** `naive-rmw-copy.failcraft-design.json`, or `<slug>-<seed>.failcraft-run.json.gz` for a run. */
export function exportName(name: string, kind: "design" | "run", seed?: string): string {
  const slug = fileSlug(name);
  if (kind === "design") return `${slug}.failcraft-design.json`;
  return `${seed === undefined ? slug : `${slug}-${seed}`}.failcraft-run.json.gz`;
}

/** Saves `bytes` as a file through an object URL, revoked once the click has started the download. */
export function download(name: string, bytes: Uint8Array, type: string): void {
  const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type }));
  const a = document.createElement("a");
  a.href = url;
  a.download = name;
  document.body.append(a);
  a.click();
  a.remove();
  setTimeout(() => URL.revokeObjectURL(url), 0);
}
