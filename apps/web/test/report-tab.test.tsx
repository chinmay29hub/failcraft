import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import type { ReactNode } from "react";
import { afterEach, beforeEach, expect, test, vi } from "vitest";
import ReportTab from "@/components/workspace/report/report-tab";
import { type TabId, WorkspaceTabsContext } from "@/components/workspace/workspace";
import { WorkspaceProvider } from "@/components/workspace/workspace-provider";
import type { ReportSources } from "@/lib/report/sources";
import { download } from "@/lib/workspace/files";
import { createWorkspaceStore } from "@/lib/workspace/store";
import { fixtureRun, presetDoc, withStore } from "./fixtures";

vi.mock("@/lib/workspace/files", async (orig) => ({
  ...(await orig<typeof import("@/lib/workspace/files")>()),
  download: vi.fn(),
}));

const EMPTY: ReportSources = { stories: [], boxes: [] };

/** `withStore` with a custom tabs value. */
function withTabs(
  ui: ReactNode,
  tabs: { tab: TabId; setTab(t: TabId): void },
  store = createWorkspaceStore(presetDoc()),
) {
  return (
    <WorkspaceProvider store={store}>
      <WorkspaceTabsContext.Provider value={tabs}>{ui}</WorkspaceTabsContext.Provider>
    </WorkspaceProvider>
  );
}

function doneStore() {
  const store = createWorkspaceStore(presetDoc());
  const { summary, buckets } = fixtureRun(presetDoc());
  store.getState().loadRun(presetDoc(), summary, buckets, "r1");
  return store;
}

beforeEach(() => vi.mocked(download).mockClear());
afterEach(() => vi.restoreAllMocks());

test("the report tab asks for a run when there is none", async () => {
  const user = userEvent.setup();
  const tabs = { tab: "report" as const, setTab: vi.fn() };
  render(withTabs(<ReportTab sources={EMPTY} />, tabs));
  expect(
    screen.getByText("No run to report yet. Run the design in the Workspace tab."),
  ).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Go to Workspace" }));
  expect(tabs.setTab).toHaveBeenCalledWith("workspace");
});

test("the report says it waits for a running run and shows a failed run's error", () => {
  const store = createWorkspaceStore(presetDoc());
  store.getState().runStarted(presetDoc().request, "r1");
  const { rerender } = render(withStore(<ReportTab sources={EMPTY} />, store));
  expect(screen.getByText("Waiting for the run to finish…")).toBeInTheDocument();
  store.getState().runFailed("engine crashed", "r1");
  rerender(withStore(<ReportTab sources={EMPTY} />, store));
  expect(screen.getByText("engine crashed")).toBeInTheDocument();
});

test("the report renders the run with a diagram, three charts and the checks", async () => {
  render(withStore(<ReportTab sources={EMPTY} />, doneStore()));
  expect(
    screen.getByRole("heading", { level: 1, name: "naive-checkout · run report" }),
  ).toBeInTheDocument();
  expect(screen.getByText(/^Exact \(modelled\) · engine 0\.1\.0 · seed 000000000000002a/));
  expect(screen.getByRole("img", { name: "Design diagram: 5 boxes, 4 links" })).toBeInTheDocument();
  expect(
    screen.getAllByRole("img", { name: /^(Orders confirmed|Oversold units|p99 latency \(ms\))$/ }),
  ).toHaveLength(3);
  expect(screen.getByRole("row", { name: /Oversold FAIL 4/ })).toBeInTheDocument();
  for (const h of [
    "Run",
    "Scenario",
    "Design",
    "Metrics",
    "Charts",
    "Checks",
    "Causal events",
    "Sources",
    "Reproduce",
  ])
    expect(screen.getByRole("heading", { level: 2, name: h })).toBeInTheDocument();
  expect(screen.queryByText(/The design changed after this run/)).toBeNull();
  // The reproduce link carries the run's design, from origin + path only.
  const link = await screen.findByRole("link", { name: /\/sim\/flashsale\/|#d=/ });
  expect(link.getAttribute("href")).toMatch(/^http:\/\/localhost:\d+\/#d=/);
});

test("the report describes the run after the design is edited", () => {
  const store = doneStore();
  render(withStore(<ReportTab sources={EMPTY} />, store));
  act(() => store.getState().setRequestField(["params", "design", "boxes", 2, "replicas"], 6));
  expect(
    screen.getByText(
      "The design changed after this run. This report describes the run, not the edited design.",
    ),
  ).toBeInTheDocument();
  const boxes = screen.getByRole("table", { name: "Boxes" });
  expect(within(boxes).getByText(/2 × 8 threads/)).toBeInTheDocument();
});

test("Download Markdown saves the report under a file-safe name", async () => {
  const user = userEvent.setup();
  const sources: ReportSources = {
    stories: [
      {
        slug: "s",
        title: "A story",
        presets: ["01-naive-rmw"],
        sources: [{ title: "Postmortem", url: "https://example.com/pm" }],
      },
    ],
    boxes: [],
  };
  render(withStore(<ReportTab sources={sources} />, doneStore()));
  await user.click(screen.getByRole("button", { name: "Download Markdown" }));
  await waitFor(() => expect(download).toHaveBeenCalledOnce());
  const [name, bytes, type] = vi.mocked(download).mock.calls[0];
  expect(name).toBe("failcraft-report-naive-checkout-000000000000002a.md");
  expect(type).toBe("text/markdown");
  const md = new TextDecoder().decode(bytes);
  expect(md.startsWith("# naive-checkout · run report")).toBe(true);
  expect(md).toContain("[Postmortem](https://example.com/pm)");
  expect(md).toMatch(/Open <http:\/\/localhost:\d+\/#d=[^>]+> to re-run/);
});

test("Print calls window.print", async () => {
  const user = userEvent.setup();
  const print = vi.fn();
  window.print = print;
  render(withStore(<ReportTab sources={EMPTY} />, doneStore()));
  await user.click(screen.getByRole("button", { name: "Print or save as PDF" }));
  expect(print).toHaveBeenCalledOnce();
});

test("an unreadable summary still renders facts and says checks are unavailable", () => {
  for (const sim_summary of [{ junk: true }, undefined]) {
    const store = createWorkspaceStore(presetDoc());
    const { summary, buckets } = fixtureRun(presetDoc());
    store.getState().loadRun(presetDoc(), { ...summary, sim_summary }, buckets, "r1");
    const { unmount } = render(withStore(<ReportTab sources={EMPTY} />, store));
    expect(screen.getByRole("row", { name: /Seed 000000000000002a/ })).toBeInTheDocument();
    expect(screen.getAllByText("Checks are unavailable for this run.").length).toBeGreaterThan(0);
    unmount();
  }
});

test("a flow run is reported as an estimate", () => {
  const doc = presetDoc();
  doc.request.engine = "flow";
  const store = createWorkspaceStore(doc);
  const { summary, buckets } = fixtureRun(doc);
  store.getState().loadRun(doc, summary, buckets, "r1", "flow");
  render(withStore(<ReportTab sources={EMPTY} />, store));
  expect(screen.getByText(/^Estimated \(flow\) · engine/)).toBeInTheDocument();
});

test("the report verdict icon matches clean pass, warning, and unavailable states", () => {
  const cases = [
    {
      name: "clean pass",
      checks: [{ id: "oversold", status: "pass", value: 0, witnesses: [] }],
      text: "All 1 checks passed.",
      tone: "text-green",
      icon: "lucide-circle-check",
    },
    {
      name: "warning",
      checks: [
        { id: "oversold", status: "pass", value: 0, witnesses: [] },
        { id: "undersold", status: "warn", value: 1, witnesses: [] },
      ],
      text: "No check failed; 1 of 2 warned.",
      tone: "text-amber",
      icon: "lucide-triangle-alert",
    },
    {
      name: "unavailable",
      checks: undefined,
      text: "Checks are unavailable for this run.",
      tone: "text-gray-900",
      icon: "lucide-circle-minus",
    },
  ] as const;

  for (const c of cases) {
    const doc = presetDoc();
    const store = createWorkspaceStore(doc);
    const { summary, buckets } = fixtureRun(doc);
    const sim_summary = c.checks ? { ...(summary.sim_summary as object), checks: c.checks } : {};
    store.getState().loadRun(doc, { ...summary, sim_summary }, buckets, "r1");
    const { unmount } = render(withStore(<ReportTab sources={EMPTY} />, store));
    const heading = screen.getByRole("heading", { level: 2, name: "Summary" });
    const verdict = within(heading.parentElement as HTMLElement).getByText(c.text);
    expect(verdict, c.name).toHaveClass(c.tone);
    expect(verdict.querySelector("svg"), c.name).toHaveClass(c.icon);
    unmount();
  }
});
