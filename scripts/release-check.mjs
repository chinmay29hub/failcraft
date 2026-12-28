// Release gates. `check` (make release-check) and `freeze` (make freeze-goldens, owner only).
import { execFileSync } from "node:child_process";
import { cpSync, existsSync, mkdirSync, readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => readFileSync(join(root, p), "utf8");
const json = (p) => JSON.parse(read(p));
const goldenDir = "testdata/goldens";
const goldenFiles = (d) =>
  readdirSync(join(root, d))
    .filter((f) => f.endsWith(".json"))
    .sort();
const FIELDS = ["request", "result_hash", "output_hash", "events_processed"];

export const engineVersion = () => /^version = "([^"]+)"/m.exec(read("Cargo.toml"))?.[1];

// Every golden case must be recorded on the current engine version.
export function versionProblems(files, version) {
  return files.flatMap(([f, d]) =>
    d.cases
      .filter((c) => c.engine_version !== version)
      .map((c) => `${f}: ${c.name}: engine_version ${c.engine_version} != ${version}`),
  );
}

// Released cases may not change or vanish; new cases and files are allowed.
export function frozenProblems(released, current) {
  const out = [];
  for (const [f, d] of Object.entries(released)) {
    for (const c of d.cases) {
      const now = current[f]?.cases.find((x) => x.name === c.name);
      if (!now) out.push(`${f}: ${c.name}: missing`);
      else
        for (const k of FIELDS)
          if (JSON.stringify(now[k]) !== JSON.stringify(c[k]))
            out.push(`${f}: ${c.name}: ${k} changed`);
    }
  }
  return out;
}

const load = (dir) => Object.fromEntries(goldenFiles(dir).map((f) => [f, json(`${dir}/${f}`)]));

function freeze() {
  const v = engineVersion();
  const dest = `${goldenDir}/released/${v}`;
  if (existsSync(join(root, dest))) throw new Error(`goldens for ${v} are already frozen`);
  const bad = versionProblems(Object.entries(load(goldenDir)), v);
  if (bad.length) throw new Error(`goldens not recorded on engine ${v}:\n${bad.join("\n")}`);
  mkdirSync(join(root, dest), { recursive: true });
  for (const f of goldenFiles(goldenDir)) cpSync(join(root, goldenDir, f), join(root, dest, f));
  console.log(`froze ${goldenFiles(goldenDir).length} golden files for engine ${v} in ${dest}`);
}

function check() {
  const errs = [];
  const v = engineVersion();
  if (!v) errs.push("Cargo.toml: no version");
  const frozen = `${goldenDir}/released/${v}`;
  if (!existsSync(join(root, frozen)))
    errs.push(`engine ${v} has no frozen goldens: run make freeze-goldens`);
  else errs.push(...frozenProblems(load(frozen), load(goldenDir)));
  errs.push(...versionProblems(Object.entries(load(goldenDir)), v));

  const gen = "apps/web/lib/engine-version.generated.ts";
  if (existsSync(join(root, gen))) {
    const g = /ENGINE_VERSION = "([^"]+)"/.exec(read(gen))?.[1];
    if (g !== v) errs.push(`${gen} says ${g}, Cargo.toml says ${v}: run make engine-assets`);
  }
  for (const f of [
    ".goreleaser.yaml",
    "install.sh",
    "LICENSE",
    "engine-archive.json",
    ".github/workflows/release.yml",
  ]) {
    try {
      execFileSync("git", ["ls-files", "--error-unmatch", f], { cwd: root, stdio: "ignore" });
    } catch {
      errs.push(`${f} is not tracked by git`);
    }
  }
  const untracked = execFileSync("git", ["ls-files", "--others", "--exclude-standard"], {
    cwd: root,
    encoding: "utf8",
  })
    .split("\n")
    // Local-only folders (comma-separated prefixes); CI sets none, so a clean clone is still strict.
    .filter(
      (f) =>
        f && !(process.env.RELEASE_CHECK_SKIP ?? "").split(",").some((p) => p && f.startsWith(p)),
    )
    .join("\n");
  if (untracked) errs.push(`untracked files (commit or ignore them):\n${untracked}`);

  if (errs.length) {
    console.error(errs.map((e) => `release-check: ${e}`).join("\n"));
    process.exit(1);
  }
  console.log(`release-check: ok (engine ${v})`);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const cmd = process.argv[2];
  if (cmd === "freeze") freeze();
  else if (cmd === "check") check();
  else throw new Error("usage: release-check.mjs check | freeze");
}
