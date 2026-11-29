import { describe, expect, it } from "vitest";
import { PRESET_IDS, PRESETS, presetById, workspaceHref } from "@/lib/content/presets";

describe("presets", () => {
  it("lists the ten presets in spec order, the first four available", () => {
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
    ]);
    expect(PRESETS.filter((p) => p.available).map((p) => p.id)).toEqual(PRESET_IDS.slice(0, 4));
    expect(presetById("07-bucketed").title).toBe("Bucketed / sharded stock");
  });
  it("builds workspace links only for an available preset with a workspace path", () => {
    expect(workspaceHref("01-naive-rmw", null, null)).toBeNull();
    expect(workspaceHref("01-naive-rmw", null, "/sim/flashsale/")).toBe(
      "/sim/flashsale/#preset=01-naive-rmw",
    );
    expect(workspaceHref("01-naive-rmw", "alibaba-2012-mini", "/sim/flashsale/")).toBe(
      "/sim/flashsale/#preset=01-naive-rmw&scenario=alibaba-2012-mini",
    );
    expect(workspaceHref("05-group-commit", null, "/sim/flashsale/")).toBeNull();
  });
});
