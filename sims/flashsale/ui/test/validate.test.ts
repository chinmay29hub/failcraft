import { expect, test } from "vitest";
import { validateDesign } from "../src";
import vectors from "./validation-vectors.json";

test("validateDesign agrees with every vector", () => {
  expect(vectors.cases.length).toBe(56);
  for (const c of vectors.cases) {
    const issues = validateDesign(c.design as never);
    expect(issues.length === 0, c.name).toBe(c.ok);
    if (!c.ok) expect(issues[0].message, c.name).toBe(c.message);
  }
});

test("box-scoped issues carry the box id and start with it", () => {
  const c = vectors.cases.find((v) => v.name === "unreachable-checkout");
  const issues = validateDesign(c?.design as never);
  const hit = issues.find((i) => i.message.includes("not reachable"));
  expect(hit?.box).toBeDefined();
  expect(hit?.message.startsWith(`${hit?.box}: `)).toBe(true);
});

test("the P2a rules use the engine's exact messages", () => {
  for (const name of ["two-stock-stores", "duplicate-link"]) {
    const c = vectors.cases.find((v) => v.name === name);
    expect(validateDesign(c?.design as never).map((i) => i.message)).toEqual([c?.message]);
  }
});

test("k8s rule messages start with the box id", () => {
  for (const name of ["chaos-absent-role", "two-autoscalers"]) {
    const c = vectors.cases.find((v) => v.name === name);
    const issues = validateDesign(c?.design as never);
    expect(issues.length, name).toBeGreaterThan(0);
    expect(issues[0].message, name).toBe(c?.message);
    expect(issues[0].box, name).toBeDefined();
    expect(issues[0].message.startsWith(`${issues[0].box}: `), name).toBe(true);
  }
});

test("rejects a malformed id", () => {
  const c = vectors.cases.find((v) => v.name === "sample");
  const d = structuredClone(c?.design) as { boxes: { id: string }[] };
  d.boxes[4].id = "Pay_1";
  expect(validateDesign(d as never).map((i) => i.message)).toContain(
    "Pay_1: box ids use lowercase letters, digits and dashes (max 32).",
  );
});
