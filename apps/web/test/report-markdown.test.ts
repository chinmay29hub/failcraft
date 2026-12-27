// @vitest-environment node
import type { RunRequest } from "@failcraft/schema-ts";
import { buildReport, presetRequest } from "@failcraft/sim-flashsale-ui";
import { expect, test } from "vitest";
import { mdText, reportMarkdown, reproduceBase } from "@/lib/report/markdown";
import { fixtureRun, presetDoc } from "./fixtures";

const model = buildReport({
  name: "naive-checkout",
  preset: "01-naive-rmw",
  request: presetRequest("01-naive-rmw") as RunRequest,
  ...fixtureRun(presetDoc()),
});
const extra = {
  sources: [
    {
      title: "Alibaba part 1",
      url: "https://example.com/a)b",
      via: "story: Alibaba Double 11, 2012",
    },
  ],
  reproduceUrl: "https://failcraft.vercel.app/sim/flashsale/#d=abc",
  generatedAt: "2026-11-30",
};
const md = reportMarkdown(model, extra);
const lines = md.split("\n");

test("reportMarkdown renders every section in order", () => {
  expect(lines.filter((l) => l.startsWith("## "))).toEqual([
    "## Summary",
    "## Run",
    "## Scenario",
    "## Design",
    "## Metrics",
    "## Timeline highlights",
    "## Charts",
    "## Checks",
    "## Causal events",
    "## Events summary",
    "## Sources",
    "## Reproduce",
  ]);
  expect(lines[0]).toBe("# naive-checkout · run report");
  expect(lines[2]).toMatch(/^Exact \(modelled\) · engine \S+ · seed \S+ · generated 2026-11-30$/);
  expect(lines.at(-1)).toBe("Numbers are modelled by Failcraft, not measured on real systems.");
});

test("the design section holds a mermaid flowchart with every box and link", () => {
  expect(md).toContain('```mermaid\nflowchart LR\n  n0["buyers · Buyers"]');
  expect(md).toContain('n2 -- "stock store" --> n3');
  expect(md).toContain("| Box | Kind | Settings |");
});

test("the report opens with a verdict and explains each check", () => {
  expect(md).toMatch(/\*\*\d+ of \d+ checks failed/);
  expect(md).toContain("| Check | Result | Value | What it means |");
  expect(md).toContain("More units were sold than were in stock.");
  expect(md).toContain("| From | Role | To |");
  expect(md).toContain("| Moment | Value |");
  expect(md).toContain("| Setting | Value |");
  expect(md).toContain("result hash");
});

test("tables escape pipes, newlines and HTML", () => {
  const out = reportMarkdown({ ...model, title: "a|b\n<script>x</script>" }, extra);
  expect(out).not.toContain("<script>");
  expect(out.split("\n")[0]).toBe("# a\\|b &lt;script&gt;x&lt;/script&gt; · run report");
  expect(mdText("a_b*c[d]#e!`f\\g&h")).toBe("a\\_b\\*c\\[d\\]\\#e\\!\\`f\\\\g&amp;h");
});

test("the charts table has at most 20 rows and ends at the last bucket", () => {
  const start = lines.indexOf("## Charts");
  const table = lines.slice(start + 2, lines.indexOf("## Checks") - 1);
  expect(table[0]).toBe("| Time | Orders confirmed | Oversold units | p99 latency (ms) |");
  const rows = table.slice(2);
  expect(rows).toHaveLength(20);
  expect(rows[0]).toMatch(/^\| 0\.100s \|/);
  expect(rows.at(-1)).toMatch(/^\| 10\.000s \|/);
});

test("checks show text results and causal events show the first group", () => {
  expect(md).toContain("| Oversold | FAIL | 4 |");
  expect(md).toContain("### Why it oversold");
  expect(md).toContain("First of 4 groups.");
  expect(md).toContain("| Time | Request | Operation | Detail | Note |");
});

test("a truncated run carries a warning and a missing link says so", () => {
  const out = reportMarkdown(
    { ...model, truncated: true },
    { ...extra, reproduceUrl: null, sources: [] },
  );
  expect(out).toContain("> **Warning:** the run hit its event limit, so it stopped early.");
  expect(out).toContain("This design is too large for a link.");
  expect(out).toContain("No sources are linked to this design.");
  expect(md).toContain(
    "Open <https://failcraft.vercel.app/sim/flashsale/#d=abc> to re-run this exact design, scenario and seed.",
  );
});

test("no checks and no failures say so; flow and real origins change the last line", () => {
  const out = reportMarkdown({ ...model, checks: [], causal: [] }, extra);
  expect(out).toContain("Checks are unavailable for this run.");
  expect(out).toContain("No check failed or warned.");
  expect(
    reportMarkdown({ ...model, origin: "Estimated (flow)" }, extra)
      .split("\n")
      .at(-1),
  ).toBe("Numbers are estimated by Failcraft's flow engine, not measured on real systems.");
  expect(
    reportMarkdown({ ...model, origin: "Measured (real)" }, extra)
      .split("\n")
      .at(-1),
  ).toBe("Numbers are measured on a real run by the Failcraft CLI.");
});

test("source links are percent-encoded and keep their origin", () =>
  expect(md).toContain(
    "[Alibaba part 1](https://example.com/a%29b) · story: Alibaba Double 11, 2012",
  ));

test("reproduceBase drops the query and fragment", () =>
  expect(reproduceBase("http://127.0.0.1:5173/sim/flashsale/?token=s3cret#preset=x")).toBe(
    "http://127.0.0.1:5173/sim/flashsale/",
  ));
