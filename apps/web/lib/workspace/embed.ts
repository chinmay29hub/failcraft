import { SITE_URL, WORKSPACE_PATH } from "../site";
import { type FragmentState, fragmentFor, parseFragment } from "./fragment";
import { defaultDoc, type LoadDeps, type LoadResult, loadFromFragment } from "./load";

export const EMBED_ONLY = "Embeds open presets and share links only.";

/**
 * The fragment wins. The query is read only for `preset` and `scenario`, so a design never
 * travels in a query string (P10-14).
 */
export function embedState(hash: string, search: string): FragmentState {
  const q = new URLSearchParams(search.replace(/^\?/, ""));
  const safe = new URLSearchParams();
  for (const k of ["preset", "scenario"]) {
    const v = q.get(k);
    if (v !== null) safe.set(k, v);
  }
  return parseFragment(hash.replace(/^#/, "") || safe.toString());
}

/** Never touches storage: saved runs and designs live in the visitor's browser, not the post's. */
export async function embedLoad(state: FragmentState, deps?: LoadDeps): Promise<LoadResult> {
  if (state.kind === "run" || state.kind === "design")
    return { doc: defaultDoc(), notice: { tone: "error", text: EMBED_ONLY } };
  if (state.kind === "none") return { doc: defaultDoc() };
  return loadFromFragment(state, deps);
}

export function embedHref(state: FragmentState): string {
  const base = WORKSPACE_PATH ?? "/sim/flashsale/";
  if (state.kind === "preset") return base + fragmentFor(state);
  return state.kind === "share" ? base + fragmentFor(state) : base;
}

const ESC: Record<string, string> = {
  "&": "&amp;",
  "<": "&lt;",
  ">": "&gt;",
  '"': "&quot;",
  "'": "&#39;",
};
const attr = (s: string) => s.replace(/[&<>"']/g, (c) => ESC[c]);

export function embedSnippet(encoded: string, name: string): string {
  return `<iframe src="${SITE_URL}/embed/#d=${attr(encoded)}" title="${attr(`Failcraft: ${name}`)}" width="100%" height="460" style="border:0;border-radius:12px" loading="lazy"></iframe>`;
}
