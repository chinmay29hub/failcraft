import { expect, test } from "vitest";
import { autoLayout } from "../src";
import { sampleParams } from "./fixtures";

const sample = sampleParams();

test("autoLayout places boxes by longest path and is deterministic", () => {
  const l = autoLayout(sample.design);
  expect(l.buyers).toEqual({ x: 40, y: 40 });
  expect(l.checkout.x).toBe(40 + 2 * 280);
  expect(autoLayout(sample.design)).toEqual(l);
});

test("boxes in one layer stack by design order; a cycle terminates", () => {
  const l = autoLayout(sample.design);
  expect(l.pg).toEqual({ x: 40 + 3 * 280, y: 40 });
  expect(l.pay).toEqual({ x: 40 + 3 * 280, y: 240 });
  const c = structuredClone(sample.design);
  c.links.push(
    { from: "lb", to: "lb", role: "http" },
    { from: "checkout", to: "lb", role: "http" },
  );
  expect(Object.keys(autoLayout(c))).toHaveLength(5);
});
