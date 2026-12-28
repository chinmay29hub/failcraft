import { describe, expect, it } from "vitest";
import {
  PRESET_IDS,
  PRESETS,
  type PresetId,
  presetById,
  ROLE_ORDER,
  workspaceHref,
} from "@/lib/content/presets";

describe("presets", () => {
  it("lists all seventeen presets in order, with P2a, P2b and k8s available", () => {
    expect(PRESETS.map((p) => p.id)).toEqual([
      "01-naive-rmw",
      "02-select-for-update",
      "03-optimistic-retry",
      "04-conditional-update",
      "05-group-commit",
      "06-row-per-unit",
      "07-bucketed",
      "08-redis-queue",
      "09-waiting-room",
      "10-lottery",
      "11-k8s-hpa-spike",
      "12-k8s-rolling-headroom",
      "13-k8s-sidecar-limit",
      "14-k8s-replica-connections",
      "15-k8s-deploy-smaller",
      "16-k8s-liveness-db",
      "17-k8s-retry-amplification",
    ]);
    expect(PRESETS.filter((p) => p.available).map((p) => p.id)).toEqual([...PRESET_IDS]);
    expect(presetById("07-bucketed").title).toBe("Bucketed / sharded stock");
    expect(presetById("11-k8s-hpa-spike").title).toBe("HPA versus a flash spike");
  });
  it("builds workspace links for a preset only with a workspace path", () => {
    expect(workspaceHref("01-naive-rmw", null, null)).toBeNull();
    expect(workspaceHref("01-naive-rmw", null, "/sim/flashsale/")).toBe(
      "/sim/flashsale/#preset=01-naive-rmw",
    );
    expect(workspaceHref("01-naive-rmw", "alibaba-2012-mini", "/sim/flashsale/")).toBe(
      "/sim/flashsale/#preset=01-naive-rmw&scenario=alibaba-2012-mini",
    );
    expect(workspaceHref("05-group-commit", null, "/sim/flashsale/")).toBe(
      "/sim/flashsale/#preset=05-group-commit",
    );
    expect(workspaceHref("11-k8s-hpa-spike", "k8s-flash-spike", "/sim/flashsale/")).toBe(
      "/sim/flashsale/#preset=11-k8s-hpa-spike&scenario=k8s-flash-spike",
    );
    expect(workspaceHref("09-waiting-room", null, "/sim/flashsale/")).toBe(
      "/sim/flashsale/#preset=09-waiting-room",
    );
  });
});

describe("preset roles", () => {
  it("gives every preset a role and a beginner-readable expectation", () => {
    for (const p of PRESETS) {
      expect(ROLE_ORDER, p.id).toContain(p.role);
      expect(p.expect.length, p.id).toBeGreaterThan(20);
    }
  });
  it("matches what a default run of the engine shows (checked by hand, 2026-12)", () => {
    const role = (id: string) => presetById(id as PresetId).role;
    expect(role("01-naive-rmw")).toBe("breaks");
    for (const id of ["02-select-for-update", "03-optimistic-retry", "04-conditional-update"])
      expect(role(id)).toBe("fixes");
    expect(role("07-bucketed")).toBe("trade-off");
    expect(role("08-redis-queue")).toBe("trade-off");
    expect(PRESETS.filter((p) => p.role === "incident").map((p) => p.id)).toEqual(
      PRESET_IDS.slice(10),
    );
  });
});
