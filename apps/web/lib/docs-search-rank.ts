import type { SortedResult } from "fumadocs-core/search";

const norm = (s: string) => s.toLowerCase();

/** 0 = no title/heading hit, 1 = contains the query, 2 = a word starts with it. */
function score(text: string, q: string): number {
  const t = norm(text);
  if (!t.includes(q)) return 0;
  return new RegExp(`(^|[^a-z0-9])${q.replace(/[.*+?^${}()|[\]\\]/g, "\\$&")}`).test(t) ? 2 : 1;
}

/**
 * Re-rank flat search results (each page hit followed by its section hits): groups whose page
 * title or heading matches the query come before content-only matches. Stable otherwise; section
 * hits stay under their page.
 */
export function rankResults<T extends SortedResult<string>>(results: T[], query: string): T[] {
  const q = norm(query.trim());
  if (!q) return results;
  const groups: T[][] = [];
  for (const r of results) {
    if (r.type === "page" || groups.length === 0) groups.push([r]);
    else groups[groups.length - 1].push(r);
  }
  const scored = groups.map((g, i) => ({
    g,
    i,
    s: Math.max(...g.filter((r) => r.type !== "text").map((r) => score(r.content, q))),
  }));
  scored.sort((a, b) => b.s - a.s || a.i - b.i);
  return scored.flatMap((x) => x.g);
}
