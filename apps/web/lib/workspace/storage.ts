import type {
  BucketSnapshot,
  Environment,
  LedgerSummary,
  Prediction,
  Profile,
  ProfileRef,
  RunMode,
  RunSummary,
} from "@failcraft/schema-ts";
import type { Dexie, Table } from "dexie";
import type { WorkspaceDoc } from "./doc";

export const MAX_RUNS = 50;

export interface DesignRecord {
  id: string;
  sim: string;
  name: string;
  doc: WorkspaceDoc;
  createdAt: number;
  updatedAt: number;
}

export interface ProfileRecord {
  id: string;
  profile: Profile;
  importedAt: number;
}

export interface RunRecord {
  id: string;
  sim: string;
  name: string;
  createdAt: number;
  doc: WorkspaceDoc;
  summary: RunSummary;
  buckets: BucketSnapshot[];
  /** Absent on runs saved before it was stored: read it through `modeOf`. */
  mode?: RunMode;
  environment?: Environment;
  ledger_summary?: LedgerSummary;
  profile?: ProfileRef;
  predictions?: Prediction[];
}

/** A run without its buckets: what listings return. */
export type RunMeta = Omit<RunRecord, "buckets">;

/** Two runs with the same key are the same design and seed run again. */
const runKey = (r: RunMeta): string =>
  [r.sim, r.name, modeOf(r), r.summary.seed, r.summary.result_hash, r.summary.output_hash].join(
    "|",
  );

/** Keeps the first (newest, in a newest-first list) of each run key. */
export function dedupeRuns<T extends RunMeta>(runs: T[]): T[] {
  const seen = new Set<string>();
  return runs.filter((r) => !seen.has(runKey(r)) && seen.add(runKey(r)));
}

/** A run's origin; runs saved before `mode` was stored read it from their engine. */
export const modeOf = (r: Pick<RunRecord, "mode" | "doc">): RunMode =>
  r.mode ?? (r.doc.request.engine === "flow" ? "flow" : "exact");

const isObj = (v: unknown): v is Record<string, unknown> => typeof v === "object" && v !== null;

/** Listings skip rows damaged by an old build or a manual edit instead of crashing on them. */
const readableRun = (r: unknown): r is RunMeta =>
  isObj(r) &&
  typeof r.id === "string" &&
  typeof r.name === "string" &&
  typeof r.createdAt === "number" &&
  isObj(r.summary) &&
  isObj(r.doc) &&
  isObj(r.doc.request);

const readableDesign = (r: unknown): r is DesignRecord =>
  isObj(r) && typeof r.id === "string" && typeof r.name === "string" && isObj(r.doc);

const asBuckets = (b: unknown): BucketSnapshot[] => (Array.isArray(b) ? b : []);

const runsChanged = new EventTarget();

/** Calls `cb` after every run save or delete; returns the unsubscribe. */
export function onRunsChanged(cb: () => void): () => void {
  runsChanged.addEventListener("change", cb);
  return () => runsChanged.removeEventListener("change", cb);
}
const changed = () => runsChanged.dispatchEvent(new Event("change"));

interface BucketsRow {
  id: string;
  buckets: BucketSnapshot[];
}

export class StorageUnavailable extends Error {
  override name = "StorageUnavailable";
}

type Db = Dexie & {
  designs: Table<DesignRecord, string>;
  runs: Table<RunMeta, string>;
  runBuckets: Table<BucketsRow, string>;
  profiles: Table<ProfileRecord, string>;
};

let opened: Promise<Db> | undefined;

/** Dexie loads on first use, so it stays out of the page's initial JS. */
function db(): Promise<Db> {
  opened ??= (async () => {
    if (typeof indexedDB === "undefined")
      throw new StorageUnavailable("IndexedDB is not available");
    try {
      const { Dexie } = await import("dexie");
      const d = new Dexie("failcraft") as Db;
      // v2 keeps buckets in their own table, so run listings never load them.
      d.version(2)
        .stores({
          designs: "id, [sim+updatedAt]",
          runs: "id, [sim+createdAt]",
          runBuckets: "id",
        })
        .upgrade(async (tx) => {
          const runs = tx.table<RunRecord, string>("runs");
          const old = await runs.toArray();
          await tx
            .table<BucketsRow, string>("runBuckets")
            .bulkPut(old.map((r) => ({ id: r.id, buckets: r.buckets ?? [] })));
          await runs.toCollection().modify((r: Partial<RunRecord>) => {
            delete r.buckets;
          });
        });
      d.version(3).stores({ profiles: "id, importedAt" });
      await d.open();
      return d;
    } catch (e) {
      throw new StorageUnavailable(e instanceof Error ? e.message : String(e));
    }
  })();
  // A failed open is not cached: the next call tries again.
  opened.catch(() => {
    opened = undefined;
  });
  return opened;
}

/** Opens the DB ahead of a write (e.g. when a run starts) so the write doesn't wait for Dexie to load. */
export function warmStorage(): void {
  db().catch(() => {});
}

export async function saveProfile(record: ProfileRecord): Promise<void> {
  await (await db()).profiles.put(record);
}

export async function listProfiles(): Promise<ProfileRecord[]> {
  return (await db()).profiles.orderBy("importedAt").reverse().toArray();
}

export async function deleteProfile(id: string): Promise<void> {
  await (await db()).profiles.delete(id);
}

export async function saveDesign(r: DesignRecord): Promise<void> {
  await (await db()).designs.put(r);
}

export async function getDesign(id: string): Promise<DesignRecord | undefined> {
  return (await db()).designs.get(id);
}

const designsOf = (d: Db, sim: string) =>
  d.designs.where("[sim+updatedAt]").between([sim, -Infinity], [sim, Infinity]).reverse();

/** Newest first. */
export async function recentDesigns(sim: string, limit = 10): Promise<DesignRecord[]> {
  return (await designsOf(await db(), sim).toArray()).filter(readableDesign).slice(0, limit);
}

/** Every design of a sim, newest first. */
export async function listDesigns(sim: string): Promise<DesignRecord[]> {
  return (await designsOf(await db(), sim).toArray()).filter(readableDesign);
}

/** Sets the record's and its doc's name and bumps `updatedAt`. */
export async function renameDesign(id: string, name: string): Promise<void> {
  const d = await db();
  await d.transaction("rw", d.designs, async () => {
    const r = await d.designs.get(id);
    if (!r) throw new Error("design not found");
    await d.designs.put({ ...r, name, doc: { ...r.doc, name }, updatedAt: Date.now() });
  });
}

export async function deleteDesign(id: string): Promise<void> {
  await (await db()).designs.delete(id);
}

/** Prunes the sim to `MAX_RUNS - 1` before the put (so a full quota still has room), then writes both tables. */
export async function saveRun(r: RunRecord): Promise<void> {
  const d = await db();
  const { buckets, ...meta } = r;
  await d.transaction("rw", d.runs, d.runBuckets, async () => {
    const old = await d.runs
      .where("[sim+createdAt]")
      .between([r.sim, -Infinity], [r.sim, Infinity])
      .reverse()
      .offset(MAX_RUNS - 1)
      .primaryKeys();
    const same = (
      await d.runs.where("[sim+createdAt]").between([r.sim, -Infinity], [r.sim, Infinity]).toArray()
    )
      .filter((x) => x.id !== r.id && readableRun(x) && runKey(x) === runKey(meta))
      .map((x) => x.id);
    await d.runs.bulkDelete([...old, ...same]);
    await d.runBuckets.bulkDelete([...old, ...same]);
    await d.runs.put(meta);
    await d.runBuckets.put({ id: r.id, buckets });
  });
  changed();
}

/** The run with its buckets; a missing buckets row gives `buckets: []`. */
export async function getRun(id: string): Promise<RunRecord | undefined> {
  const d = await db();
  return d.transaction("r", d.runs, d.runBuckets, async () => {
    const meta = await d.runs.get(id);
    if (!readableRun(meta)) return undefined;
    return { ...meta, buckets: asBuckets((await d.runBuckets.get(id))?.buckets) };
  });
}

/** Newest first, without buckets. */
export async function listRuns(sim: string): Promise<RunMeta[]> {
  const rows = await (await db()).runs
    .where("[sim+createdAt]")
    .between([sim, -Infinity], [sim, Infinity])
    .reverse()
    .toArray();
  return rows.filter(readableRun);
}

export async function deleteRun(id: string): Promise<void> {
  const d = await db();
  await d.transaction("rw", d.runs, d.runBuckets, async () => {
    await d.runs.delete(id);
    await d.runBuckets.delete(id);
  });
  changed();
}
