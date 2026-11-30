export type FragmentState =
  | { kind: "share"; payload: string }
  | { kind: "run"; id: string }
  | { kind: "design"; id: string }
  | { kind: "preset"; id: string; scenario?: string }
  | { kind: "none" };

const ID = /^[A-Za-z0-9_-]{1,64}$/;
const PAYLOAD = /^[A-Za-z0-9_-]+$/;
const NONE: FragmentState = { kind: "none" };

/** Precedence d > run > design > preset; `scenario` only with `preset` (P4's deep link). */
export function parseFragment(hash: string): FragmentState {
  const q = new URLSearchParams(hash.startsWith("#") ? hash.slice(1) : hash);
  const d = q.get("d");
  if (d !== null) return PAYLOAD.test(d) ? { kind: "share", payload: d } : NONE;
  for (const kind of ["run", "design"] as const) {
    const id = q.get(kind);
    if (id !== null) return ID.test(id) ? { kind, id } : NONE;
  }
  const id = q.get("preset");
  if (id === null || !ID.test(id)) return NONE;
  const scenario = q.get("scenario");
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
