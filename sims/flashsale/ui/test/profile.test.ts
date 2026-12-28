import { readFileSync } from "node:fs";
import type { Design, Environment } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import { applyPatch, DEFAULT_SCENARIO } from "../src/presets";
import {
  applyProfile,
  fmtDist,
  ProfileError,
  PUBLISHED_PROFILE,
  parseProfile,
  profileSourceLabel,
} from "../src/profile";
import { validateParams } from "../src/schema";

function fixture<T>(path: string): T {
  return JSON.parse(readFileSync(new URL(`../../../../testdata/${path}`, import.meta.url), "utf8"));
}

const applyCases = fixture<{
  cases: {
    name: string;
    design: string;
    profile: unknown;
    changed: number;
    expect: Record<string, unknown>;
  }[];
}>("calibration/apply-profile.json").cases;

test.each(applyCases)("apply profile - $name", (vector) => {
  const design = fixture<Design>(vector.design);
  const before = structuredClone(design);
  const p = parseProfile(
    typeof vector.profile === "string" ? fixture(vector.profile) : vector.profile,
  );
  const result = applyProfile(design, p);
  expect(result.changed).toBe(vector.changed);
  expect(result.design).toEqual(applyPatch(before, vector.expect));
  expect(design).toEqual(before);
});

const invalid = fixture<{
  base: string;
  cases: { name: string; set: Record<string, unknown>; error: string }[];
}>("calibration/invalid-profiles.json");

test.each(invalid.cases)("invalid profile - $name", (vector) => {
  const raw = applyPatch(fixture(invalid.base), vector.set);
  expect(() => parseProfile(raw)).toThrow(ProfileError);
  expect(() => parseProfile(raw)).toThrow(vector.error);
});

test("profile parsing rejects unknown fields in sources and measurements", () => {
  const source = applyPatch(PUBLISHED_PROFILE, { "/components/0/sources/0/extra": true });
  expect(() => parseProfile(source)).toThrow('unknown field "extra"');
  const measured = {
    ...PUBLISHED_PROFILE,
    measurements: [
      {
        component: "postgres",
        metric: "stmt_ns",
        concurrency: 1,
        ops_per_sec: 10,
        latency: { count: 1, p50_ns: 10, p95_ns: 10, p99_ns: 10, max_ns: 10 },
        extra: true,
      },
    ],
  };
  expect(() => parseProfile(measured)).toThrow('unknown field "extra"');
});

test("applying a profile defers malformed distributions to design validation", () => {
  const p = parseProfile(
    applyPatch(PUBLISHED_PROFILE, { "/components/0/stmt_time": { kind: "invalid" } }),
  );
  const design = fixture<Design>("flashsale/presets/04-conditional-update.json");
  const result = applyProfile(design, p);
  expect(result.changed).toBe(1);
  expect(validateParams({ design: result.design, scenario: DEFAULT_SCENARIO })).not.toBeNull();
});

test("distribution key order does not change the field count", () => {
  const design = fixture<Design>("flashsale/presets/04-conditional-update.json");
  const p = parseProfile(
    applyPatch(PUBLISHED_PROFILE, {
      "/components/0/stmt_time": { mean_ns: 300_000, kind: "exponential" },
    }),
  );
  expect(applyProfile(design, p)).toEqual({ design, changed: 0 });
});

test("published profile parses and labels", () => {
  const p = parseProfile(PUBLISHED_PROFILE);
  expect(p.id).toBe("published");
  expect(profileSourceLabel(p)).toBe("From published benchmarks and docs");
});

test("calibrated labels name the machine", () => {
  const raw = { ...PUBLISHED_PROFILE, source: "calibrated", created: "2026-12-01T03:00:00Z" };
  const machine: Environment = {
    target: "docker",
    cli_version: "dev",
    compose_version: "",
    docker_arch: "arm64",
    docker_cpus: 8,
    docker_mem_bytes: 1024,
    docker_os: "linux",
    docker_version: "",
    host_arch: "arm64",
    host_os: "darwin",
    images: {},
  };
  expect(profileSourceLabel(parseProfile({ ...raw, machine }))).toBe(
    "Calibrated on darwin/arm64, 8 CPUs, 2026-12-01",
  );
  expect(
    profileSourceLabel(parseProfile({ ...raw, machine: { ...machine, own_postgres: "17.2" } })),
  ).toBe("Calibrated on your Postgres 17.2, 2026-12-01");
  expect(profileSourceLabel(parseProfile(raw))).toBe("Calibrated 2026-12-01");
});

test("fmtDist formats the four wire variants", () => {
  expect(fmtDist({ kind: "constant", ns: 500_000 })).toBe("0.50ms");
  expect(fmtDist({ kind: "uniform", min_ns: 100_000, max_ns: 500_000 })).toBe(
    "uniform 0.10ms–0.50ms",
  );
  expect(fmtDist({ kind: "exponential", mean_ns: 300_000 })).toBe("exponential, mean 0.30ms");
  expect(fmtDist({ kind: "log_normal", median_ns: 180_000, sigma: 0.6 })).toBe(
    "log-normal, median 0.18ms, σ 0.6",
  );
});

test("parseProfile rejects a negative timing at import", () => {
  const bad = structuredClone(PUBLISHED_PROFILE) as unknown as {
    components: { stmt_time: unknown }[];
  };
  bad.components[0].stmt_time = { kind: "exponential", mean_ns: -5 };
  expect(() => parseProfile(bad)).toThrow(/stmt_time\.mean_ns must not be negative/);
});
