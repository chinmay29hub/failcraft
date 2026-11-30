import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { ENGINE_FILES, pack, restore, validateManifest } from "./engine-archive.mjs";

const WASM = "failcraft_engine_wasm_bg.wasm";
const sha = (b) => createHash("sha256").update(b).digest("hex");

// A fake repo root: generated version file + engine files for `version`.
function fakeRoot(version, files = {}) {
  const root = mkdtempSync(join(tmpdir(), "fc-engine-"));
  mkdirSync(join(root, "apps/web/lib"), { recursive: true });
  writeFileSync(
    join(root, "apps/web/lib/engine-version.generated.ts"),
    `export const ENGINE_VERSION = "${version}";\n`,
  );
  const dir = join(root, "apps/web/public/engine", version);
  mkdirSync(dir, { recursive: true });
  for (const f of ENGINE_FILES) writeFileSync(join(dir, f), files[f] ?? `${version}:${f}`);
  return root;
}

const entry = (over = {}) => ({
  version: "0.0.9",
  base: "https://example.com/dl/",
  sha256: { "worker.js": "a".repeat(64), [WASM]: "b".repeat(64) },
  ...over,
});

test("validateManifest rejects a traversal version", () => {
  assert.throws(() => validateManifest({ engines: [entry({ version: "../x" })] }), /version/);
});

test("validateManifest rejects an http base off loopback", () => {
  assert.throws(
    () => validateManifest({ engines: [entry({ base: "http://example.com/" })] }),
    /https/,
  );
});

test("validateManifest rejects a short sha and duplicate versions", () => {
  const short = entry({ sha256: { "worker.js": "abc", [WASM]: "b".repeat(64) } });
  assert.throws(() => validateManifest({ engines: [short] }), /sha256/);
  assert.throws(() => validateManifest({ engines: [entry(), entry()] }), /duplicate/);
});

test("pack writes both files and an entry whose hashes match", () => {
  const root = fakeRoot("0.1.0");
  const outDir = join(root, "out");
  const e = pack({ root, outDir, base: "https://example.com/r/" });
  for (const f of ENGINE_FILES) {
    const src = readFileSync(join(root, "apps/web/public/engine/0.1.0", f));
    assert.deepEqual(readFileSync(join(outDir, `engine-0.1.0-${f}`)), src);
    assert.equal(e.sha256[f], sha(src));
  }
  assert.equal(e.version, "0.1.0");
  assert.deepEqual(JSON.parse(readFileSync(join(outDir, "engine-entry.json"), "utf8")), e);
});

// Packs a fake 0.0.9 and serves it; `tamper` rewrites the wasm bytes after packing.
async function serve9(tamper) {
  const src = fakeRoot("0.0.9");
  const outDir = join(src, "out");
  const e = pack({ root: src, outDir, base: "http://127.0.0.1/" });
  let hits = 0;
  const server = createServer((req, res) => {
    hits++;
    const name = decodeURIComponent(req.url.slice(1));
    let body = readFileSync(join(outDir, name));
    if (tamper && name.endsWith(WASM)) body = Buffer.from("tampered");
    res.end(body);
  });
  await new Promise((r) => server.listen(0, "127.0.0.1", r));
  e.base = `http://127.0.0.1:${server.address().port}/`;
  return { e, src, server, hits: () => hits };
}

test("restore downloads, verifies and skips the current version", async () => {
  const { e, src, server } = await serve9(false);
  try {
    const root = fakeRoot("0.1.0");
    const cur = { ...e, version: "0.1.0" };
    const res = await restore({ root, manifest: { engines: [e, cur] } });
    assert.deepEqual(res, { restored: ["0.0.9"], skipped: ["0.1.0"] });
    for (const f of ENGINE_FILES) {
      assert.deepEqual(
        readFileSync(join(root, "apps/web/public/engine/0.0.9", f)),
        readFileSync(join(src, "apps/web/public/engine/0.0.9", f)),
      );
    }
  } finally {
    server.close();
  }
});

test("restore refuses a tampered file and writes nothing for that version", async () => {
  const { e, server } = await serve9(true);
  try {
    const root = fakeRoot("0.1.0");
    await assert.rejects(
      restore({ root, manifest: { engines: [e] } }),
      (err) => err.message.includes(WASM) && err.message.includes("!="),
    );
    const engineDir = join(root, "apps/web/public/engine");
    assert.equal(existsSync(join(engineDir, "0.0.9")), false);
    assert.deepEqual(
      readdirSync(engineDir).filter((n) => n.includes(".tmp-")),
      [],
    );
  } finally {
    server.close();
  }
});

test("restore is idempotent", async () => {
  const { e, server, hits } = await serve9(false);
  try {
    const root = fakeRoot("0.1.0");
    await restore({ root, manifest: { engines: [e] } });
    const before = hits();
    const res = await restore({ root, manifest: { engines: [e] } });
    assert.equal(hits(), before);
    assert.deepEqual(res.skipped, ["0.0.9"]);
    assert.deepEqual(res.restored, []);
  } finally {
    server.close();
  }
});

test("CLI runs (and fails on bad usage) when invoked through a symlinked dir", () => {
  const link = join(mkdtempSync(join(tmpdir(), "fc-link-")), "scripts");
  symlinkSync(dirname(fileURLToPath(import.meta.url)), link);
  const r = spawnSync(process.execPath, [join(link, "engine-archive.mjs"), "bogus"], {
    encoding: "utf8",
  });
  assert.equal(r.status, 1);
  assert.match(r.stderr, /usage: engine-archive\.mjs/);
});
