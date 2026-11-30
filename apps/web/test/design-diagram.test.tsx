import { autoLayout } from "@failcraft/sim-flashsale-ui";
import { render, screen } from "@testing-library/react";
import { expect, test, vi } from "vitest";
import { DesignDiagram } from "@/components/workspace/report/design-diagram";
import { params } from "@/lib/workspace/load";
import { presetDoc } from "./fixtures";

const rectOf = (g: Element) => {
  const r = g.querySelector("rect") as SVGRectElement;
  const n = (a: string) => Number(r.getAttribute(a));
  return { x: n("x"), y: n("y"), w: n("width"), h: n("height") };
};

test("the diagram draws one node per box and one edge per link inside its viewBox", () => {
  const doc = presetDoc();
  const { container } = render(<DesignDiagram design={params(doc).design} layout={doc.layout} />);
  const svg = screen.getByRole("img", { name: "Design diagram: 5 boxes, 4 links" });
  const boxes = container.querySelectorAll("[data-box]");
  expect(boxes).toHaveLength(5);
  expect(container.querySelectorAll("[data-link]")).toHaveLength(4);
  const [, , vw, vh] = (svg.getAttribute("viewBox") as string).split(" ").map(Number);
  const rects = [...boxes].map(rectOf);
  for (const r of rects) {
    expect(r).toMatchObject({ w: 200, h: 72 });
    expect(r.x).toBeGreaterThanOrEqual(24);
    expect(r.y).toBeGreaterThanOrEqual(24);
    expect(r.x + r.w).toBeLessThanOrEqual(vw - 24);
    expect(r.y + r.h).toBeLessThanOrEqual(vh - 24);
  }
  // The top-left box sits at (24, 24); the viewBox is the bounding box plus 24 on each side.
  expect(Math.min(...rects.map((r) => r.x))).toBe(24);
  expect(Math.min(...rects.map((r) => r.y))).toBe(24);
  expect(Math.max(...rects.map((r) => r.x + r.w))).toBe(vw - 24);
  expect(Math.max(...rects.map((r) => r.y + r.h))).toBe(vh - 24);
  const checkout = container.querySelector('[data-box="checkout"]') as Element;
  expect([...checkout.querySelectorAll("text")].map((t) => t.textContent)).toEqual([
    "checkout",
    "Checkout",
  ]);
});

test("boxes missing from the layout get auto-layout positions", () => {
  const doc = presetDoc();
  const design = params(doc).design;
  const auto = autoLayout(design);
  // Only the first box is placed, far from where auto-layout would put it.
  const first = design.boxes[0].id;
  const { container } = render(
    <DesignDiagram design={design} layout={{ [first]: { x: -1000, y: -1000 } }} />,
  );
  const at = (id: string) => rectOf(container.querySelector(`[data-box="${id}"]`) as Element);
  expect(at(first)).toMatchObject({ x: 24, y: 24 });
  // Every other box keeps its auto-layout offset from the placed one.
  for (const b of design.boxes.slice(1))
    expect(at(b.id)).toMatchObject({
      x: auto[b.id].x + 1000 + 24,
      y: auto[b.id].y + 1000 + 24,
    });
});

test("links sharing endpoints but not role get separate keys, curves and labels", () => {
  // Preset 06 links expiry -> pg twice (order_store and stock_store), but the web's
  // Role type and catalogue cannot express it yet, so preset 01 gets a second
  // checkout -> pg link with another role.
  const base = params(presetDoc()).design;
  const design = {
    ...base,
    links: [...base.links, { from: "checkout", to: "pg", role: "payment_provider" as const }],
  };
  const errors = vi.spyOn(console, "error").mockImplementation(() => {});
  const { container } = render(<DesignDiagram design={design} layout={{}} />);
  // React reports duplicate keys through console.error.
  expect(errors).not.toHaveBeenCalled();
  errors.mockRestore();
  expect(container.querySelectorAll("[data-link]")).toHaveLength(5);
  const pair = [...container.querySelectorAll('[data-link^="checkout->pg:"]')];
  expect(pair.map((p) => p.getAttribute("data-link"))).toEqual([
    "checkout->pg:stock_store",
    "checkout->pg:payment_provider",
  ]);
  const label = (p: Element) => p.parentElement?.querySelector("text") as Element;
  expect(pair.map((p) => label(p).textContent)).toEqual(["stock store", "payment provider"]);
  expect(new Set(pair.map((p) => label(p).getAttribute("y"))).size).toBe(2);
  expect(new Set(pair.map((p) => p.getAttribute("d"))).size).toBe(2);
  // A lone link keeps the centred curve.
  const lone = container.querySelector('[data-link="buyers->lb:http"]') as Element;
  const [, sy, , , , ty] = (lone.getAttribute("d") as string).match(/-?[\d.]+/g)?.map(Number) ?? [];
  expect(sy).toBe(ty);
});
