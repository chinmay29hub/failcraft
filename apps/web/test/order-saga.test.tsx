import { validateDesign } from "@failcraft/sim-flashsale-ui";
import { render, screen } from "@testing-library/react";
import { expect, test } from "vitest";
import { Inspector } from "@/components/workspace/inspector/inspector";
import { params } from "@/lib/workspace/load";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { presetDoc, withStore } from "./fixtures";

/** Preset 04 with its payment link routed through an order saga. */
function sagaDesign() {
  const d = structuredClone(params(presetDoc("04-conditional-update")).design);
  d.boxes.push({
    id: "saga",
    kind: "order_saga",
    retry: { max_attempts: 3, backoff: { kind: "fixed", ms: 50 } },
  });
  d.links = d.links.filter((l) => l.role !== "payment_provider");
  d.links.push(
    { from: "checkout", to: "saga", role: "saga" },
    { from: "saga", to: "pay", role: "payment_provider" },
  );
  return d;
}

test("checkout -> saga -> payment validates; a saga without a checkout does not", () => {
  expect(validateDesign(sagaDesign())).toEqual([]);
  const orphan = sagaDesign();
  orphan.links = orphan.links.filter((l) => l.role !== "saga");
  expect(validateDesign(orphan).some((i) => i.box === "saga")).toBe(true);
});

test("the inspector shows the saga's retry settings", () => {
  const store = createWorkspaceStore(presetDoc());
  store.getState().addBox("order_saga", { x: 0, y: 0 });
  render(withStore(<Inspector />, store));
  expect(screen.getByText("Payment retries")).toBeVisible();
});
