import { PUBLISHED_PROFILE, SIM_ID } from "@failcraft/sim-flashsale-ui";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import {
  type DesignRecord,
  deleteDesign,
  deleteProfile,
  deleteRun,
  getDesign,
  getRun,
  listDesigns,
  listProfiles,
  listRuns,
  MAX_RUNS,
  recentDesigns,
  renameDesign,
  saveDesign,
  saveProfile,
  saveRun,
} from "@/lib/workspace/storage";
import { env, ledger, presetDoc, runRecord, wipeStorage } from "./fixtures";

/** The ids in a raw table, read beside the module's own connection. */
async function rawIds(table: string): Promise<string[]> {
  const { Dexie } = await import("dexie");
  const d = new Dexie("failcraft");
  try {
    await d.open();
    return (await d.table(table).toCollection().primaryKeys()) as string[];
  } finally {
    d.close();
  }
}

beforeEach(wipeStorage);
afterEach(() => vi.unstubAllGlobals());

const design = (over: Partial<DesignRecord>): DesignRecord => ({
  id: "d",
  sim: SIM_ID,
  name: "naive-checkout",
  doc: presetDoc(),
  createdAt: 1,
  updatedAt: 1,
  ...over,
});

test("designs round-trip", async () => {
  await saveDesign(design({ id: "a", name: "mine" }));
  expect((await getDesign("a"))?.name).toBe("mine");
  expect(await getDesign("missing")).toBeUndefined();
});

test("profiles round-trip newest first and same-id saves replace", async () => {
  const a = { id: "local-a", profile: { ...PUBLISHED_PROFILE, id: "local-a" }, importedAt: 1 };
  const b = { id: "local-b", profile: { ...PUBLISHED_PROFILE, id: "local-b" }, importedAt: 2 };
  await saveProfile(a);
  await saveProfile(b);
  expect(await listProfiles()).toEqual([b, a]);
  const updated = { ...a, importedAt: 3, profile: { ...a.profile, name: "Updated" } };
  await saveProfile(updated);
  expect(await listProfiles()).toEqual([updated, b]);
  await deleteProfile(a.id);
  expect(await listProfiles()).toEqual([b]);
});

test("designs list newest first, at most ten", async () => {
  for (let i = 0; i < 12; i++) await saveDesign(design({ id: `d${i}`, updatedAt: i }));
  await saveDesign(design({ id: "other-sim", sim: "other", updatedAt: 99 }));
  const ids = (await recentDesigns(SIM_ID)).map((d) => d.id);
  expect(ids).toEqual(["d11", "d10", "d9", "d8", "d7", "d6", "d5", "d4", "d3", "d2"]);
  expect(await recentDesigns(SIM_ID, 2)).toHaveLength(2);
});

test("run listings carry no buckets, and getRun joins them", async () => {
  await saveRun(runRecord({ id: "old", createdAt: 1 }));
  await saveRun(runRecord({ id: "new", createdAt: 2 }));
  const list = await listRuns(SIM_ID);
  expect(list.map((r) => r.id)).toEqual(["new", "old"]);
  for (const r of list) expect("buckets" in r).toBe(false);
  expect(list[0].summary.result_hash).toBe("1".repeat(16));
  expect(await getRun("new")).toEqual(runRecord({ id: "new", createdAt: 2 }));
  expect(await getRun("missing")).toBeUndefined();
});

test("run records keep mode and environment", async () => {
  const rec = runRecord({ mode: "real", environment: env(), ledger_summary: ledger() });
  await saveRun(rec);
  expect(await getRun("r")).toEqual(rec);
  expect((await listRuns(SIM_ID))[0]).toMatchObject({ mode: "real", environment: env() });
});

test("deleteRun and pruning remove buckets too", async () => {
  for (let i = 0; i <= MAX_RUNS; i++) await saveRun(runRecord({ id: `r${i}`, createdAt: i }));
  expect(await rawIds("runs")).not.toContain("r0");
  expect(await rawIds("runBuckets")).not.toContain("r0");
  expect(await rawIds("runBuckets")).toHaveLength(MAX_RUNS);
  await deleteRun("r5");
  expect(await rawIds("runs")).not.toContain("r5");
  expect(await rawIds("runBuckets")).not.toContain("r5");
}, 30_000);

test("saveRun keeps the newest fifty runs per sim", async () => {
  await saveRun(runRecord({ id: "other", sim: "other", createdAt: 0 }));
  for (let i = 0; i < 52; i++) await saveRun(runRecord({ id: `r${i}`, createdAt: i }));
  const ids = (await listRuns(SIM_ID)).map((r) => r.id);
  expect(ids).toHaveLength(50);
  expect(ids).not.toContain("r0");
  expect(ids).not.toContain("r1");
  expect(ids[0]).toBe("r51");
  expect(await getRun("other")).toBeDefined();
}, 30_000);

test("deleteRun removes one run", async () => {
  await saveRun(runRecord({ id: "a", createdAt: 1 }));
  await saveRun(runRecord({ id: "b", createdAt: 2 }));
  await deleteRun("a");
  expect((await listRuns(SIM_ID)).map((r) => r.id)).toEqual(["b"]);
});

test("renameDesign updates the record and its doc name", async () => {
  await saveDesign(design({ id: "a", name: "mine", updatedAt: 1 }));
  vi.spyOn(Date, "now").mockReturnValue(5);
  await renameDesign("a", "My checkout");
  vi.restoreAllMocks();
  const d = await getDesign("a");
  expect(d).toMatchObject({ name: "My checkout", updatedAt: 5, createdAt: 1 });
  expect(d?.doc.name).toBe("My checkout");
  await expect(renameDesign("missing", "x")).rejects.toThrow("design not found");
  expect(await getDesign("missing")).toBeUndefined();
});

test("deleteDesign removes it and listDesigns returns every design newest first", async () => {
  for (let i = 0; i < 12; i++) await saveDesign(design({ id: `d${i}`, updatedAt: i }));
  await saveDesign(design({ id: "other-sim", sim: "other", updatedAt: 99 }));
  await deleteDesign("d11");
  expect(await getDesign("d11")).toBeUndefined();
  const ids = (await listDesigns(SIM_ID)).map((d) => d.id);
  expect(ids).toEqual(Array.from({ length: 11 }, (_, i) => `d${10 - i}`));
});

test("storage unavailable rejects with StorageUnavailable", async () => {
  vi.stubGlobal("indexedDB", undefined);
  vi.resetModules();
  const s = await import("@/lib/workspace/storage");
  await expect(s.listRuns(SIM_ID)).rejects.toBeInstanceOf(s.StorageUnavailable);
});

// Last: it deletes the database under the module's open connection.
test("a v2 database keeps its runs and designs when profiles are added", async () => {
  const { Dexie } = await import("dexie");
  await Dexie.delete("failcraft");
  const v2 = new Dexie("failcraft");
  v2.version(2).stores({
    designs: "id, [sim+updatedAt]",
    runs: "id, [sim+createdAt]",
    runBuckets: "id",
  });
  const savedDesign = design({ id: "old-design" });
  const rec = runRecord({ id: "old-run" });
  const { buckets, ...meta } = rec;
  await v2.table("designs").put(savedDesign);
  await v2.table("runs").put(meta);
  await v2.table("runBuckets").put({ id: meta.id, buckets });
  v2.close();
  vi.resetModules();
  const upgraded = await import("@/lib/workspace/storage");
  expect(await upgraded.getDesign(savedDesign.id)).toEqual(savedDesign);
  expect(await upgraded.getRun(rec.id)).toEqual(rec);
  expect(await upgraded.listProfiles()).toEqual([]);
});

test("a v1 database upgrades with its buckets moved", async () => {
  const { Dexie } = await import("dexie");
  await Dexie.delete("failcraft");
  const v1 = new Dexie("failcraft");
  v1.version(1).stores({ designs: "id, [sim+updatedAt]", runs: "id, [sim+createdAt]" });
  const rec = runRecord({ id: "old" });
  await v1.table("runs").put(rec);
  v1.close();
  vi.resetModules();
  const s = await import("@/lib/workspace/storage");
  expect(await s.getRun("old")).toEqual(rec);
  expect("buckets" in (await s.listRuns(SIM_ID))[0]).toBe(false);
});

test("saveRun keeps only the latest of identical runs", async () => {
  const same = (id: string, createdAt: number) => {
    const r = runRecord({ id, createdAt });
    return { ...r, summary: { ...r.summary, output_hash: "same" } };
  };
  await saveRun(same("a", 1));
  await saveRun(same("b", 2));
  expect((await listRuns(SIM_ID)).map((r) => r.id)).toEqual(["b"]);
});

test("listings skip damaged rows and a damaged run opens as missing", async () => {
  const good = runRecord({ id: "ok" });
  await saveRun(good);
  const { Dexie } = await import("dexie");
  const d = new Dexie("failcraft");
  await d.open();
  await d.table("runs").put({ id: "bad", sim: SIM_ID, name: "x", createdAt: 5, doc: { v: 1 } });
  await d.table("designs").put({ id: "badd", sim: SIM_ID, updatedAt: 5 });
  d.close();
  expect((await listRuns(SIM_ID)).map((r) => r.id)).toEqual(["ok"]);
  expect(await getRun("bad")).toBeUndefined();
  expect(await listDesigns(SIM_ID)).toEqual([]);
  expect(await recentDesigns(SIM_ID, 1)).toEqual([]);
  await saveRun(runRecord({ id: "next" })); // pruning must not trip over the damaged row
});
