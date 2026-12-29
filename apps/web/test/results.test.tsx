import { parseSummary } from "@failcraft/sim-flashsale-ui";
import { act, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { expect, test } from "vitest";
import { ChecksPanel } from "@/components/workspace/results/checks-panel";
import { EventsPanel } from "@/components/workspace/results/events-panel";
import { StatCards } from "@/components/workspace/results/stat-cards";
import { Timeline } from "@/components/workspace/results/timeline";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { fixtureRun, presetDoc, withStore } from "./fixtures";

const doc = presetDoc();
const run = fixtureRun(doc);

/** A store holding the finished fixture run (focus on the first oversell, playhead at the end). */
function loaded(summary = run.summary) {
  const store = createWorkspaceStore(doc);
  store.getState().loadRun(doc, summary, run.buckets, "r1");
  return store;
}
const show = (ui: React.ReactNode, store = loaded()) => {
  render(withStore(ui, store));
  return store;
};
const passing = {
  ...run.summary,
  sim_summary: {
    ...(run.summary.sim_summary as object),
    checks: [{ id: "oversold", status: "pass", value: 0, witnesses: [] }],
  },
};

/** Orders confirmed up to and including bucket `i`, summed from the fixture. */
const expectedOrdersAt = (i: number) =>
  run.buckets
    .slice(0, i + 1)
    .reduce((n, b) => n + Object.values(b.counters)[0], 0)
    .toLocaleString("en-US");

test("the fixture's summary passes the generated schema", () => {
  expect(run.buckets).toHaveLength(100);
  expect(parseSummary(run.summary.sim_summary)).not.toBeNull();
});

test("stat cards follow the playhead", () => {
  const store = show(<StatCards />);
  act(() => store.getState().seek(3_200_000_000));
  expect(screen.getByTestId("stat-orders-value")).toHaveTextContent(expectedOrdersAt(32));
  expect(screen.getByTestId("stat-orders-value")).toHaveTextContent("504");
  expect(screen.getByTestId("stat-oversold")).toHaveTextContent("failing");
  expect(screen.getByTestId("stat-oversold-value")).toHaveTextContent("4");
  act(() => store.getState().seek(1_000_000_000));
  expect(screen.getByTestId("stat-oversold")).not.toHaveTextContent("failing");
  expect(screen.getByTestId("stat-orders-value")).toHaveTextContent("220");
});

test("a warning card says so as text, and cards stay blank before a run", () => {
  const store = show(<StatCards />);
  act(() => store.getState().seek(9_000_000_000));
  expect(screen.getByTestId("stat-p99")).toHaveTextContent("warning");
  expect(screen.getByRole("region", { name: "Run metrics" })).not.toHaveAttribute("aria-live");
  act(() => store.getState().loadDoc(doc));
  expect(screen.getByTestId("stat-orders-value")).toHaveTextContent("—");
  expect(screen.getByTestId("stat-oversold")).not.toHaveTextContent("failing");
});

test("an over-target p99 explains itself in plain words, and only then", () => {
  const store = show(<StatCards />);
  act(() => store.getState().seek(9_000_000_000));
  expect(screen.getByTestId("stat-p99-why")).toHaveTextContent(
    /slowest 1% of buyers wait too long/,
  );
  act(() => store.getState().loadDoc(doc));
  expect(screen.queryByTestId("stat-p99-why")).toBeNull();
});

test("the slider exposes its position as text and steps one bucket", async () => {
  const user = userEvent.setup();
  const store = show(<Timeline />);
  const s = screen.getByRole("slider", { name: "Playback position" });
  act(() => store.getState().seek(3_200_000_000));
  expect(s).toHaveAttribute("aria-valuetext", "3.200 s of 10.000 s");
  expect(s).toHaveAttribute("max", "10000000000");
  expect(s).toHaveAttribute("step", "100000000");
  s.focus();
  await user.keyboard("{ArrowRight}");
  expect(store.getState().playback.t_ns).toBe(3_300_000_000);
  await user.keyboard("{ArrowLeft}{ArrowLeft}");
  expect(store.getState().playback.t_ns).toBe(3_100_000_000);
});

test("Space on the slider toggles playback", async () => {
  const user = userEvent.setup();
  const store = show(<Timeline />);
  const s = screen.getByRole("slider", { name: "Playback position" });
  act(() => store.getState().seek(1_000_000_000));
  s.focus();
  await user.keyboard(" ");
  expect(store.getState().playback.playing).toBe(true);
  await user.keyboard(" ");
  expect(store.getState().playback.playing).toBe(false);
});

test("the buttons restart, play and pause, and the speed select sets the speed", async () => {
  const user = userEvent.setup();
  const store = show(<Timeline />);
  act(() => store.getState().seek(3_200_000_000));
  await user.click(screen.getByRole("button", { name: "Restart playback" }));
  expect(store.getState().playback).toMatchObject({ t_ns: 0, playing: true });
  await user.click(screen.getByRole("button", { name: "Pause" }));
  expect(store.getState().playback.playing).toBe(false);
  await user.click(screen.getByRole("button", { name: "Play" }));
  expect(store.getState().playback.playing).toBe(true);
  await user.selectOptions(screen.getByRole("combobox", { name: "Playback speed" }), "0.25×");
  expect(store.getState().playback.speed).toBe(0.25);
  expect(
    within(screen.getByRole("combobox", { name: "Playback speed" }))
      .getAllByRole("option")
      .map((o) => o.textContent),
  ).toEqual(["0.25×", "0.5×", "1×", "2×", "4×"]);
});

test("the time readout shows position and end", () => {
  const store = show(<Timeline />);
  act(() => store.getState().seek(3_204_000_000));
  expect(screen.getByText("3.204s").tagName).toBe("B");
  expect(screen.getByText(/\/ 10\.000s/)).toBeVisible();
});

test("controls are disabled before any bucket exists", () => {
  show(<Timeline />, createWorkspaceStore(doc));
  expect(screen.getByRole("button", { name: "Play" })).toBeDisabled();
  expect(screen.getByRole("button", { name: "Restart playback" })).toBeDisabled();
  expect(screen.getByRole("slider", { name: "Playback position" })).toBeDisabled();
  expect(screen.getByRole("combobox", { name: "Playback speed" })).toBeDisabled();
});

test("markers are labelled and focus their violation", async () => {
  const user = userEvent.setup();
  const store = show(<Timeline />);
  expect(screen.getAllByRole("button", { name: /Oversold violation at/ })).toHaveLength(4);
  await user.click(screen.getByRole("button", { name: "Oversold violation at 2.406s" }));
  expect(store.getState()).toMatchObject({
    focus: { check: "oversold", group: 0 },
    playback: { t_ns: 2_406_377_000, playing: false },
  });
  // One tooltip (hover/focus) and one summary line: neither is drawn over the controls.
  expect(screen.getByText("2.406s · first oversell")).toBeInTheDocument();
  expect(screen.getByText(/First violation/).parentElement).toHaveTextContent(
    "First violation at 2.406s: first oversell",
  );
});

test("a marker sits at its share of the run", () => {
  show(<Timeline />);
  const marker = screen.getByRole("button", { name: "Oversold violation at 2.406s" });
  expect(Number.parseFloat(marker.parentElement?.style.left ?? "")).toBeCloseTo(24.06377, 3);
});

test("checks list statuses as text", () => {
  show(<ChecksPanel />);
  expect(screen.getByRole("heading", { level: 2, name: "Correctness checks" })).toBeVisible();
  expect(screen.getByText("Exact counts")).toBeVisible();
  expect(screen.getByRole("button", { name: /Oversold/ })).toHaveTextContent(/FAIL.*4/);
  expect(screen.getByRole("button", { name: /Duplicate orders/ })).toHaveTextContent(/PASS.*0/);
  expect(screen.getByRole("button", { name: /Fairness/ })).toHaveTextContent(/WARN.*71%/);
  expect(screen.getByText(/every count is exact, not an estimate/)).toBeVisible();
});

test("the latency row warns over target and is marked warn-only", () => {
  show(<ChecksPanel />);
  const row = screen.getByText("Latency p99 (warn-only)").closest("li");
  expect(row).toHaveTextContent(/WARN.*992ms/);
  expect(row).toHaveTextContent("target 500ms");
});

test("a check without witnesses is aria-disabled, and rows set the focus", async () => {
  const user = userEvent.setup();
  const store = show(<ChecksPanel />);
  const dup = screen.getByRole("button", { name: /Duplicate orders/ });
  expect(dup).toHaveAttribute("aria-disabled", "true");
  await user.click(dup);
  expect(store.getState().focus).toEqual({ check: "oversold", group: 0 });
  await user.click(screen.getByRole("button", { name: /Fairness/ }));
  expect(store.getState().focus).toEqual({ check: "fairness", group: 0 });
  expect(screen.getByRole("button", { name: /Fairness/ })).toHaveAttribute("aria-pressed", "true");
  expect(screen.getByRole("button", { name: /Oversold/ })).toHaveAttribute("aria-pressed", "false");
});

test("checks before a run", () => {
  show(<ChecksPanel />, createWorkspaceStore(doc));
  expect(screen.getByText("Run the design to check correctness.")).toBeVisible();
  expect(screen.getByRole("status")).toHaveTextContent(/^$/);
});

test("a finished run whose results can't be read says so", () => {
  show(<ChecksPanel />, loaded({ ...run.summary, sim_summary: null }));
  expect(screen.getByText("Couldn't read results.")).toBeVisible();
  expect(screen.queryByText("Run the design to check correctness.")).toBeNull();
});

test("a polite status announces that the run finished and what the checks found", () => {
  const store = createWorkspaceStore(doc);
  show(<ChecksPanel />, store);
  const status = screen.getByRole("status");
  act(() => {
    const s = store.getState();
    s.runStarted(structuredClone(doc.request), "r2");
    s.runBuckets(run.buckets, "r2");
  });
  expect(status).toHaveTextContent(/^$/);
  act(() => store.getState().runDone(run.summary, { jumpToEnd: true }, "r2"));
  expect(status).toHaveTextContent("Run finished: 1 failing, 2 warning, 1 passing.");
});

test("loading a finished run announces nothing", () => {
  const store = createWorkspaceStore(doc);
  show(<ChecksPanel />, store);
  act(() => store.getState().loadRun(doc, run.summary, run.buckets, "r3"));
  expect(screen.getByRole("button", { name: /Oversold/ })).toBeVisible();
  expect(screen.getByRole("status")).toHaveTextContent(/^$/);
});

test("a failing check shows its witness events with the violation marked", () => {
  show(<EventsPanel />);
  expect(screen.getByRole("heading", { level: 2, name: "Why it oversold" })).toBeVisible();
  expect(screen.getByText("sku-0")).toBeVisible();
  const rows = within(screen.getByRole("table")).getAllByRole("row").slice(1);
  expect(rows.map((r) => within(r).getAllByRole("cell")[2].textContent)).toEqual([
    "READ",
    "READ",
    "WRITE",
    "WRITE",
  ]);
  expect(within(rows[0]).getAllByRole("cell")[0]).toHaveTextContent("2.401203s");
  expect(rows[1]).toHaveTextContent("same value, 6µs later");
  expect(rows[3]).toHaveTextContent("OVERSOLD");
  expect(rows[3]).toHaveClass("text-red");
  expect(rows[2]).not.toHaveClass("text-red");
  expect(screen.getByRole("columnheader", { name: "Detail" })).toBeInTheDocument();
});

test("the violation navigator moves between groups", async () => {
  const user = userEvent.setup();
  const store = show(<EventsPanel />);
  expect(screen.getByText("Violation 1 of 4")).toBeVisible();
  expect(screen.getByRole("button", { name: "Previous violation" })).toBeDisabled();
  await user.click(screen.getByRole("button", { name: "Next violation" }));
  expect(store.getState().focus).toEqual({ check: "oversold", group: 1 });
  expect(screen.getByText("Violation 2 of 4")).toBeVisible();
  const rows = within(screen.getByRole("table")).getAllByRole("row").slice(1);
  expect(within(rows[3]).getAllByRole("cell")[0]).toHaveTextContent("2.640118s");
  await user.click(screen.getByRole("button", { name: "Previous violation" }));
  expect(screen.getByText("Violation 1 of 4")).toBeVisible();
  act(() => store.getState().setFocus({ check: "oversold", group: 3 }));
  expect(screen.getByRole("button", { name: "Next violation" })).toBeDisabled();
});

test("the events title follows the focused check", () => {
  const store = show(<EventsPanel />);
  act(() => store.getState().setFocus({ check: "fairness", group: 0 }));
  expect(screen.getByRole("heading", { level: 2, name: "Why it was unfair" })).toBeVisible();
  expect(screen.getByText("buyers")).toBeVisible();
});

test("empty states before a run and when everything passes", () => {
  const { unmount } = render(withStore(<EventsPanel />, createWorkspaceStore(doc)));
  expect(screen.getByText("Run the design to see why checks fail.")).toBeVisible();
  unmount();
  show(<EventsPanel />, loaded(passing));
  expect(screen.getByRole("heading", { level: 2, name: "Causal events" })).toBeVisible();
  expect(screen.getByText("Every check passed. Nothing to explain.")).toBeVisible();
});

test("flow run labels every number as estimated", () => {
  const flowDoc = structuredClone(doc);
  flowDoc.request.engine = "flow";
  const flow = {
    ...run.summary,
    sim_summary: {
      ...(run.summary.sim_summary as object),
      checks: [
        {
          id: "oversold",
          status: "fail",
          value: 1234,
          witnesses: [],
          estimate: true,
          uncertainty: { lo: 900, hi: 1500 },
        },
      ],
    },
  };
  const store = createWorkspaceStore(flowDoc);
  store.getState().loadRun(flowDoc, flow, run.buckets, "r1");
  render(
    withStore(
      <>
        <ChecksPanel />
        <StatCards />
        <EventsPanel />
      </>,
      store,
    ),
  );
  expect(screen.getByText("Estimated")).toBeVisible();
  expect(screen.queryByText("Exact counts")).toBeNull();
  // The Oversold card and its check agree on the run's own value.
  expect(screen.getAllByText("≈ 1,234")).toHaveLength(2);
  expect(screen.getByText("90% interval 900–1,500")).toBeVisible();
  expect(
    screen.getByText("Flow engine: every count is an estimate with a 90% interval."),
  ).toBeVisible();
  // next/link adds the trailing slash only under next.config's trailingSlash, absent in tests.
  expect(screen.getByRole("link", { name: "How accurate is it?" }).getAttribute("href")).toMatch(
    /^\/docs\/flow-engine\/?$/,
  );
  for (const id of ["orders", "oversold", "stock_left", "p99", "pool_wait", "rejected"]) {
    const value = screen.getByTestId(`stat-${id}-value`);
    expect(value).toHaveTextContent(/^≈ /);
    expect(within(value.parentElement as HTMLElement).getByText("estimated")).toHaveClass(
      "sr-only",
    );
  }
  expect(
    screen.getByText(
      "The flow engine tracks rates, not individual requests, so there are no events to show.",
    ),
  ).toBeVisible();
});

test("an exact run shows exact counts and no estimate marks", () => {
  show(
    <>
      <ChecksPanel />
      <StatCards />
    </>,
  );
  expect(screen.getByText("Exact counts")).toBeVisible();
  expect(screen.queryByText("estimated")).toBeNull();
  expect(screen.getByTestId("stat-orders-value").textContent).not.toContain("≈");
});
