// @vitest-environment node
import type { Prediction, ProfileRef, RunFile } from "@failcraft/schema-ts";
import { autoLayout, validateRunFile } from "@failcraft/sim-flashsale-ui";
import { expect, test, vi } from "vitest";
import {
  encodeFile,
  exportName,
  FileError,
  fileSlug,
  MAX_FILE_BYTES,
  readImport,
  toDesignFile,
  toRunFile,
} from "@/lib/workspace/files";
import { params } from "@/lib/workspace/load";
import { env, ledger, presetDoc, runRecord } from "./fixtures";

const asFile = (bytes: Uint8Array | string, name: string) => new File([bytes as BlobPart], name);

async function gz(text: string): Promise<Uint8Array> {
  const s = new Response(text).body?.pipeThrough(new CompressionStream("gzip"));
  return new Uint8Array(await new Response(s).arrayBuffer());
}

const runJson = (edit: (f: RunFile) => void = () => {}) => {
  const f = structuredClone(toRunFile(runRecord()));
  edit(f);
  return asFile(JSON.stringify(f), "r.failcraft-run.json");
};

/** Resolves to the FileError readImport throws. */
async function refusal(file: File, current = presetDoc()): Promise<FileError> {
  const e = await readImport(file, current).then(
    () => null,
    (x: unknown) => x,
  );
  expect(e).toBeInstanceOf(FileError);
  return e as FileError;
}

test("a run file round-trips, keeping mode, environment and ledger summary", async () => {
  const rec = runRecord({ mode: "real", environment: env(), ledger_summary: ledger() });
  const got = await readImport(
    asFile(await encodeFile(toRunFile(rec), true), "r1.failcraft-run.json.gz"),
    presetDoc(),
    () => 7,
  );
  expect(got.kind).toBe("run");
  // A run file carries no name, preset or layout: the doc is rebuilt from the request.
  const doc = {
    v: 1,
    name: "r1",
    request: rec.doc.request,
    layout: autoLayout(params(rec.doc).design),
  };
  expect(got.kind === "run" && { ...got.record, id: "r" }).toEqual({
    ...rec,
    name: "r1",
    createdAt: 7,
    doc,
  });
  expect(got.kind === "run" && got.record.id).toMatch(/^[0-9a-f-]{36}$/);
});

test("importing a real run keeps predictions and a final bucket during settlement", async () => {
  const profile: ProfileRef = {
    id: "published",
    name: "Published defaults",
    source: "published",
    created: "2026-11-29T00:00:00Z",
  };
  const predictions: Prediction[] = [
    {
      engine: "exact",
      engine_version: "0.1.0",
      result_hash: "2".repeat(16),
      metrics: [{ metric: "orders_confirmed", predicted: 80, measured: 100, accuracy: 0.8 }],
    },
  ];
  const got = await readImport(
    runJson((file) => {
      file.mode = "real";
      file.profile = profile;
      file.predictions = predictions;
      file.summary.end_time_ns = 10_050_000_000;
      file.buckets.push({
        start_ns: 10_000_000_000,
        end_ns: 10_050_000_000,
        counters: {},
        gauges: {},
        histograms: {},
      });
    }),
    presetDoc(),
  );
  if (got.kind !== "run") throw new Error("expected a run");
  expect(got.record.buckets).toHaveLength(101);
  expect(got.record).toMatchObject({ profile, predictions });
  expect(toRunFile(got.record)).toMatchObject({ profile, predictions });
});

test("a real run file without calibration fields keeps the legacy round-trip", async () => {
  const got = await readImport(
    runJson((file) => {
      file.mode = "real";
    }),
    presetDoc(),
  );
  if (got.kind !== "run") throw new Error("expected a run");
  expect(got.record.profile).toBeUndefined();
  expect(got.record.predictions).toBeUndefined();
  expect(toRunFile(got.record)).not.toHaveProperty("predictions");
});

test("an exact run file imports as exact and is named from the file", async () => {
  const got = await readImport(
    asFile(JSON.stringify(toRunFile(runRecord())), "  .json"),
    presetDoc(),
  );
  expect(got.kind === "run" && got.record.mode).toBe("exact");
  expect(got.kind === "run" && got.record.name).toBe("Imported run");
  expect(got.kind === "run" && "environment" in got.record).toBe(false);
  const named = await readImport(
    asFile(JSON.stringify(toRunFile(runRecord())), `${"x".repeat(250)}.json.gz`),
    presetDoc(),
  );
  expect(named.kind === "run" && named.record.name).toBe("x".repeat(200));
});

test("exported run files are gzip and match the run-file schema", async () => {
  const bytes = await encodeFile(toRunFile(runRecord()), true);
  expect([bytes[0], bytes[1]]).toEqual([0x1f, 0x8b]);
  expect(validateRunFile(toRunFile(runRecord()))).toBeNull();
  const plain = await encodeFile({ a: 1 }, false);
  expect(new TextDecoder().decode(plain)).toBe('{"a":1}');
});

test("readImport refuses a gzip bomb", async () => {
  const e = await refusal(asFile(await gz(" ".repeat(70 * 2 ** 20)), "bomb.json.gz"));
  expect(e).toMatchObject({ code: "too_large", message: "This file unpacks to more than 64 MB." });
});

test("readImport refuses a file over 16 MB before reading", async () => {
  const text = vi.fn();
  const arrayBuffer = vi.fn();
  const bytes = vi.fn();
  const stream = vi.fn();
  const big = { name: "big.json", size: MAX_FILE_BYTES + 1, text, arrayBuffer, bytes, stream };
  const e = await refusal(big as unknown as File);
  expect(e).toMatchObject({ code: "too_large", message: "This file is larger than 16 MB." });
  for (const f of [text, arrayBuffer, bytes, stream]) expect(f).not.toHaveBeenCalled();
});

test("readImport refuses text that is not JSON", async () => {
  const msg = "This file is not valid JSON or gzip-compressed JSON.";
  expect(await refusal(asFile("nope", "x.json"))).toMatchObject({
    code: "malformed",
    message: msg,
  });
  // Invalid UTF-8, and a gzip header with a broken stream.
  expect(await refusal(asFile(new Uint8Array([0x7b, 0xff, 0x7d]), "x.json"))).toMatchObject({
    code: "malformed",
  });
  expect(await refusal(asFile(new Uint8Array([0x1f, 0x8b, 1, 2, 3]), "x.json.gz"))).toMatchObject({
    code: "malformed",
  });
});

test("readImport refuses an unrelated JSON object", async () => {
  const msg = "This file is not a Failcraft run or design file.";
  for (const text of ['{"hello":1}', "[]", "null", "3", '{"boxes":[],"links":[],"request":{}}'])
    expect(await refusal(asFile(text, "x.json"))).toMatchObject({
      code: "unknown_kind",
      message: msg,
    });
});

test("readImport refuses a newer schema_version", async () => {
  const e = await refusal(runJson((f) => (f.schema_version = 2)));
  expect(e).toMatchObject({
    code: "unsupported_version",
    message: "This file was made by a newer version of Failcraft.",
  });
});

test("readImport names the first schema error of a run file", async () => {
  const e = await refusal(runJson((f) => ((f as { mode: string }).mode = "guess")));
  expect(e.code).toBe("invalid");
  expect(e.message).toMatch(/^This run file is not valid: #\/mode: /);
});

test("readImport refuses a run for another simulation", async () => {
  const e = await refusal(runJson((f) => (f.request.sim = "toy.single-queue")));
  expect(e).toMatchObject({
    code: "invalid",
    message: 'This run is for the "toy.single-queue" simulation, not FlashSale.',
  });
});

test("readImport refuses an unknown box field in a CLI design file", async () => {
  const design = structuredClone(params(presetDoc()).design) as unknown as {
    boxes: Record<string, unknown>[];
  };
  design.boxes[0].bogus = 1;
  const e = await refusal(asFile(JSON.stringify(design), "mine.json"));
  expect(e.code).toBe("invalid");
  expect(e.message).toMatch(/^This design file is not valid: request\.params: #\/design\/boxes/);
});

test("readImport refuses a summary that disagrees with its request", async () => {
  const msg = "This run file's summary does not match its request.";
  for (const edit of [
    (f: RunFile) => (f.summary.seed = "000000000000002b"),
    (f: RunFile) => (f.summary.sim = "toy.single-queue"),
  ])
    expect(await refusal(runJson(edit))).toMatchObject({ code: "invalid", message: msg });
});

test("readImport refuses a summary with no readable checks", async () => {
  const e = await refusal(runJson((f) => (f.summary.sim_summary = { checks: 1 })));
  expect(e).toMatchObject({
    code: "invalid",
    message: "This run file has no readable FlashSale checks.",
  });
});

test("readImport refuses buckets out of order", async () => {
  const e = await refusal(runJson((f) => (f.buckets[5].start_ns = 0)));
  expect(e).toMatchObject({
    code: "invalid",
    message: "This run file's metric buckets are out of order.",
  });
});

test("readImport refuses more buckets than the run length allows", async () => {
  // 10 s in 100 ms buckets is 100 buckets.
  const e = await refusal(runJson((f) => f.buckets.push({ ...f.buckets[99], start_ns: 1e10 })));
  expect(e).toMatchObject({
    code: "invalid",
    message: "This run file has more metric buckets than its run length allows.",
  });
});

test("readImport refuses an unreadable engine version", async () => {
  for (const v of ["", "x".repeat(33), "0.1.0 <b>"])
    expect(await refusal(runJson((f) => (f.summary.engine_version = v)))).toMatchObject({
      code: "invalid",
      message: "This run file's engine version is not readable.",
    });
});

test("readImport passes a request parseDoc refuses as its message", async () => {
  const e = await refusal(
    runJson((f) => {
      f.request.options = { bucket_ms: 1, max_events: 1000 };
      f.request.duration_ms = 10_001;
    }),
  );
  expect(e).toMatchObject({
    code: "invalid",
    message: "request.duration_ms must be an integer in [1, 10000]",
  });
});

test("a design file round-trips through export and import", async () => {
  for (const doc of [presetDoc(), presetDoc("04-conditional-update")]) {
    const f = asFile(await encodeFile(toDesignFile(doc), false), "naive.failcraft-design.json");
    expect(await readImport(f, doc)).toEqual({ kind: "design", doc });
  }
  const { preset: _drop, ...bare } = presetDoc();
  expect(toDesignFile(bare)).not.toHaveProperty("preset");
  expect(toDesignFile(bare)).toMatchObject({ schema_version: 1, name: bare.name });
});

test("readImport refuses an unknown box field in a design file", async () => {
  const file = toDesignFile(presetDoc());
  (
    params({ ...presetDoc(), request: file.request }).design.boxes[0] as unknown as Record<
      string,
      unknown
    >
  ).bogus = 1;
  const e = await refusal(asFile(JSON.stringify(file), "x.failcraft-design.json"));
  expect(e.code).toBe("invalid");
  expect(e.message).toMatch(/^This design file is not valid: request\.params: #\/design\/boxes/);
});

test("readImport refuses a design file with an unknown top-level field", async () => {
  const file = { ...toDesignFile(presetDoc()), bogus: 1 };
  const e = await refusal(asFile(JSON.stringify(file), "x.failcraft-design.json"));
  expect(e.code).toBe("invalid");
  expect(e.message).toMatch(/^This design file is not valid: #\/bogus: /);
});

test("a design file opens as its doc", async () => {
  const doc = presetDoc("04-conditional-update");
  const file = { schema_version: 1, ...doc, v: undefined };
  expect(
    await readImport(asFile(JSON.stringify(file), "x.failcraft-design.json"), presetDoc()),
  ).toEqual({
    kind: "design",
    doc,
  });
});

test("a CLI design file opens with the current scenario and seed", async () => {
  const current = presetDoc();
  current.request.seed = "00000000000000ff";
  const { design } = params(presetDoc("04-conditional-update"));
  const got = await readImport(asFile(JSON.stringify(design), "atomic.json"), current);
  if (got.kind !== "design") throw new Error("expected a design");
  expect(got.doc.name).toBe("atomic");
  expect(got.doc.request.seed).toBe("00000000000000ff");
  expect(params(got.doc).scenario).toEqual(params(current).scenario);
  expect(params(got.doc).design).toEqual(design);
  expect(got.doc.layout).toEqual(autoLayout(design));
  expect({ ...got.doc.request, params: null }).toEqual({ ...current.request, params: null });
  // The current doc is not touched.
  expect(params(current).design).toEqual(params(presetDoc()).design);
  const unnamed = await readImport(asFile(JSON.stringify(design), ".json"), current);
  expect(unnamed.kind === "design" && unnamed.doc.name).toBe("Imported design");
});

test("exportName slugs names", () => {
  expect(exportName("Naive RMW (copy)", "design")).toBe("naive-rmw-copy.failcraft-design.json");
  expect(exportName("", "design")).toBe("failcraft.failcraft-design.json");
  expect(exportName("naive-checkout", "run", "000000000000002a")).toBe(
    "naive-checkout-000000000000002a.failcraft-run.json.gz",
  );
  expect(exportName("a".repeat(80), "design")).toBe(`${"a".repeat(60)}.failcraft-design.json`);
});

test("fileSlug makes a file-safe name", () =>
  expect([fileSlug("Naive checkout (v2)!"), fileSlug("—")]).toEqual([
    "naive-checkout-v2",
    "failcraft",
  ]));

test("toRunFile labels a flow run saved without a mode as flow", () => {
  const flowDoc = presetDoc();
  flowDoc.request.engine = "flow";
  expect(toRunFile(runRecord({ doc: flowDoc })).mode).toBe("flow");
  expect(toRunFile(runRecord()).mode).toBe("exact");
});

test("readImport refuses a run file whose mode disagrees with its engine", async () => {
  const message = "This run file's mode does not match the engine in its request.";
  for (const [mode, engine] of [
    ["exact", "flow"],
    ["real", "flow"],
    ["flow", "exact"],
  ] as const)
    expect(
      await refusal(
        runJson((f) => {
          f.mode = mode;
          f.request.engine = engine;
        }),
      ),
    ).toMatchObject({ code: "invalid", message });
  const flow = await readImport(
    runJson((f) => {
      f.mode = "flow";
      f.request.engine = "flow";
    }),
    presetDoc(),
  );
  expect(flow.kind === "run" && flow.record.mode).toBe("flow");
});

test("readImport refuses a schema_version below 1", async () => {
  for (const make of [
    () => runJson((f) => (f.schema_version = 0)),
    () => asFile(JSON.stringify({ ...toDesignFile(presetDoc()), schema_version: 0 }), "d.json"),
  ])
    expect(await refusal(make())).toMatchObject({
      code: "unsupported_version",
      message: "This file's format version is not supported.",
    });
});
