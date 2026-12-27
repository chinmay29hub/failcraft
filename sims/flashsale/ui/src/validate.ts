import type { BoxSpec, Design, Role } from "@failcraft/schema-ts";
import {
  LB_CAPABILITIES,
  supportedAlgorithms,
  supportedIsolationsFor,
  supportedStrategiesFor,
} from "./capabilities";
import type { BoxKind } from "./catalogue";
import { ROLE_TABLE } from "./roles";

export interface Issue {
  box?: string;
  message: string;
}

const MAX_LB_CHAIN = 4;
const IDENT = /^[a-z][a-z0-9-]{0,31}$/;

const EDGE_KINDS: BoxKind[] = ["cdn", "bot_filter", "rate_limiter", "waiting_room", "lottery"];
const EDGE_SET = new Set<BoxKind>(EDGE_KINDS);
const STORE_KINDS = new Set<BoxKind>(["postgres", "mysql", "distributed_sql", "nosql", "cache_kv"]);

function capName(b: BoxSpec): string {
  if (b.kind === "postgres" || b.kind === "mysql") return b.kind;
  if ("flavor" in b) return typeof b.flavor === "string" ? b.flavor : b.flavor.kind;
  return b.kind;
}

function poolerName(flavor: string): string {
  if (flavor === "pgbouncer") return "pgbouncer";
  if (flavor === "proxysql") return "proxysql";
  return "rds_proxy";
}

function fronts(flavor: string, targetKind: BoxKind): boolean {
  if (flavor === "pgbouncer") return targetKind === "postgres";
  if (flavor === "proxysql") return targetKind === "mysql";
  return targetKind === "postgres" || targetKind === "mysql";
}

/** `no_retry()` in the schema: one attempt, no backoff. */
const isNoRetry = (r?: { max_attempts: number; backoff: { kind: string } }) =>
  !r || (r.max_attempts === 1 && r.backoff.kind === "none");

function hasReplication(b: BoxSpec): boolean {
  // Aurora always has one reader (uniform 0 to 100 ms lag)
  if (b.kind === "distributed_sql" && b.flavor.kind === "aurora") return true;
  return (
    "replication" in b &&
    b.replication !== undefined &&
    (b.replication.kind === "async" || b.replication.kind === "sync")
  );
}

/**
 * Mirrors the graph & capability rules of `validate.rs` and `k8s/topo.rs`: engine wording verbatim.
 */
export function validateDesign(d: Design): Issue[] {
  const issues: Issue[] = [];
  const boxIssue = (box: string, rest: string) => issues.push({ box, message: `${box}: ${rest}` });
  const byId = new Map<string, BoxSpec>();
  const kinds = new Map<string, BoxKind>();

  for (const b of d.boxes) {
    if (kinds.has(b.id)) boxIssue(b.id, "duplicate box id");
    else {
      kinds.set(b.id, b.kind);
      byId.set(b.id, b);
    }
    if (!IDENT.test(b.id)) {
      boxIssue(b.id, "box ids use lowercase letters, digits and dashes (max 32).");
    }
  }

  const seen = new Set<string>();
  const known: typeof d.links = [];
  for (const l of d.links) {
    const missing = kinds.has(l.from) ? (kinds.has(l.to) ? undefined : l.to) : l.from;
    if (missing !== undefined) {
      issues.push({ message: `link ${l.from}->${l.to}: unknown box ${missing}` });
      continue;
    }
    const key = JSON.stringify([l.from, l.to, l.role]);
    if (seen.has(key)) {
      issues.push({ message: `link ${l.from}->${l.to}: duplicate ${l.role} link` });
      continue;
    }
    seen.add(key);
    known.push(l);
  }

  const out = new Map<string, Map<Role, string[]>>();
  const validLinks: typeof d.links = [];
  for (const l of known) {
    const f = kinds.get(l.from);
    const t = kinds.get(l.to);
    if (!ROLE_TABLE.some(([a, r, c]) => a === f && r === l.role && c === t)) {
      boxIssue(l.from, `${l.role} link to ${l.to} (${t}) not allowed`);
    } else {
      const roles = out.get(l.from) ?? new Map<Role, string[]>();
      roles.set(l.role, [...(roles.get(l.role) ?? []), l.to]);
      out.set(l.from, roles);
      validLinks.push(l);
    }
  }

  const buyers = d.boxes.filter((b) => b.kind === "buyers");
  if (buyers.length !== 1) {
    issues.push({ message: `design: expected exactly one buyers box, found ${buyers.length}` });
  }

  const to = (id: string, role: Role) => out.get(id)?.get(role) ?? [];
  const has = (id: string, role: Role) => to(id, role).length > 0;
  const into = (id: string, role: Role) => validLinks.some((l) => l.to === id && l.role === role);
  const callers = (id: string, role: Role) =>
    validLinks.filter((l) => l.to === id && l.role === role).map((l) => l.from);

  for (const b of buyers) {
    if (to(b.id, "http").length !== 1) boxIssue(b.id, "needs exactly one http link");
  }
  const bots = d.boxes.filter((b) => b.kind === "bots");
  if (bots.length > 1) issues.push({ message: "design: at most one bots box" });
  for (const b of bots) {
    if (to(b.id, "http").length !== 1) boxIssue(b.id, "needs exactly one http link");
  }
  for (const b of d.boxes) {
    if (!EDGE_SET.has(b.kind)) continue;
    if (to(b.id, "http").length !== 1) boxIssue(b.id, "needs exactly one http link");
    if (b.kind === "rate_limiter" && to(b.id, "ratelimit_backend").length > 1) {
      boxIssue(b.id, "at most one ratelimit_backend link");
    }
  }
  for (const k of EDGE_KINDS) {
    if (d.boxes.filter((b) => b.kind === k).length > 1) {
      issues.push({ message: `design: at most one ${k} box` });
    }
  }
  for (const b of d.boxes) {
    if ((b.kind === "load_balancer" || b.kind === "gateway") && to(b.id, "http").length === 0) {
      boxIssue(b.id, "needs at least one http target");
    }
  }

  const cycleAt = findCycle([...kinds.keys()], (id) => to(id, "http"));
  const chainCore = (id: string): string => {
    let cur = id;
    for (;;) {
      const k = kinds.get(cur);
      if (!k || !EDGE_SET.has(k)) return cur;
      const nextHop = to(cur, "http")[0];
      if (!nextHop) return cur;
      cur = nextHop;
    }
  };
  if (cycleAt !== undefined) boxIssue(cycleAt, "http links form a cycle");
  else if (buyers.length === 1) {
    const [front] = to(buyers[0].id, "http");
    if (front !== undefined) {
      const core = chainCore(front);
      if (lbDepth(core, kinds, (id) => to(id, "http")) > MAX_LB_CHAIN) {
        boxIssue(core, `more than ${MAX_LB_CHAIN} load balancers in a chain`);
      }
    }
    if (bots.length === 1) {
      const [botsFront] = to(bots[0].id, "http");
      if (botsFront !== undefined) {
        const core = chainCore(botsFront);
        if (lbDepth(core, kinds, (id) => to(id, "http")) > MAX_LB_CHAIN) {
          boxIssue(core, `more than ${MAX_LB_CHAIN} load balancers in a chain`);
        }
      }
    }
  }

  const reached = new Set<string>();
  const stack = buyers.map((b) => b.id);
  for (let v = stack.pop(); v !== undefined; v = stack.pop()) {
    if (reached.has(v)) continue;
    reached.add(v);
    stack.push(...to(v, "http"));
  }
  const edgeReached = new Set<string>(reached);
  const botStack = bots.map((b) => b.id);
  for (let v = botStack.pop(); v !== undefined; v = botStack.pop()) {
    if (edgeReached.has(v)) continue;
    edgeReached.add(v);
    botStack.push(...to(v, "http"));
  }
  for (const b of d.boxes) {
    if (EDGE_SET.has(b.kind) && !edgeReached.has(b.id)) {
      boxIssue(b.id, "not reachable from buyers or bots");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "checkout") {
      if (!reached.has(b.id)) boxIssue(b.id, "not reachable from buyers");
      if (to(b.id, "stock_store").length !== 1)
        boxIssue(b.id, "needs exactly one stock_store link");
      if (to(b.id, "payment_provider").length > 1) {
        boxIssue(b.id, "at most one payment_provider link");
      }
      if (to(b.id, "saga").length > 1) boxIssue(b.id, "at most one saga link");
      if (has(b.id, "saga") && has(b.id, "payment_provider")) {
        boxIssue(b.id, "a saga link and a payment_provider link both pay; pick one");
      }
    }
  }

  // P2b rule 1: poolers.
  for (const b of d.boxes) {
    if (b.kind === "connection_pooler") {
      const ups = to(b.id, "upstream");
      if (ups.length !== 1) boxIssue(b.id, "needs exactly one upstream link");
      else {
        const uk = kinds.get(ups[0]);
        if (uk && !fronts(b.flavor, uk)) {
          boxIssue(b.id, `${poolerName(b.flavor)} cannot front ${ups[0]} (${uk})`);
        }
      }
    }
  }
  const resolve = (id: string) =>
    kinds.get(id) === "connection_pooler" ? (to(id, "upstream")[0] ?? id) : id;

  // P2b rule 2: single stock store & order store.
  const sameStore = (role: Role): string | undefined => {
    let found: string | undefined;
    for (const l of validLinks) {
      if (l.role !== role) continue;
      const target = resolve(l.to);
      if (found === undefined) found = target;
      else if (found !== target) {
        issues.push({
          message: `design: every ${role} link must reach the same store (found ${found} and ${target})`,
        });
        return found;
      }
    }
    return found;
  };
  const stock = sameStore("stock_store");
  if (!stock) issues.push({ message: "design: needs a stock_store link" });
  const orderTarget = sameStore("order_store");
  const stockBox = stock ? byId.get(stock) : undefined;
  const kvStock = stockBox?.kind === "cache_kv";

  // P2b rule 3: where orders live.
  if (kvStock) {
    for (const b of d.boxes) {
      if (b.kind === "checkout" && !has(b.id, "order_store") && !has(b.id, "queue_producer")) {
        boxIssue(b.id, "a cache_kv stock store needs an order_store or queue_producer link");
      }
    }
  } else if (stock) {
    for (const b of d.boxes) {
      const os = to(b.id, "order_store")[0];
      if (os !== undefined && resolve(os) !== stock) {
        boxIssue(b.id, `order_store must reach the stock store ${stock}`);
      }
    }
  }
  const order = kvStock ? (orderTarget ?? stock) : stock;
  const checkoutDb = (id: string) =>
    !kvStock ? stock : has(id, "order_store") ? order : undefined;

  // P2b rule 4: direct publish vs outbox.
  for (const b of d.boxes) {
    if (b.kind !== "checkout") continue;
    const qp = to(b.id, "queue_producer");
    if (qp.length > 1) boxIssue(b.id, "at most one queue_producer link");
    if (qp.length === 0 || !checkoutDb(b.id)) continue;
    const relay = d.boxes.find(
      (r) =>
        r.kind === "outbox_relay" && to(r.id, "outbox_source").some((s) => resolve(s) === order),
    );
    if (relay) {
      boxIssue(b.id, `publishes directly and through outbox relay ${relay.id}; pick one`);
    }
  }

  // P2b rule 5: workers and queues.
  for (const b of d.boxes) {
    if (b.kind !== "worker") continue;
    if (to(b.id, "queue_consumer").length !== 1) {
      boxIssue(b.id, "needs exactly one queue_consumer link");
    }
    if (to(b.id, "order_store").length !== 1) boxIssue(b.id, "needs exactly one order_store link");
    if (has(b.id, "payment_provider") && !has(b.id, "stock_store")) {
      boxIssue(b.id, "a payment_provider link needs a stock_store link to restore stock");
    }
  }
  for (const b of d.boxes) {
    if (
      b.kind === "queue_stream" &&
      (!into(b.id, "queue_producer") || !into(b.id, "queue_consumer"))
    ) {
      boxIssue(b.id, "needs a queue_producer and a queue_consumer");
    }
  }

  // P2b rule 6: outbox relays.
  for (const b of d.boxes) {
    if (b.kind !== "outbox_relay") continue;
    const src = to(b.id, "outbox_source");
    const qp = to(b.id, "queue_producer");
    if (src.length !== 1 || qp.length !== 1) {
      boxIssue(b.id, "needs exactly one outbox_source and one queue_producer link");
    } else if (order && resolve(src[0]) !== order) {
      boxIssue(b.id, `outbox_source must reach the order store ${order}`);
    }
  }

  // P2b rules 7–8: redis_lock & replica stock checks.
  const redisLock = stockBox && "strategy" in stockBox && stockBox.strategy.kind === "redis_lock";
  for (const b of d.boxes) {
    if (b.kind !== "checkout") continue;
    const lock = has(b.id, "lock_backend");
    if (redisLock && !lock) boxIssue(b.id, "strategy redis_lock needs a lock_backend link");
    if (lock && !redisLock && stock)
      boxIssue(b.id, `lock_backend link needs strategy redis_lock on ${stock}`);
    if (b.stock_check === "replica" && stockBox && !hasReplication(stockBox)) {
      boxIssue(b.id, `stock_check replica needs replication on ${stockBox.id}`);
    }
  }

  // P2b rules 9–10: reconcilers & reservation expiry.
  for (const b of d.boxes) {
    if (b.kind !== "reconciler") continue;
    if (b.repair_stock && !(has(b.id, "stock_store") && has(b.id, "order_store"))) {
      boxIssue(b.id, "repair_stock needs a cache_kv stock_store link and an order_store link");
    }
    if (b.repair_payments && !(has(b.id, "order_store") && has(b.id, "payment_provider"))) {
      boxIssue(b.id, "repair_payments needs order_store and payment_provider links");
    }
  }
  for (const b of d.boxes) {
    if (b.kind !== "order_saga") continue;
    if (to(b.id, "payment_provider").length !== 1) {
      boxIssue(b.id, "needs exactly one payment_provider link");
    }
    if (b.slots === 0) boxIssue(b.id, "slots must be > 0");
    const owners = d.boxes.filter((c) => to(c.id, "saga").includes(b.id));
    if (owners.length === 0) boxIssue(b.id, "needs a checkout saga link");
    for (const c of owners) {
      if (c.kind === "checkout" && !isNoRetry(c.payment_retry)) {
        boxIssue(c.id, `payment_retry must stay at its default; ${b.id} sets the retry policy`);
      }
    }
  }
  const expiries = d.boxes.filter((b) => b.kind === "reservation_expiry");
  for (const b of expiries) {
    if (!has(b.id, "order_store") || !has(b.id, "stock_store")) {
      boxIssue(b.id, "needs order_store and stock_store links");
    }
  }
  if (expiries.length > 1) {
    issues.push({ message: "design: at most one reservation_expiry box" });
  }

  // P2d K8s graph rules 1..12 (matches k8s/topo.rs).
  if (d.boxes.filter((b) => b.kind === "cluster").length > 1) {
    issues.push({ message: "design: at most one cluster box" });
  }
  for (const b of d.boxes) {
    if (b.kind === "deployment" && to(b.id, "manages").length !== 1) {
      boxIssue(b.id, "needs exactly one manages link");
    }
  }
  for (const b of d.boxes) {
    if (
      b.kind === "deployment" &&
      (b.rollout.kind === "canary" || b.rollout.kind === "blue_green") &&
      to(b.id, "manages").some((t) => kinds.get(t) !== "checkout")
    ) {
      boxIssue(b.id, "canary and blue_green rollouts need a checkout workload");
    }
  }
  for (const b of d.boxes) {
    if ((b.kind === "checkout" || b.kind === "worker") && callers(b.id, "manages").length > 1) {
      boxIssue(b.id, "managed by more than one deployment");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "autoscaler" && to(b.id, "scales").length !== 1) {
      boxIssue(b.id, "needs exactly one scales link");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "deployment" && callers(b.id, "scales").length > 1) {
      boxIssue(b.id, "scaled by more than one autoscaler");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "health_probes" && to(b.id, "probes").length !== 1) {
      boxIssue(b.id, "needs exactly one probes link");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "deployment" && callers(b.id, "probes").length > 1) {
      boxIssue(b.id, "more than one health_probes box");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "service_mesh" && to(b.id, "sidecar").length !== 1) {
      boxIssue(b.id, "needs exactly one sidecar link");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "deployment" && callers(b.id, "sidecar").length > 1) {
      boxIssue(b.id, "more than one service_mesh box");
    }
  }
  for (const b of d.boxes) {
    if (b.kind !== "chaos") continue;
    const roleOk =
      b.target === "checkout"
        ? d.boxes.some((x) => x.kind === "checkout")
        : b.target === "stock_store"
          ? validLinks.some((l) => l.role === "stock_store")
          : validLinks.some((l) => l.role === "payment_provider");
    if (!roleOk) boxIssue(b.id, `no box plays ${b.target}`);
    if (
      b.fault.kind === "pod_kill" &&
      !d.boxes.some(
        (dep) =>
          dep.kind === "deployment" &&
          to(dep.id, "manages").some((t) => kinds.get(t) === "checkout"),
      )
    ) {
      boxIssue(b.id, "pod_kill needs a checkout managed by a deployment");
    }
  }

  // P2b rule 11: store capabilities.
  for (const b of d.boxes) {
    if (!STORE_KINDS.has(b.kind) || !("strategy" in b)) continue;
    const strategy = b.strategy.kind;
    if (!supportedStrategiesFor(b).includes(strategy)) {
      boxIssue(b.id, `strategy ${strategy} not supported by ${capName(b)}`);
    }
    if ("isolation" in b && !supportedIsolationsFor(b).includes(b.isolation)) {
      boxIssue(b.id, `isolation ${b.isolation} not supported by ${capName(b)}`);
    }
  }
  for (const b of d.boxes) {
    if (b.kind !== "load_balancer") continue;
    const tech = b.tech ?? "nginx";
    if (!supportedAlgorithms(tech).includes(b.algorithm)) {
      boxIssue(b.id, `algorithm ${b.algorithm} not supported by load_balancer tech ${tech}`);
    } else if (b.max_conn_per_backend === 0) {
      boxIssue(b.id, "max_conn_per_backend must be > 0");
    } else if (b.max_conn_per_backend !== undefined && !LB_CAPABILITIES[tech]?.maxConn) {
      boxIssue(b.id, `max_conn_per_backend not supported by load_balancer tech ${tech}`);
    }
  }
  return issues;
}

/** The box the engine's DFS names when it first meets an http cycle (roots and edges in order). */
function findCycle(ids: string[], next: (id: string) => string[]): string | undefined {
  const state = new Map<string, 1 | 2>();
  let hit: string | undefined;
  const visit = (v: string): boolean => {
    if (state.get(v) === 1) {
      hit = v;
      return true;
    }
    if (state.has(v)) return false;
    state.set(v, 1);
    if (next(v).some(visit)) return true;
    state.set(v, 2);
    return false;
  };
  ids.some(visit);
  return hit;
}

/** Load balancers / gateways on the longest http path starting at `id`. Call only on an acyclic graph. */
function lbDepth(id: string, kinds: Map<string, BoxKind>, next: (id: string) => string[]): number {
  const memo = new Map<string, number>();
  const go = (v: string): number => {
    const hit = memo.get(v);
    if (hit !== undefined) return hit;
    const isHop = kinds.get(v) === "load_balancer" || kinds.get(v) === "gateway";
    const d = Math.max(0, ...next(v).map(go)) + (isHop ? 1 : 0);
    memo.set(v, d);
    return d;
  };
  return go(id);
}
