import type { BoxSpec } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import {
  boxDefaults,
  canConnect,
  inferRole,
  linkKey,
  PRESETS,
  ROLE_LABEL,
  ROLE_TABLE,
  rolesFor,
  STRATEGY_LABEL,
  supportedIsolations,
  supportedIsolationsFor,
  supportedStrategies,
  supportedStrategiesFor,
} from "../src";
import { sampleParams } from "./fixtures";

const sample = sampleParams();

test("role candidates per kind pair follow ROLE_TABLE order", () => {
  expect(ROLE_TABLE.length).toBeGreaterThan(6);
  expect(rolesFor("checkout", "postgres")).toEqual(["stock_store", "order_store"]);
  expect(rolesFor("checkout", "cache_kv")).toEqual(["stock_store", "lock_backend"]);
  expect(rolesFor("worker", "queue_stream")).toEqual(["queue_consumer"]);
  expect(rolesFor("deployment", "checkout")).toEqual(["manages"]);
  expect(rolesFor("deployment", "worker")).toEqual(["manages"]);
  expect(inferRole("checkout", "payment")).toBe("payment_provider");
  expect(inferRole("buyers", "postgres")).toBeNull();
  expect(ROLE_LABEL.stock_store).toBe("stock store");
  expect(ROLE_LABEL.manages).toBe("manages");
  expect(linkKey({ from: "a", to: "b", role: "stock_store" })).toBe("a->b:stock_store");
});

test("canConnect picks the next free role", () => {
  const p08 = PRESETS.find((p) => p.id === "08-redis-queue");
  if (!p08) throw new Error("missing preset 08-redis-queue");
  const d = structuredClone(p08.design);
  d.links = d.links.filter((l) => !(l.from === "checkout" && l.to === "pg"));
  expect(canConnect(d, "checkout", "pg")).toEqual({ ok: true, role: "order_store" });
  expect(canConnect(d, "checkout", "pg", "stock_store")).toEqual({
    ok: false,
    reason: "checkout already has a stock store (kv).",
  });
});

test("canConnect explains a disallowed link", () =>
  expect(canConnect(sample.design, "buyers", "pg")).toEqual({
    ok: false,
    reason:
      "Buyers can't connect to Postgres. Buyers connects to: Load balancer, Checkout, Gateway, CDN, Bot filter, Rate limiter, Waiting room, Lottery.",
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
  expect(canConnect(d, "checkout", "pg2", "stock_store")).toEqual({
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
  expect(supportedStrategies("postgres")).toHaveLength(9);
  expect(supportedIsolations("postgres")).toContain("serializable");
  expect(supportedStrategies("checkout")).toEqual([]);
  expect(supportedIsolations("buyers")).toEqual([]);
  expect(STRATEGY_LABEL.select_for_update).toBe("SELECT … FOR UPDATE");
  expect(STRATEGY_LABEL.lua_reservation).toBe("Lua reservation");
});

test("capabilities follow the flavor", () => {
  const p08 = PRESETS.find((p) => p.id === "08-redis-queue");
  if (!p08) throw new Error("missing preset 08-redis-queue");
  const mc = { ...p08.design.boxes[3], flavor: "memcached" } as BoxSpec;
  expect(supportedStrategiesFor(mc)).toEqual(["kv_decr"]);
  expect(
    supportedIsolationsFor({
      ...(boxDefaults("distributed_sql") as object),
      id: "d",
      kind: "distributed_sql",
      flavor: { kind: "tidb", tso_time: { kind: "constant", ns: 1 } },
    } as BoxSpec),
  ).not.toContain("serializable");
});

test("edge links", () => {
  const d: Parameters<typeof canConnect>[0] = {
    boxes: [
      { id: "buyers", kind: "buyers" },
      { id: "room", kind: "waiting_room", ...(boxDefaults("waiting_room") as object) } as BoxSpec,
      { id: "lb", kind: "load_balancer", algorithm: "round_robin" },
    ],
    links: [],
  };
  expect(canConnect(d, "buyers", "room")).toEqual({ ok: true, role: "http" });
  const lbRoom = canConnect(d, "lb", "room");
  expect(lbRoom.ok).toBe(false);
  if (!lbRoom.ok) {
    expect(lbRoom.reason).toContain("Load balancer connects to: Load balancer, Checkout, Gateway.");
  }
  expect(inferRole("rate_limiter", "cache_kv")).toBe("ratelimit_backend");
  d.links.push({ from: "room", to: "lb", role: "http" });
  expect(canConnect(d, "room", "lb")).toEqual({
    ok: false,
    reason: "room is already connected to lb.",
  });
  d.boxes.push({ id: "lb2", kind: "load_balancer", algorithm: "p2c" });
  expect(canConnect(d, "room", "lb2")).toEqual({
    ok: false,
    reason: "room already has an HTTP link (lb).",
  });
});

test("a second role between the same pair is allowed; the same role is not", () => {
  const d = structuredClone(sample.design);
  const co = d.boxes.find((b) => b.kind === "checkout");
  const pg = d.boxes.find((b) => b.kind === "postgres");
  if (!co || !pg) throw new Error("fixture lacks checkout/postgres");
  d.links = d.links.filter((l) => !(l.from === co.id && l.to === pg.id));
  d.links.push({ from: co.id, to: pg.id, role: "stock_store" });
  expect(canConnect(d, co.id, pg.id)).toEqual({ ok: true, role: "order_store" });
  expect(canConnect(d, co.id, pg.id, "order_store")).toEqual({ ok: true, role: "order_store" });
  expect(canConnect(d, co.id, pg.id, "stock_store")).toEqual({
    ok: false,
    reason: `${co.id} is already connected to ${pg.id}.`,
  });
  d.links.push({ from: co.id, to: pg.id, role: "order_store" });
  expect(canConnect(d, co.id, pg.id).ok).toBe(false);
});
