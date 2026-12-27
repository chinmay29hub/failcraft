import { readFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, test } from "vitest";
import { REPO_ROOT, readContent } from "../lib/content/read";

const STATUSES = ["default", "alternative", "model_only", "later", "out_of_scope"];

interface Entry {
  kind: string;
  tech: string;
  status: string;
  labels: string[];
  model: string | null;
  real: { docker: string | null; k8s: string | null; own: string | null };
  opt_in: string | null;
  arm64: boolean | null;
  strategies: string[] | null;
}

const manifest: { version: number; entries: Entry[] } = JSON.parse(
  readFileSync(join(REPO_ROOT, "testdata/flashsale/catalogue.json"), "utf8"),
);

const boxes = readContent("boxes").map((b) => {
  const fm = b.frontmatter as { kind: string; real_default: string; real_alternatives: string[] };
  return { kind: fm.kind, labels: [fm.real_default, ...fm.real_alternatives] };
});

describe("catalogue manifest", () => {
  test("every box-page technology is in the manifest", () => {
    expect(manifest.version).toBe(1);
    for (const box of boxes) {
      const mine = manifest.entries.filter((e) => e.kind === box.kind);
      for (const label of box.labels) {
        const hits = mine.filter((e) => e.labels.includes(label));
        expect(hits.length, `${box.kind}: "${label}"`).toBe(1);
      }
      // reverse: every manifest label is a box-page string of that kind
      for (const e of mine) {
        for (const label of e.labels) expect(box.labels, `${box.kind}/${e.tech}`).toContain(label);
      }
    }
  });

  test("every manifest kind has a box page and every status is legal", () => {
    const kinds = new Set(boxes.map((b) => b.kind));
    expect(kinds.size).toBeGreaterThan(0);
    const manifestKinds = new Set(manifest.entries.map((e) => e.kind));
    for (const kind of kinds) {
      expect(manifestKinds.has(kind), kind).toBe(true);
    }
    for (const e of manifest.entries) {
      expect(kinds.has(e.kind), e.kind).toBe(true);
      expect(STATUSES, `${e.kind}/${e.tech}`).toContain(e.status);
      if (e.status === "later" || e.status === "out_of_scope" || e.status === "model_only") {
        expect(e.real, `${e.kind}/${e.tech}`).toEqual({ docker: null, k8s: null, own: null });
      }
    }
    const keys = manifest.entries.map((e) => `${e.kind}/${e.tech}`);
    expect(keys).toEqual([...keys].sort());
    expect(new Set(keys).size).toBe(keys.length);
  });

  test("every spec §7.3 non-later alternative is P9-or-earlier", () => {
    expect(
      manifest.entries.filter(
        (e) => e.status === "alternative" && e.real.docker === null && e.real.k8s === null,
      ),
    ).toEqual([]);
    for (const e of manifest.entries.filter(
      (x) => x.status === "default" || x.status === "alternative",
    )) {
      expect(e.model, `${e.kind}/${e.tech}`).not.toBeNull();
    }
  });

  test("opt-in entries are exactly the source-available or spec-opt-in ones", () => {
    const optInTechs = manifest.entries
      .filter((e) => e.opt_in !== null)
      .map((e) => e.tech)
      .sort();
    expect(optInTechs).toEqual(["cockroachdb", "dynamodb", "redpanda", "vitess"]);
  });
});
