import { expect, test } from "vitest";
import {
  canConnect,
  inferRole,
  linkKey,
  ROLE_LABEL,
  ROLE_TABLE,
  STRATEGY_LABEL,
  supportedIsolations,
  supportedStrategies,
} from "../src";
import { sampleParams } from "./fixtures";

const sample = sampleParams();

test("each (from, to) kind pair has at most one role", () => {
  const pairs = ROLE_TABLE.map(([f, , t]) => `${f}>${t}`);
  expect(new Set(pairs).size).toBe(pairs.length);
  expect(inferRole("checkout", "payment")).toBe("payment_provider");
  expect(inferRole("buyers", "postgres")).toBeNull();
  expect(ROLE_LABEL.stock_store).toBe("stock store");
  expect(linkKey({ from: "a", to: "b" })).toBe("a->b");
});

test("canConnect explains a disallowed link", () =>
  expect(canConnect(sample.design, "buyers", "pg")).toEqual({
    ok: false,
    reason: "Buyers can't connect to Postgres. Buyers connects to: Load balancer, Checkout.",
  }));

test("canConnect refuses a second HTTP link from buyers", () =>
  expect(canConnect(sample.design, "buyers", "checkout")).toEqual({
    ok: false,
    reason: "buyers already has an HTTP link (lb).",
  }));

test("canConnect: self, unknown, duplicate and sink", () => {
  const d = sample.design;
  expect(canConnect(d, "lb", "lb")).toEqual({
    ok: false,
    reason: "A box can't connect to itself.",
  });
  expect(canConnect(d, "lb", "nope")).toEqual({ ok: false, reason: "Unknown box." });
  expect(canConnect(d, "lb", "checkout")).toEqual({
    ok: false,
    reason: "lb is already connected to checkout.",
  });
  expect(canConnect(d, "pg", "pay")).toEqual({
    ok: false,
    reason: "Postgres has no outgoing links.",
  });
});

test("canConnect infers payment_provider and rejects a second stock store and a cycle", () => {
  const d = structuredClone(sample.design);
  d.links = d.links.filter((l) => l.role !== "payment_provider");
  expect(canConnect(d, "checkout", "pay")).toEqual({ ok: true, role: "payment_provider" });
  const full = sample.design;
  d.boxes.push({ ...(full.boxes[3] as object), id: "pg2" } as (typeof d.boxes)[number]);
  expect(canConnect(d, "checkout", "pg2")).toEqual({
    ok: false,
    reason: "checkout already has a stock store (pg).",
  });
  expect(canConnect(full, "checkout", "pay")).toMatchObject({ ok: false });
  const c = structuredClone(full);
  c.boxes.push({ id: "lb2", kind: "load_balancer", algorithm: "p2c" });
  c.links.push({ from: "lb", to: "lb2", role: "http" });
  expect(canConnect(c, "lb2", "lb")).toEqual({
    ok: false,
    reason: "That link would create a cycle.",
  });
  expect(canConnect(c, "lb2", "checkout")).toEqual({ ok: true, role: "http" });
});

test("a second payment provider is refused", () => {
  const d = structuredClone(sample.design);
  d.boxes.push({ ...(d.boxes[4] as object), id: "pay2" } as (typeof d.boxes)[number]);
  expect(canConnect(d, "checkout", "pay2")).toEqual({
    ok: false,
    reason: "checkout already has a payment provider (pay).",
  });
});

test("capabilities", () => {
  expect(supportedStrategies("postgres")).toHaveLength(4);
  expect(supportedIsolations("postgres")).toContain("serializable");
  expect(supportedStrategies("checkout")).toEqual([]);
  expect(supportedIsolations("buyers")).toEqual([]);
  expect(STRATEGY_LABEL.select_for_update).toBe("SELECT … FOR UPDATE");
});
