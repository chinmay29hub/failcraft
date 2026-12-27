import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, expect, test, vi } from "vitest";
import Canvas from "@/components/workspace/canvas/canvas";
import { params } from "@/lib/workspace/load";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { boxId, framesBuffer, presetDoc, withStore } from "./fixtures";

const doc = presetDoc();
const design = params(doc).design;
const matchMedia = window.matchMedia;
afterEach(() => {
  window.matchMedia = matchMedia;
  vi.restoreAllMocks();
});

const ui = (store = createWorkspaceStore(presetDoc())) =>
  withStore(
    <div style={{ width: 800, height: 600 }}>
      <Canvas />
    </div>,
    store,
  );

test("renders one node per box and one edge per link", async () => {
  render(ui());
  await waitFor(() =>
    expect(document.querySelectorAll(".react-flow__edge")).toHaveLength(design.links.length),
  );
  expect(document.querySelectorAll(".react-flow__node")).toHaveLength(design.boxes.length);
  expect(screen.getByTestId(`node-${boxId(doc, "postgres")}`)).toHaveAttribute("data-hot", "false");
});

test("Add smart box adds the chosen kind and Ctrl+K opens the menu", async () => {
  const user = userEvent.setup();
  render(ui());
  await user.keyboard("{Control>}k{/Control}");
  await user.click(await screen.findByRole("option", { name: /Load balancer/ }));
  expect(await screen.findByTestId("node-load-balancer-1")).toBeInTheDocument();
  expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
});

test("Ctrl+K does nothing while another dialog is open", async () => {
  const user = userEvent.setup();
  render(ui());
  const other = document.body.appendChild(document.createElement("div"));
  other.setAttribute("role", "dialog");
  try {
    await user.keyboard("{Control>}k{/Control}");
    expect(screen.queryByPlaceholderText("Search smart boxes…")).not.toBeInTheDocument();
  } finally {
    other.remove();
  }
});

test("the Add smart box button opens the menu", async () => {
  const user = userEvent.setup();
  render(ui());
  await user.click(screen.getByRole("button", { name: /Add smart box/ }));
  expect(await screen.findByPlaceholderText("Search smart boxes…")).toBeInTheDocument();
});

test("buyers is disabled in the menu when the design has one", async () => {
  const user = userEvent.setup();
  render(ui());
  await user.keyboard("{Control>}k{/Control}");
  const buyers = await screen.findByRole("option", { name: /Buyers/ });
  expect(buyers).toHaveAttribute("aria-disabled", "true");
  expect(buyers).toHaveTextContent("Only one buyers box per design");
  const postgres = screen.getByRole("option", { name: /Postgres/ });
  expect(postgres).not.toHaveAttribute("aria-disabled", "true");
  expect(screen.getByRole("option", { name: /Checkout/ })).not.toHaveAttribute(
    "aria-disabled",
    "true",
  );
});

test("Auto layout rewrites the layout", async () => {
  const user = userEvent.setup();
  const store = createWorkspaceStore(presetDoc());
  const id = boxId(doc, "buyers");
  store.getState().moveBox(id, { x: 999, y: 999 });
  render(ui(store));
  await user.click(screen.getByRole("button", { name: "Auto layout" }));
  expect(store.getState().doc.layout[id]).not.toEqual({ x: 999, y: 999 });
});

test("zoom controls have accessible names", () => {
  render(ui());
  for (const name of ["Zoom out", "Zoom in", "Fit view"])
    expect(screen.getByRole("button", { name })).toBeInTheDocument();
  expect(screen.getByText(/^\d+%$/)).toBeInTheDocument();
});

test("small screens get a read-only canvas", async () => {
  window.matchMedia = vi.fn().mockImplementation((query: string) => ({
    matches: false,
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  render(ui());
  expect(screen.queryByRole("button", { name: /Add smart box/ })).not.toBeInTheDocument();
  expect(screen.queryByRole("button", { name: "Auto layout" })).not.toBeInTheDocument();
  expect(
    screen.getByText(
      "Editing the layout needs a wider screen. You can still switch strategy, run and inspect.",
    ),
  ).toBeVisible();
  await waitFor(() =>
    expect(document.querySelectorAll(".react-flow__node").length).toBeGreaterThan(0),
  );
});

// The token layer reports whether it started; Pixi itself is token-layer.test's concern.
const layer = vi.hoisted(() => ({ state: "ready" as "ready" | "unavailable" }));
vi.mock("@/components/workspace/canvas/token-layer", async () => {
  const { useEffect } = await import("react");
  return {
    default: function TokenLayerStub({ onState }: { onState?(s: string): void }) {
      useEffect(() => onState?.(layer.state), [onState]);
      return <div data-testid="token-layer" data-state={layer.state} />;
    },
  };
});
afterEach(() => {
  layer.state = "ready";
});

function storeWithTokens(weight: number, engine: "exact" | "flow" = "exact") {
  const store = createWorkspaceStore(presetDoc());
  store.getState().runStarted({ ...store.getState().doc.request, engine }, "r1");
  store.getState().runFrames(framesBuffer([[0, 1, 0, 0]], weight), "r1");
  return store;
}

test("reduced motion mounts no token layer", async () => {
  window.matchMedia = vi.fn().mockImplementation((query: string) => ({
    matches: /min-width|reduce/.test(query),
    media: query,
    addEventListener: () => {},
    removeEventListener: () => {},
  }));
  render(ui(storeWithTokens(4)));
  await waitFor(() =>
    expect(document.querySelectorAll(".react-flow__node").length).toBeGreaterThan(0),
  );
  expect(screen.queryByTestId("token-layer")).toBeNull();
  expect(screen.queryByText(/requests$/)).toBeNull();
});

// The token layer mounts after a 2.5s settle delay.
const SETTLE = { timeout: 4000 };

test("the legend shows the dot weight once the layer is ready", async () => {
  render(ui(storeWithTokens(4)));
  expect(await screen.findByText("1 dot = 4 requests", {}, SETTLE)).toBeInTheDocument();
  expect(screen.getByTestId("token-layer")).toBeInTheDocument();
});

test("one request per dot shows a plain legend", async () => {
  render(ui(storeWithTokens(1)));
  expect(await screen.findByText("requests", {}, SETTLE)).toBeInTheDocument();
});

test("no legend while the first frames have not arrived", async () => {
  const store = createWorkspaceStore(presetDoc());
  store.getState().runStarted(store.getState().doc.request, "r1");
  render(ui(store));
  expect(await screen.findByTestId("token-layer", {}, SETTLE)).toHaveAttribute(
    "data-state",
    "ready",
  );
  expect(screen.queryByText(/requests$/)).toBeNull();
});

test("no legend when the token layer is unavailable", async () => {
  layer.state = "unavailable";
  render(ui(storeWithTokens(4)));
  expect(await screen.findByTestId("token-layer", {}, SETTLE)).toHaveAttribute(
    "data-state",
    "unavailable",
  );
  expect(screen.queryByText(/requests$/)).toBeNull();
});

test("a flow run mounts no token layer and shows no legend", async () => {
  render(ui(storeWithTokens(4, "flow")));
  await waitFor(() =>
    expect(document.querySelectorAll(".react-flow__node").length).toBeGreaterThan(0),
  );
  expect(screen.queryByTestId("token-layer")).toBeNull();
  expect(screen.queryByText(/requests$/)).toBeNull();
});

test("no run, no token legend", () => {
  render(ui());
  expect(screen.queryByText(/requests$/)).toBeNull();
});

test("AddBoxMenu lists Kubernetes boxes and SmartBoxNode renders deployment pod rows", async () => {
  const user = userEvent.setup();
  const k8s = presetDoc("16-k8s-liveness-db");
  const store = createWorkspaceStore(k8s);
  store.getState().runStarted(store.getState().doc.request, "r1");
  store.getState().runBuckets(
    [
      {
        start_ns: 0,
        end_ns: 1e8,
        counters: {},
        histograms: {},
        gauges: {
          'pod_phase{box="dep",pod="0"}': 4,
          'pod_cpu_pct{box="dep",pod="0"}': 64,
          'pod_phase{box="dep",pod="1"}': 6,
        },
      },
    ],
    "r1",
  );
  render(ui(store));
  const pod0 = await screen.findByTestId("pod-dep-0");
  expect(pod0).toHaveAttribute("data-phase", "ready");
  expect(pod0).toHaveTextContent("64%");
  const pod1 = screen.getByTestId("pod-dep-1");
  expect(pod1).toHaveAttribute("data-phase", "backoff");
  expect(pod1).toHaveTextContent("backoff");

  await user.keyboard("{Control>}k{/Control}");
  expect(await screen.findByRole("option", { name: /Deployment/ })).toBeInTheDocument();
  expect(screen.getByRole("option", { name: /Chaos/ })).toBeInTheDocument();
});
