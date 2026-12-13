import type { DomainEvent, FlashSaleSummary } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import {
  CHECK_ORDER,
  checkInterval,
  checkValue,
  type EstimatedCheck,
  eventRows,
  eventView,
  firstViolationNs,
  hotBoxes,
  parseSummary,
  violationMarkers,
  witnessGroups,
} from "../src/results";

const ev = (
  id: number,
  t_ns: number,
  attempt: number,
  box: string,
  kind: DomainEvent["kind"],
): DomainEvent => ({ id, t_ns, box, buyer: attempt, attempt, kind });
const T = 2_401_203_000;
const events: DomainEvent[] = [
  ev(1, T, 1, "pg", { type: "read", sku: "sku-0", value: 1 }),
  ev(2, T + 6000, 2, "pg", { type: "read", sku: "sku-0", value: 1 }),
  ev(3, T + 30000, 1, "pg", { type: "write", sku: "sku-0", value: 0 }),
  ev(4, T + 90000, 2, "pg", { type: "write", sku: "sku-0", value: 0 }),
  ev(5, 5_000_000_000, 1, "checkout", { type: "order_created", order: 7 }),
  ev(6, 1_000_000_000, 3, "buyers", { type: "arrive" }),
];
const hist = { count: 0, max_ns: 0, p50_ns: 0, p95_ns: 0, p99_ns: 0 };
function summaryFixture(): FlashSaleSummary {
  return {
    checks: [
      { id: "fairness", status: "warn", value: 0.71, witnesses: [[6]] },
      { id: "oversold", status: "fail", value: 1, witnesses: [[5], [1, 2, 3, 4], [99]] },
      { id: "duplicate_orders", status: "pass", value: 0, witnesses: [] },
    ],
    witness_events: events,
    skus: [{ id: "sku-0", initial: 1, confirmed: 2, true_remaining: -1, row_value: 0 }],
    latency: hist,
  };
}

test("witnessGroups drops unknown ids and sorts by last event time", () => {
  const g = witnessGroups(summaryFixture(), "oversold");
  expect(g.map((x) => x.map((e) => e.id))).toEqual([[1, 2, 3, 4], [5]]);
});

test("violationMarkers covers only failing checks, in time order", () => {
  expect(violationMarkers(summaryFixture())).toEqual([
    { t_ns: T + 90000, check: "oversold", group: 0 },
    { t_ns: 5_000_000_000, check: "oversold", group: 1 },
  ]);
  expect(firstViolationNs(summaryFixture(), "oversold")).toBe(T + 90000);
  expect(firstViolationNs(summaryFixture(), "fairness")).toBeNull();
  expect([...hotBoxes(summaryFixture())].sort()).toEqual(["checkout", "pg"]);
});

test("CHECK_ORDER lists all six checks", () => expect(CHECK_ORDER).toHaveLength(6));

test("eventRows marks the violation and notes a repeated read", () => {
  const rows = eventRows(witnessGroups(summaryFixture(), "oversold")[0], "oversold");
  expect(rows[0]).toMatchObject({
    time: "2.401203s",
    req: "req#1",
    op: "READ",
    detail: "stock = 1",
  });
  expect(rows[1].note).toBe("same value, 6µs later");
  expect(rows[3]).toMatchObject({ op: "WRITE", detail: "stock = 0 · OVERSOLD", violation: true });
  expect(rows[2].violation).toBe(false);
});

test("eventView covers every event type", () => {
  expect(eventView({ ...events[0], kind: { type: "lock_wait", sku: "s" } })).toEqual({
    op: "LOCK WAIT",
    sku: "s",
    detail: "s",
  });
  expect(eventView({ ...events[0], kind: { type: "rejected", reason: "sold_out" } })).toMatchObject(
    {
      op: "REJECT",
      detail: "sold out",
    },
  );
  expect(eventView({ ...events[0], kind: { type: "commit" } })).toMatchObject({
    op: "COMMIT",
    detail: "—",
  });
  expect(eventView({ ...events[0], kind: { type: "reserved", sku: "s", value: 4 } })).toEqual({
    op: "RESERVE",
    sku: "s",
    detail: "stock → 4",
  });
  expect(eventView({ ...events[0], kind: { type: "failover", lost: 3 } })).toEqual({
    op: "FAILOVER",
    detail: "lost 3 acked writes",
  });
  expect(eventView({ ...events[0], kind: { type: "abort", reason: "connection_reset" } })).toEqual({
    op: "ABORT",
    detail: "connection reset",
  });
});

test("checkValue shows fairness as a percent", () => {
  expect(checkValue({ id: "fairness", status: "warn", value: 0.71, witnesses: [] })).toBe("71%");
  expect(checkValue({ id: "oversold", status: "fail", value: 1234, witnesses: [] })).toBe("1,234");
});

test("estimated check values and intervals", () => {
  const oversold: EstimatedCheck = {
    id: "oversold",
    status: "fail",
    value: 1234,
    estimate: true,
    witnesses: [],
    uncertainty: { lo: 900, hi: 1500 },
  };
  expect(checkValue(oversold)).toBe("≈ 1,234");
  expect(checkInterval(oversold)).toBe("90% interval 900–1,500");
  const fair: EstimatedCheck = {
    id: "fairness",
    status: "warn",
    value: 0.873,
    estimate: true,
    witnesses: [],
    uncertainty: { lo: 0.82, hi: 0.93 },
  };
  expect(checkValue(fair)).toBe("≈ 87%");
  expect(checkInterval(fair)).toBe("90% interval 82%–93%");
  const exact: EstimatedCheck = { id: "oversold", status: "pass", value: 3, witnesses: [] };
  expect(checkValue(exact)).toBe("3");
  expect(checkInterval(exact)).toBeUndefined();
});

test("parseSummary rejects a wrong shape", () => expect(parseSummary({ checks: "x" })).toBeNull());
test("parseSummary accepts a valid summary, with or without PD3's estimate flag", () => {
  const s = summaryFixture();
  expect(parseSummary(s)).toEqual(s);
  expect(parseSummary({ ...s, checks: [{ ...s.checks[0], estimate: false }] })).not.toBeNull();
});
