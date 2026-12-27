// @vitest-environment node
import { expect, test } from "vitest";
import { linear, niceDomain, seqStep, yTicks } from "@/lib/charts/scale";

test("niceDomain rounds outward and widens a flat domain", () => {
  expect(niceDomain(3, 97)).toEqual([0, 100]);
  expect(niceDomain(5, 5)).toEqual([4, 6]);
});
test("yTicks gives round steps over the nice domain", () =>
  expect(yTicks(3, 97)).toEqual([0, 20, 40, 60, 80, 100]));
test("yTicks has no float noise for fractional steps", () =>
  expect(yTicks(0, 0.3)).toEqual([0, 0.05, 0.1, 0.15, 0.2, 0.25, 0.3]));
test("linear maps domain to range and a flat domain to the midpoint", () => {
  expect(linear([0, 10], [0, 100])(2.5)).toBe(25);
  expect(linear([4, 4], [0, 100])(4)).toBe(50);
});
test("seqStep spans 1 to 7 and puts a flat range in the middle", () => {
  expect([seqStep(0, 0, 70), seqStep(35, 0, 70), seqStep(70, 0, 70)]).toEqual([1, 4, 7]);
  expect(seqStep(3, 3, 3)).toBe(4);
});
