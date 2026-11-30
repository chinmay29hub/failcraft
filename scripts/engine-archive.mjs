// Pack the current engine into release assets, and restore archived engines from them.
import { createHash } from "node:crypto";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  realpathSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

export const ENGINE_FILES = ["worker.js", "failcraft_engine_wasm_bg.wasm"];

const VERSION = /^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/;
const HTTPS = /^https:\/\/\S+$/;
const LOOPBACK = /^http:\/\/(127\.0\.0\.1|localhost|\[::1\])(:\d+)?\/\S*$/;
const SHA = /^[0-9a-f]{64}$/;

const sha256 = (buf) => createHash("sha256").update(buf).digest("hex");
const engineDir = (root) => join(root, "apps/web/public/engine");

export function validateManifest(obj) {
  const engines = obj?.engines;
  if (!Array.isArray(engines)) throw new Error("manifest: engines must be an array");
  const seen = new Set();
  for (const e of engines) {
    const name = `engine ${e?.version}`;
    if (typeof e?.version !== "string" || !VERSION.test(e.version))
      throw new Error(`${name}: invalid version`);
    if (seen.has(e.version)) throw new Error(`${name}: duplicate version`);
    seen.add(e.version);
    const base = e.base;
    if (
      typeof base !== "string" ||
      !(HTTPS.test(base) || LOOPBACK.test(base)) ||
      !base.endsWith("/")
    )
      throw new Error(`${name}: base must be an https URL (or http on loopback) ending in /`);
    for (const f of ENGINE_FILES) {
      if (!SHA.test(e.sha256?.[f] ?? ""))
        throw new Error(`${name}: sha256 for ${f} must be 64 hex`);
    }
  }
  return engines;
}

export function currentVersion(root) {
  const p = join(root, "apps/web/lib/engine-version.generated.ts");
  if (!existsSync(p)) throw new Error(`${p} missing: run make engine-assets`);
  const m = /ENGINE_VERSION = "([^"]+)"/.exec(readFileSync(p, "utf8"));
  if (!m) throw new Error(`${p}: ENGINE_VERSION not found`);
  return m[1];
}

export function pack({ root, outDir, base }) {
  const version = currentVersion(root);
  mkdirSync(outDir, { recursive: true });
  const sums = {};
  for (const f of ENGINE_FILES) {
    const src = join(engineDir(root), version, f);
    copyFileSync(src, join(outDir, `engine-${version}-${f}`));
    sums[f] = sha256(readFileSync(src));
  }
  const entry = { version, base, sha256: sums };
  validateManifest({ engines: [entry] });
  writeFileSync(join(outDir, "engine-entry.json"), `${JSON.stringify(entry)}\n`);
  return entry;
}

function present(dir, e) {
  return ENGINE_FILES.every((f) => {
    const p = join(dir, f);
    return existsSync(p) && sha256(readFileSync(p)) === e.sha256[f];
  });
}

export async function restore({ root, manifest, fetchFn = fetch }) {
  const engines = validateManifest(manifest);
  const restored = [];
  const skipped = [];
  if (engines.length === 0) return { restored, skipped };
  const current = currentVersion(root);
  const base = engineDir(root);
  for (const e of engines) {
    const dest = join(base, e.version);
    if (e.version === current || present(dest, e)) {
      skipped.push(e.version);
      continue;
    }
    mkdirSync(base, { recursive: true });
    const tmp = `${dest}.tmp-${process.pid}`;
    rmSync(tmp, { recursive: true, force: true });
    mkdirSync(tmp);
    try {
      for (const f of ENGINE_FILES) {
        const url = `${e.base}engine-${e.version}-${f}`;
        const res = await fetchFn(url);
        if (!res.ok) throw new Error(`engine ${e.version}: ${url} returned HTTP ${res.status}`);
        const buf = Buffer.from(await res.arrayBuffer());
        const got = sha256(buf);
        if (got !== e.sha256[f])
          throw new Error(`engine ${e.version}: ${f} sha256 ${got} != ${e.sha256[f]}`);
        writeFileSync(join(tmp, f), buf);
      }
      rmSync(dest, { recursive: true, force: true });
      renameSync(tmp, dest);
    } catch (err) {
      rmSync(tmp, { recursive: true, force: true });
      throw err;
    }
    restored.push(e.version);
  }
  return { restored, skipped };
}

async function main([cmd, ...args]) {
  const root = join(dirname(fileURLToPath(import.meta.url)), "..");
  if (cmd === "pack") {
    const bi = args.indexOf("--base");
    const outDir = args[0];
    if (!outDir || outDir.startsWith("--") || bi < 0 || !args[bi + 1])
      throw new Error("usage: engine-archive.mjs pack <outDir> --base <url>");
    console.log(JSON.stringify(pack({ root, outDir, base: args[bi + 1] })));
  } else if (cmd === "restore") {
    const manifest = JSON.parse(readFileSync(join(root, "engine-archive.json"), "utf8"));
    const { restored, skipped } = await restore({ root, manifest });
    if (restored.length + skipped.length === 0) console.log("engine-archive: nothing to restore");
    else console.log(`engine-archive: restored [${restored}] skipped [${skipped}]`);
  } else {
    throw new Error("usage: engine-archive.mjs pack <outDir> --base <url> | restore");
  }
}

// realpath: argv[1] keeps symlinks, import.meta.url does not
if (process.argv[1] && realpathSync(process.argv[1]) === fileURLToPath(import.meta.url)) {
  main(process.argv.slice(2)).catch((err) => {
    console.error(err.message);
    process.exit(1);
  });
}
