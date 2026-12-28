import type { Design, Role } from "@failcraft/schema-ts";
import { type BoxKind, CATALOGUE } from "./catalogue";

const SQL: readonly BoxKind[] = ["postgres", "mysql", "distributed_sql"];
const DB: readonly BoxKind[] = [...SQL, "connection_pooler"];
const STOCK: readonly BoxKind[] = [...SQL, "nosql", "cache_kv", "connection_pooler"];
const EDGE: readonly BoxKind[] = ["cdn", "bot_filter", "rate_limiter", "waiting_room", "lottery"];

const expand = (
  from: BoxKind,
  role: Role,
  targets: readonly BoxKind[],
): (readonly [BoxKind, Role, BoxKind])[] => targets.map((t) => [from, role, t] as const);

/** Allowed (from kind, role, to kind) links; mirrors `ROLE_TABLE` in validate.rs. */
export const ROLE_TABLE: readonly (readonly [BoxKind, Role, BoxKind])[] = [
  ...expand("buyers", "http", ["load_balancer", "checkout", "gateway", ...EDGE]),
  ...expand("load_balancer", "http", ["load_balancer", "checkout", "gateway"]),
  ...expand("gateway", "http", ["load_balancer", "checkout"]),
  ...expand("deployment", "manages", ["checkout", "worker"]),
  ["autoscaler", "scales", "deployment"],
  ["health_probes", "probes", "deployment"],
  ["service_mesh", "sidecar", "deployment"],
  ...expand("checkout", "stock_store", STOCK),
  ["checkout", "payment_provider", "payment"],
  ["checkout", "saga", "order_saga"],
  ["order_saga", "payment_provider", "payment"],
  ...expand("checkout", "order_store", DB),
  ["checkout", "queue_producer", "queue_stream"],
  ["checkout", "lock_backend", "cache_kv"],
  ...expand("connection_pooler", "upstream", SQL),
  ["worker", "queue_consumer", "queue_stream"],
  ...expand("worker", "order_store", DB),
  ...expand("worker", "stock_store", STOCK),
  ["worker", "payment_provider", "payment"],
  ...expand("outbox_relay", "outbox_source", DB),
  ["outbox_relay", "queue_producer", "queue_stream"],
  ["reconciler", "stock_store", "cache_kv"],
  ...expand("reconciler", "order_store", DB),
  ["reconciler", "payment_provider", "payment"],
  ...expand("reservation_expiry", "order_store", DB),
  ...expand("reservation_expiry", "stock_store", STOCK),
  ...expand("bots", "http", ["load_balancer", "checkout", ...EDGE]),
  ...EDGE.flatMap((from) =>
    expand(from, "http", [...EDGE.filter((to) => to !== from), "load_balancer", "checkout"]),
  ),
  ["rate_limiter", "ratelimit_backend", "cache_kv"],
];

export const ROLE_LABEL: Record<Role, string> = {
  http: "HTTP",
  stock_store: "stock store",
  payment_provider: "payment provider",
  saga: "saga",
  order_store: "order store",
  queue_producer: "queue producer",
  queue_consumer: "queue consumer",
  lock_backend: "lock backend",
  outbox_source: "outbox source",
  upstream: "upstream",
  manages: "manages",
  scales: "scales",
  probes: "probes",
  sidecar: "sidecar",
  ratelimit_backend: "rate-limit backend",
};

export const rolesFor = (from: BoxKind, to: BoxKind): Role[] =>
  ROLE_TABLE.filter(([f, , t]) => f === from && t === to).map(([, r]) => r);

export const inferRole = (from: BoxKind, to: BoxKind): Role | null => rolesFor(from, to)[0] ?? null;

// The role is part of the key: one box may link to another twice (expiry -> pg as order and stock store).
export const linkKey = (l: { from: string; to: string; role: string }): string =>
  `${l.from}->${l.to}:${l.role}`;

export type ConnectResult = { ok: true; role: Role } | { ok: false; reason: string };

const no = (reason: string): ConnectResult => ({ ok: false, reason });

function checkRoleRules(
  d: Design,
  from: string,
  to: string,
  aKind: BoxKind,
  role: Role,
): string | null {
  const existing = d.links.find((l) => l.from === from && l.role === role);
  if (existing) {
    if (role === "http" && (aKind === "buyers" || aKind === "bots" || EDGE.includes(aKind))) {
      return `${from} already has an HTTP link (${existing.to}).`;
    }
    if (role === "ratelimit_backend") {
      return `${from} already has a rate-limit backend (${existing.to}).`;
    }
    if (role === "stock_store") return `${from} already has a stock store (${existing.to}).`;
    if (role === "payment_provider")
      return `${from} already has a payment provider (${existing.to}).`;
    if (role === "order_store") return `${from} already has an order store (${existing.to}).`;
    if (role === "queue_producer" || role === "queue_consumer") {
      return `${from} already has a queue (${existing.to}).`;
    }
    if (role === "lock_backend") return `${from} already has a lock backend (${existing.to}).`;
    if (role === "outbox_source") return `${from} already has an outbox source (${existing.to}).`;
    if (role === "upstream") return `${from} already has an upstream (${existing.to}).`;
    if (role === "manages") return `${from} already manages a workload (${existing.to}).`;
    if (role === "scales") return `${from} already scales a deployment (${existing.to}).`;
    if (role === "probes") return `${from} already probes a deployment (${existing.to}).`;
    if (role === "sidecar") return `${from} already attaches a sidecar (${existing.to}).`;
  }
  const incoming = d.links.find((l) => l.to === to && l.role === role);
  if (incoming) {
    if (role === "manages") return `${to} is already managed by ${incoming.from}.`;
    if (role === "scales") return `${to} is already scaled by ${incoming.from}.`;
    if (role === "probes") return `${to} already has health probes (${incoming.from}).`;
    if (role === "sidecar") return `${to} already has a service mesh (${incoming.from}).`;
  }
  return null;
}

/** The first failing reason, in the order the UI explains it. */
export function canConnect(
  d: Design,
  from: string,
  to: string,
  explicitRole?: Role,
): ConnectResult {
  if (from === to) return no("A box can't connect to itself.");
  const a = d.boxes.find((b) => b.id === from);
  const b = d.boxes.find((x) => x.id === to);
  if (!a || !b) return no("Unknown box.");
  const candidates = rolesFor(a.kind, b.kind);
  // Only the exact from/to/role triple is a duplicate; another role between the pair is fine.
  const linked = (r: Role) => d.links.some((l) => l.from === from && l.to === to && l.role === r);
  if (explicitRole ? linked(explicitRole) : candidates.length > 0 && candidates.every(linked)) {
    return no(`${from} is already connected to ${to}.`);
  }
  if (!candidates.length || (explicitRole && !candidates.includes(explicitRole))) {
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
  let chosen: Role | undefined;
  let firstError: string | undefined;
  for (const r of explicitRole ? [explicitRole] : candidates.filter((c) => !linked(c))) {
    const err = checkRoleRules(d, from, to, a.kind, r);
    if (!err) {
      chosen = r;
      break;
    }
    firstError ??= err;
  }
  if (!chosen) return no(firstError ?? `${from} can't connect to ${to}.`);
  // Would `from -> to` close a loop? Yes if `to` already reaches `from`.
  const seen = new Set<string>();
  const stack = [to];
  for (let v = stack.pop(); v !== undefined; v = stack.pop()) {
    if (v === from) return no("That link would create a cycle.");
    if (seen.has(v)) continue;
    seen.add(v);
    for (const l of d.links) if (l.from === v) stack.push(l.to);
  }
  return { ok: true, role: chosen };
}
