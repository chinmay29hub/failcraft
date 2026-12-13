import { expect, test } from "vitest";
import { boxKinds, CATALOGUE } from "../src";

test("every engine box kind has catalogue metadata", () =>
  expect(new Set(boxKinds())).toEqual(new Set(Object.keys(CATALOGUE))));

test("catalogue labels, icons and categories", () => {
  expect(CATALOGUE.buyers).toEqual({
    label: "Buyers",
    icon: "B",
    category: "Traffic",
    single: true,
  });
  expect(CATALOGUE.payment.icon).toBe("$");
  expect(CATALOGUE.load_balancer.single).toBe(false);
  expect(CATALOGUE.postgres.single).toBe(false);
});

test("p2b and p2d catalogue entries", () => {
  expect(CATALOGUE.cache_kv).toEqual({
    label: "Cache / KV",
    icon: "K",
    category: "Data",
    single: false,
  });
  expect(CATALOGUE.reservation_expiry.single).toBe(true);
  expect(CATALOGUE.deployment).toEqual({
    label: "Deployment",
    icon: "D",
    category: "Kubernetes",
    single: false,
  });
  expect(CATALOGUE.cluster.single).toBe(true);
});

test("p2c edge and bots catalogue entries", () => {
  expect(CATALOGUE.waiting_room).toEqual({
    label: "Waiting room",
    icon: "W",
    category: "Edge",
    single: true,
  });
});
