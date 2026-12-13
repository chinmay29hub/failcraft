import { describe, expect, it } from "vitest";
import { PRESET_IDS, PRESETS, presetById, workspaceHref } from "@/lib/content/presets";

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
    expect(PRESETS.filter((p) => p.available).map((p) => p.id)).toEqual([
      ...PRESET_IDS.slice(0, 8),
      ...PRESET_IDS.slice(10),
    ]);
    expect(presetById("07-bucketed").title).toBe("Bucketed / sharded stock");
    expect(presetById("11-k8s-hpa-spike").title).toBe("HPA versus a flash spike");
  });
  it("builds workspace links only for an available preset with a workspace path", () => {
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
    expect(workspaceHref("09-waiting-room", null, "/sim/flashsale/")).toBeNull();
  });
});
