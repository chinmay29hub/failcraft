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
  expect(CATALOGUE.postgres.single).toBe(true);
});
