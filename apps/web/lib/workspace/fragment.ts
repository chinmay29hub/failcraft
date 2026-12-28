export type FragmentState =
  | { kind: "share"; payload: string }
  | { kind: "run"; id: string }
  | { kind: "design"; id: string }
  | { kind: "preset"; id: string; scenario?: string }
  | { kind: "none" };

const ID = /^[A-Za-z0-9_-]{1,64}$/;
const NONE: FragmentState = { kind: "none" };

/** Precedence d > run > design > preset; `scenario` only with `preset` (P4's deep link). */
export function parseFragment(hash: string): FragmentState {
  const q = new URLSearchParams(hash.startsWith("#") ? hash.slice(1) : hash);
  const d = q.get("d");
  // A malformed payload still opens as a share, so the loader shows "damaged" instead of the default.
  if (d !== null) return { kind: "share", payload: d };
  for (const kind of ["run", "design"] as const) {
    const id = q.get(kind);
    if (id !== null) return ID.test(id) ? { kind, id } : NONE;
  }
  const id = q.get("preset");
  if (id === null || !ID.test(id)) return NONE;
  const scenario = q.get("scenario");
  // An old `autorun=1` is ignored: opening a link never runs anything.
  if (scenario === null) return { kind: "preset", id };
  return ID.test(scenario) ? { kind: "preset", id, scenario } : NONE;
}

/** Same string P4's `workspaceHref` puts after the `#`. */
export function fragmentFor(s: Exclude<FragmentState, { kind: "none" }>): string {
  const q = new URLSearchParams();
  if (s.kind === "share") q.set("d", s.payload);
  else {
    q.set(s.kind, s.id);
    if (s.kind === "preset" && s.scenario !== undefined) q.set("scenario", s.scenario);
  }
  return `#${q}`;
}

export const TAB_IDS = [
  "workspace",
  "experiments",
  "compare",
  "runs",
  "calibration",
  "report",
] as const;
export type TabId = (typeof TAB_IDS)[number];

/** `#tab=compare`, alone or beside `preset=`/`run=`/…; null when absent or unknown. */
export function parseTab(hash: string): TabId | null {
  const t = new URLSearchParams(hash.startsWith("#") ? hash.slice(1) : hash).get("tab");
  return TAB_IDS.find((id) => id === t) ?? null;
}

/** `hash` with its tab set (the default tab is left out); everything else is kept. */
export function withTab(hash: string, tab: TabId): string {
  const q = new URLSearchParams(hash.startsWith("#") ? hash.slice(1) : hash);
  if (tab === "workspace") q.delete("tab");
  else q.set("tab", tab);
  const s = q.toString();
  return s ? `#${s}` : "";
}
