import assert from "node:assert/strict";
import { readdirSync, readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { frozenProblems, versionProblems } from "./release-check.mjs";

const root = join(dirname(fileURLToPath(import.meta.url)), "..");
const read = (p) => readFileSync(join(root, p), "utf8");
const wfDir = join(root, ".github/workflows");
const workflows = readdirSync(wfDir).filter((f) => f.endsWith(".yml"));

test("every workflow action is pinned to a full commit SHA", () => {
  const bad = [];
  for (const f of workflows)
    read(`.github/workflows/${f}`)
      .split("\n")
      .forEach((l, i) => {
        const m = /^\s*(?:-\s+)?uses:\s*(\S+)(.*)$/.exec(l);
        if (m && !m[1].startsWith("./") && !/@[0-9a-f]{40}$/.test(m[1])) bad.push(`${f}:${i + 1}`);
        else if (m && !m[1].startsWith("./") && !/^\s+#/.test(m[2]))
          bad.push(`${f}:${i + 1} (no version comment)`);
      });
  assert.deepEqual(bad, []);
});

test("no workflow uses pull_request_target or interpolates event text", () => {
  for (const f of workflows) {
    const t = read(`.github/workflows/${f}`);
    assert.ok(!t.includes("pull_request_target"), f);
    assert.ok(!t.includes("${{ github.event."), `${f} interpolates github.event.*`);
  }
});

test("only release.yml can mint OIDC tokens", () => {
  for (const f of workflows) {
    const n = (read(`.github/workflows/${f}`).match(/id-token: write/g) ?? []).length;
    assert.equal(n, f === "release.yml" ? 2 : 0, f);
  }
});

test("goreleaser archive names match install.sh", () => {
  assert.ok(
    read(".goreleaser.yaml").includes('name_template: "{{ .ProjectName }}_{{ .Os }}_{{ .Arch }}"'),
  );
  // biome-ignore lint/suspicious/noTemplateCurlyInString: literal shell text
  assert.ok(read("install.sh").includes("failcraft_${OS}_${CPU}.tar.gz"));
});

test("the cosign identity names the release workflow", () => {
  assert.ok(read("install.sh").includes("release\\\\.yml"));
  assert.ok(workflows.includes("release.yml"));
});

test("releases refuse unfrozen engines and missing services refs", () => {
  assert.ok(read(".github/workflows/release.yml").includes("testdata/goldens/released/"));
  assert.ok(read(".goreleaser.yaml").includes("FAILCRAFT_SERVICES_REF is required for a release"));
});

test("frozenProblems flags changed and removed cases, allows new ones", () => {
  const c = { name: "a", request: {}, result_hash: "1", output_hash: "2", events_processed: 3 };
  const rel = { "f.json": { cases: [c] } };
  assert.deepEqual(frozenProblems(rel, { "f.json": { cases: [c, { ...c, name: "new" }] } }), []);
  assert.deepEqual(frozenProblems(rel, { "f.json": { cases: [{ ...c, result_hash: "9" }] } }), [
    "f.json: a: result_hash changed",
  ]);
  assert.deepEqual(frozenProblems(rel, { "f.json": { cases: [] } }), ["f.json: a: missing"]);
});

test("versionProblems flags cases from another engine version", () => {
  assert.equal(
    versionProblems([["f", { cases: [{ name: "a", engine_version: "0.0.9" }] }]], "0.1.0").length,
    1,
  );
});
