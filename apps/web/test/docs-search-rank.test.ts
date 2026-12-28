import { describe, expect, it } from "vitest";
import { rankResults } from "@/lib/docs-search-rank";

const r = (id: string, type: "page" | "heading" | "text", content: string) => ({
  id,
  url: `/${id}`,
  type,
  content,
});

describe("rankResults", () => {
  it("ranks title/heading matches for 'pool' above content-only matches", () => {
    const input = [
      r("checkout", "page", "Checkout"),
      r("checkout-t", "text", "uses a pool of workers"),
      r("pooler", "page", "Connection pooler"),
      r("pooler-h", "heading", "Sizing"),
      r("misc", "page", "Misc"),
      r("misc-h", "heading", "Thread pool"),
    ];
    expect(rankResults(input, "pool").map((x) => x.id)).toEqual([
      "pooler",
      "pooler-h",
      "misc",
      "misc-h",
      "checkout",
      "checkout-t",
    ]);
  });
  it("prefers word-prefix matches and is stable", () => {
    const input = [r("a", "page", "Prepool"), r("b", "page", "Pool sizing"), r("c", "page", "X")];
    expect(rankResults(input, "Pool").map((x) => x.id)).toEqual(["b", "a", "c"]);
  });
});
