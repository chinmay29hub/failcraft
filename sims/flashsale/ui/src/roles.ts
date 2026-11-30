import type { Design, Role } from "@failcraft/schema-ts";
import { type BoxKind, CATALOGUE } from "./catalogue";

/** Allowed (from kind, role, to kind) links; mirrors `ROLE_TABLE` in validate.rs. */
export const ROLE_TABLE: readonly (readonly [BoxKind, Role, BoxKind])[] = [
  ["buyers", "http", "load_balancer"],
  ["buyers", "http", "checkout"],
  ["load_balancer", "http", "load_balancer"],
  ["load_balancer", "http", "checkout"],
  ["checkout", "stock_store", "postgres"],
  ["checkout", "payment_provider", "payment"],
];

export const ROLE_LABEL: Record<Role, string> = {
  http: "HTTP",
  stock_store: "stock store",
  payment_provider: "payment provider",
};

export const inferRole = (from: BoxKind, to: BoxKind): Role | null =>
  ROLE_TABLE.find(([f, , t]) => f === from && t === to)?.[1] ?? null;

export const linkKey = (l: { from: string; to: string }): string => `${l.from}->${l.to}`;

export type ConnectResult = { ok: true; role: Role } | { ok: false; reason: string };

const no = (reason: string): ConnectResult => ({ ok: false, reason });

/** The first failing reason, in the order the UI explains it. */
export function canConnect(d: Design, from: string, to: string): ConnectResult {
  if (from === to) return no("A box can't connect to itself.");
  const a = d.boxes.find((b) => b.id === from);
  const b = d.boxes.find((x) => x.id === to);
  if (!a || !b) return no("Unknown box.");
  if (d.links.some((l) => l.from === from && l.to === to)) {
    return no(`${from} is already connected to ${to}.`);
  }
  const role = inferRole(a.kind, b.kind);
  if (!role) {
    const fl = CATALOGUE[a.kind].label;
    const targets = [
      ...new Set(ROLE_TABLE.filter(([f]) => f === a.kind).map(([, , t]) => CATALOGUE[t].label)),
    ];
    return no(
      targets.length
        ? `${fl} can't connect to ${CATALOGUE[b.kind].label}. ${fl} connects to: ${targets.join(", ")}.`
        : `${fl} has no outgoing links.`,
    );
  }
  const existing = d.links.find((l) => l.from === from && l.role === role);
  if (existing) {
    if (role === "http" && a.kind === "buyers") {
      return no(`${from} already has an HTTP link (${existing.to}).`);
    }
    if (role === "stock_store") return no(`${from} already has a stock store (${existing.to}).`);
    if (role === "payment_provider") {
      return no(`${from} already has a payment provider (${existing.to}).`);
    }
  }
  // Would `from -> to` close a loop? Yes if `to` already reaches `from`.
  const seen = new Set<string>();
  const stack = [to];
  for (let v = stack.pop(); v !== undefined; v = stack.pop()) {
    if (v === from) return no("That link would create a cycle.");
    if (seen.has(v)) continue;
    seen.add(v);
    for (const l of d.links) if (l.from === v) stack.push(l.to);
  }
  return { ok: true, role };
}
