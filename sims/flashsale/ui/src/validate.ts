import type { Design, Role } from "@failcraft/schema-ts";
import { supportedIsolations, supportedStrategies } from "./capabilities";
import type { BoxKind } from "./catalogue";
import { ROLE_TABLE } from "./roles";

export interface Issue {
  box?: string;
  message: string;
}

const MAX_LB_CHAIN = 4;
const IDENT = /^[a-z][a-z0-9-]{0,31}$/;

/**
 * Mirrors the graph rules of `validate.rs`: engine wording verbatim, issues in the engine's check
 * order (so `issues[0]` is the engine's first error), every issue reported. Value rules (counts,
 * probabilities, pool cap, unique_constraint limits) stay engine-only: the engine reports them at
 * Run with the box id (P3a-8).
 */
export function validateDesign(d: Design): Issue[] {
  const issues: Issue[] = [];
  const boxIssue = (box: string, rest: string) => issues.push({ box, message: `${box}: ${rest}` });
  const kinds = new Map<string, BoxKind>();

  for (const b of d.boxes) {
    if (kinds.has(b.id)) boxIssue(b.id, "duplicate box id");
    else kinds.set(b.id, b.kind);
    if (!IDENT.test(b.id)) {
      boxIssue(b.id, "box ids use lowercase letters, digits and dashes (max 32).");
    }
  }

  // Unknown endpoints and duplicates first, then the role table over the survivors (as the engine).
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
  // Links with an allowed role feed the graph rules.
  const out = new Map<string, Map<Role, string[]>>();
  for (const l of known) {
    const f = kinds.get(l.from);
    const t = kinds.get(l.to);
    if (!ROLE_TABLE.some(([a, r, c]) => a === f && r === l.role && c === t)) {
      boxIssue(l.from, `${l.role} link to ${l.to} (${t}) not allowed`);
    } else {
      const roles = out.get(l.from) ?? new Map<Role, string[]>();
      roles.set(l.role, [...(roles.get(l.role) ?? []), l.to]);
      out.set(l.from, roles);
    }
  }

  const buyers = d.boxes.filter((b) => b.kind === "buyers");
  if (buyers.length !== 1)
    issues.push({ message: `design: expected exactly one buyers box, found ${buyers.length}` });
  if (d.boxes.filter((b) => b.kind === "postgres").length > 1)
    issues.push({ message: "design: at most one postgres box in P2a" });

  const to = (id: string, role: Role) => out.get(id)?.get(role) ?? [];

  for (const b of buyers) {
    if (to(b.id, "http").length !== 1) boxIssue(b.id, "needs exactly one http link");
  }
  for (const b of d.boxes) {
    if (b.kind === "load_balancer" && to(b.id, "http").length === 0) {
      boxIssue(b.id, "needs at least one http target");
    }
  }

  const cycleAt = findCycle([...kinds.keys()], (id) => to(id, "http"));
  if (cycleAt !== undefined) boxIssue(cycleAt, "http links form a cycle");
  else if (buyers.length === 1) {
    const [front] = to(buyers[0].id, "http");
    if (front !== undefined && lbDepth(front, kinds, (id) => to(id, "http")) > MAX_LB_CHAIN) {
      boxIssue(front, `more than ${MAX_LB_CHAIN} load balancers in a chain`);
    }
  }

  const reached = new Set<string>();
  const stack = buyers.map((b) => b.id);
  for (let v = stack.pop(); v !== undefined; v = stack.pop()) {
    if (reached.has(v)) continue;
    reached.add(v);
    stack.push(...to(v, "http"));
  }
  for (const b of d.boxes) {
    if (b.kind === "checkout") {
      if (!reached.has(b.id)) boxIssue(b.id, "not reachable from buyers");
      if (to(b.id, "stock_store").length !== 1)
        boxIssue(b.id, "needs exactly one stock_store link");
      if (to(b.id, "payment_provider").length > 1)
        boxIssue(b.id, "at most one payment_provider link");
    }
  }
  for (const b of d.boxes) {
    if (b.kind === "postgres") {
      const strategy = b.strategy.kind;
      if (!supportedStrategies(b.kind).includes(strategy)) {
        boxIssue(b.id, `strategy ${strategy} not supported by postgres`);
      }
      if (!supportedIsolations(b.kind).includes(b.isolation)) {
        boxIssue(b.id, `isolation ${b.isolation} not supported by postgres`);
      }
    }
  }
  return issues;
}

/** The box the engine's DFS names when it first meets an http cycle (roots and edges in order). */
function findCycle(ids: string[], next: (id: string) => string[]): string | undefined {
  const state = new Map<string, 1 | 2>(); // 1 on the stack, 2 done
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

/** Load balancers on the longest http path starting at `id`. Call only on an acyclic graph. */
function lbDepth(id: string, kinds: Map<string, BoxKind>, next: (id: string) => string[]): number {
  const memo = new Map<string, number>();
  const go = (v: string): number => {
    const hit = memo.get(v);
    if (hit !== undefined) return hit;
    const d = Math.max(0, ...next(v).map(go)) + (kinds.get(v) === "load_balancer" ? 1 : 0);
    memo.set(v, d);
    return d;
  };
  return go(id);
}
