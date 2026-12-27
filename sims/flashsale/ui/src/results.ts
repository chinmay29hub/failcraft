import { Validator } from "@cfworker/json-schema";
import type { Check, CheckId, DomainEvent, FlashSaleSummary } from "@failcraft/schema-ts";
import { fmtCount, fmtSeconds } from "./format";
import { SUMMARY_SCHEMA } from "./schema";

const summaryValidator = new Validator(SUMMARY_SCHEMA, "2020-12");

/** The engine's summary, or null when it does not match the generated schema (P3a-9). */
export function parseSummary(v: unknown): FlashSaleSummary | null {
  return summaryValidator.validate(v).valid ? (v as FlashSaleSummary) : null;
}

export const CHECK_ORDER: CheckId[] = [
  "oversold",
  "duplicate_orders",
  "per_user_limit",
  "fairness",
  "payment_order_match",
  "undersold",
];

export const CHECK_LABEL: Record<CheckId, string> = {
  oversold: "Oversold",
  undersold: "Undersold (false sold-out)",
  duplicate_orders: "Duplicate orders",
  per_user_limit: "Per-user limit",
  payment_order_match: "Payment ↔ order match",
  fairness: "Fairness",
};
export const CHECK_WHY: Record<CheckId, string> = {
  oversold: "Why it oversold",
  undersold: "Why it sold out early",
  duplicate_orders: "Why orders were duplicated",
  per_user_limit: "Why the limit broke",
  payment_order_match: "Why payments and orders disagree",
  fairness: "Why it was unfair",
};
export const CHECK_TAG: Record<CheckId, string> = {
  oversold: "OVERSOLD",
  undersold: "FALSE SOLD-OUT",
  duplicate_orders: "DUPLICATE",
  per_user_limit: "OVER LIMIT",
  payment_order_match: "MISMATCH",
  fairness: "UNFAIR",
};
export const CHECK_FIRST: Record<CheckId, string> = {
  oversold: "first oversell",
  undersold: "first false sold-out",
  duplicate_orders: "first duplicate",
  per_user_limit: "first limit breach",
  payment_order_match: "first mismatch",
  fairness: "first unfair win",
};

/** `Check` plus the flow engine's interval (Task 1b); generated.ts catches up on the next regen. */
export type EstimatedCheck = Check & { uncertainty?: { lo: number; hi: number } | null };

const fmtCheck = (c: Check, v: number): string =>
  c.id === "fairness" ? `${Math.round(v * 100)}%` : fmtCount(v);

export const checkValue = (c: EstimatedCheck): string =>
  `${c.estimate ? "≈ " : ""}${fmtCheck(c, c.value)}`;

export function checkInterval(c: EstimatedCheck): string | undefined {
  const u = c.uncertainty;
  return u ? `90% interval ${fmtCheck(c, u.lo)}–${fmtCheck(c, u.hi)}` : undefined;
}

const last = (g: DomainEvent[]) => g[g.length - 1].t_ns;

/** The check's witness groups as events: missing ids dropped, empty groups dropped, by time. */
export function witnessGroups(s: FlashSaleSummary, id: CheckId): DomainEvent[][] {
  const byId = new Map(s.witness_events.map((e) => [e.id, e]));
  const check = s.checks.find((c) => c.id === id);
  return (check?.witnesses ?? [])
    .map((g) => g.flatMap((eid) => byId.get(eid) ?? []))
    .filter((g) => g.length > 0)
    .sort((a, b) => last(a) - last(b));
}

export interface Marker {
  t_ns: number;
  check: CheckId;
  group: number;
}

/** One marker per witness group of each failing check, at the group's last event. */
export function violationMarkers(s: FlashSaleSummary): Marker[] {
  return s.checks
    .filter((c) => c.status === "fail")
    .flatMap((c) =>
      witnessGroups(s, c.id).map((g, group) => ({ t_ns: last(g), check: c.id, group })),
    )
    .sort((a, b) => a.t_ns - b.t_ns || CHECK_ORDER.indexOf(a.check) - CHECK_ORDER.indexOf(b.check));
}

export function firstViolationNs(s: FlashSaleSummary, id: CheckId): number | null {
  return violationMarkers(s).find((m) => m.check === id)?.t_ns ?? null;
}

/** Boxes with an event in any failing check's witness groups. */
export function hotBoxes(s: FlashSaleSummary): Set<string> {
  const hot = new Set<string>();
  for (const c of s.checks) {
    if (c.status !== "fail") continue;
    for (const g of witnessGroups(s, c.id)) for (const e of g) hot.add(e.box);
  }
  return hot;
}

/** The only reader of `DomainEvent.kind` (C6); exhaustive, so a new event type fails typecheck. */
export function eventView(e: DomainEvent): { op: string; sku?: string; detail: string } {
  const k = e.kind;
  switch (k.type) {
    case "read":
      return { op: "READ", sku: k.sku, detail: `stock = ${fmtCount(k.value)}` };
    case "write":
      return { op: "WRITE", sku: k.sku, detail: `stock = ${fmtCount(k.value)}` };
    case "lock_wait":
      return { op: "LOCK WAIT", sku: k.sku, detail: k.sku };
    case "lock_acquire":
      return { op: "LOCK", sku: k.sku, detail: k.sku };
    case "commit":
      return { op: "COMMIT", detail: "—" };
    case "abort":
      return { op: "ABORT", detail: k.reason.replaceAll("_", " ") };
    case "order_created":
      return { op: "ORDER", detail: `order #${k.order}` };
    case "payment_captured":
      return { op: "PAID", detail: "—" };
    case "payment_failed":
      return { op: "PAY FAIL", detail: "—" };
    case "rejected":
      return { op: "REJECT", detail: k.reason.replaceAll("_", " ") };
    case "restored":
      return { op: "RESTORE", sku: k.sku, detail: `stock = ${fmtCount(k.value)}` };
    case "arrive":
      return { op: "ARRIVE", detail: "—" };
    case "reserved":
      return { op: "RESERVE", sku: k.sku, detail: `stock → ${fmtCount(k.value)}` };
    case "published":
      return { op: "PUBLISH", detail: `msg #${k.message}` };
    case "delivered":
      return { op: "DELIVER", detail: `msg #${k.message}` };
    case "acked":
      return { op: "ACK", detail: `msg #${k.message}` };
    case "dead_lettered":
      return { op: "DLQ", detail: `msg #${k.message}` };
    case "worker_crashed":
      return { op: "CRASH", detail: "worker restarted" };
    case "payment_pending":
      return { op: "PAY PENDING", detail: "—" };
    case "payment_refunded":
      return { op: "REFUND", detail: "—" };
    case "webhook":
      return { op: "WEBHOOK", detail: k.status.replaceAll("_", " ") };
    case "expired":
      return { op: "EXPIRE", detail: `order #${k.order}` };
    case "reconciled":
      return { op: "RECONCILE", sku: k.sku, detail: `stock → ${fmtCount(k.value)}` };
    case "failover":
      return { op: "FAILOVER", detail: `lost ${fmtCount(k.lost)} acked writes` };
    case "lock_expired":
      return { op: "LOCK EXPIRE", sku: k.sku, detail: k.sku };
    default: {
      const never: never = k;
      return never;
    }
  }
}

export interface EventRow {
  time: string;
  req: string;
  op: string;
  detail: string;
  note?: string;
  violation: boolean;
}

export function eventRows(group: DomainEvent[], check: CheckId): EventRow[] {
  const reads: { sku: string; value: number; t_ns: number }[] = [];
  return group.map((e, i) => {
    const v = eventView(e);
    const row: EventRow = {
      time: fmtSeconds(e.t_ns, 6),
      req: `req#${e.attempt}`,
      op: v.op,
      detail: v.detail,
      violation: i === group.length - 1,
    };
    if (e.kind.type === "read") {
      const { sku, value } = e.kind;
      const prev = reads.findLast((r) => r.sku === sku && r.value === value);
      if (prev) row.note = `same value, ${Math.round((e.t_ns - prev.t_ns) / 1000)}µs later`;
      reads.push({ sku, value, t_ns: e.t_ns });
    }
    if (row.violation) row.detail += ` · ${CHECK_TAG[check]}`;
    return row;
  });
}
