import { fmtCount, fmtDuration, fmtSeconds, type ReportModel } from "@failcraft/sim-flashsale-ui";
import type { SourceLink } from "./sources";

const MAX_CHART_ROWS = 20;
const DASH = "—";

/** One line of safe Markdown: no newlines, no formatting characters, no HTML. */
export const mdText = (s: string): string =>
  s
    .replace(/\r?\n/g, " ")
    .replace(/[\\`*_[\]|#!]/g, "\\$&")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;");

/** A reproduce link keeps the origin and path only: never a `?token=` or a fragment. */
export function reproduceBase(href: string): string {
  const u = new URL(href);
  return u.origin + u.pathname;
}

const row = (cells: string[]) => `| ${cells.map(mdText).join(" | ")} |`;
const table = (head: string[], rows: string[][]) => [
  row(head),
  `| ${head.map(() => "---").join(" | ")} |`,
  ...rows.map(row),
];
const fact = (m: ReportModel, label: string) => m.facts.find((f) => f.label === label)?.value ?? "";

const LAST_LINE: Record<ReportModel["origin"], string> = {
  "Exact (modelled)": "Numbers are modelled by Failcraft, not measured on real systems.",
  "Estimated (flow)":
    "Numbers are estimated by Failcraft's flow engine, not measured on real systems.",
  "Measured (real)": "Numbers are measured on a real run by the Failcraft CLI.",
};

function chartRows(m: ReportModel): string[][] {
  const n = m.series[0]?.x.length ?? 0;
  const rows = Math.min(MAX_CHART_ROWS, n);
  return Array.from({ length: rows }, (_, i) => {
    const at = rows === 1 ? 0 : Math.round((i * (n - 1)) / (rows - 1));
    return [
      fmtSeconds(m.series[0].x[at] * 1e9, 3),
      ...m.series.map((s) => {
        const y = s.y[at];
        if (y === null) return DASH;
        return s.id === "p99" ? fmtDuration(y * 1e6) : fmtCount(y);
      }),
    ];
  });
}

export function reportMarkdown(
  model: ReportModel,
  extra: { sources: SourceLink[]; reproduceUrl: string | null; generatedAt: string },
): string {
  const id = (i: number) => `n${i}`;
  const index = new Map(model.boxes.map((b, i) => [b.id, i]));
  const label = (s: string) => s.replaceAll('"', "#quot;");
  const out: string[] = [
    `# ${mdText(model.title)} · run report`,
    "",
    mdText(
      `${model.origin} · engine ${fact(model, "Engine version")} · seed ${fact(model, "Seed")} · generated ${extra.generatedAt}`,
    ),
    "",
  ];
  if (model.truncated)
    out.push("> **Warning:** the run hit its event limit, so it stopped early.", "");
  const section = (title: string, ...body: string[]) => out.push(`## ${title}`, "", ...body, "");

  const failed = model.checks.filter((c) => c.status !== "PASS");
  section(
    "Summary",
    `**${mdText(model.verdict.text)}**`,
    ...(failed.length
      ? [
          "",
          ...failed.map(
            (c) => `- ${c.status}: ${mdText(c.label)} (${mdText(c.value)}). ${mdText(c.means)}`,
          ),
        ]
      : []),
    "",
    "Contents: Run, Scenario, Design, Metrics, Checks, Timeline highlights, Charts, Causal events, Events summary, Sources, Reproduce.",
  );
  section(
    "Run",
    ...table(
      ["Field", "Value"],
      model.facts.map((f) => [f.label, f.value]),
    ),
  );
  section(
    "Scenario",
    ...table(
      ["Field", "Value"],
      model.scenario.map((f) => [f.label, f.value]),
    ),
  );
  section(
    "Design",
    "```mermaid",
    "flowchart LR",
    ...model.boxes.map((b, i) => `  ${id(i)}["${label(`${b.id} · ${b.kind}`)}"]`),
    ...model.links.flatMap((l) => {
      const [a, b] = [index.get(l.from), index.get(l.to)];
      return a === undefined || b === undefined
        ? []
        : [`  ${id(a)} -- "${label(l.role)}" --> ${id(b)}`];
    }),
    "```",
    "",
    ...table(
      ["From", "Role", "To"],
      model.links.map((l) => [l.from, l.role, l.to]),
    ),
    "",
    ...table(
      ["Box", "Kind", "Settings"],
      model.boxes.map((b) => [b.id, b.kind, b.settings]),
    ),
    ...(model.perBox.length
      ? [
          "",
          "### Per-box traffic",
          "",
          ...table(
            ["Box", "Kind", "Requests", "Outcomes"],
            model.perBox.map((b) => [b.id, b.kind, fmtCount(b.requests), b.outcomes]),
          ),
        ]
      : []),
  );
  section(
    "Metrics",
    ...table(
      ["Metric", "Value", "Note"],
      model.stats.map((s) => [s.label, s.value, s.foot]),
    ),
  );
  section(
    "Timeline highlights",
    ...(model.highlights.length
      ? table(
          ["Moment", "Value"],
          model.highlights.map((h) => [h.label, h.value]),
        )
      : ["No timeline data."]),
  );
  section("Charts", ...table(["Time", ...model.series.map((s) => s.label)], chartRows(model)));
  section(
    "Checks",
    ...(model.checks.length
      ? table(
          ["Check", "Result", "Value", "What it means"],
          model.checks.map((c) => [c.label, c.status, c.value, c.means]),
        )
      : ["Checks are unavailable for this run."]),
  );
  section(
    "Causal events",
    ...(model.causal.length
      ? model.causal.flatMap((c, i) => [
          ...(i ? [""] : []),
          `### ${mdText(c.title)}`,
          "",
          `First of ${c.groups} groups.`,
          "",
          ...table(
            ["Time", "Request", "Operation", "Detail", "Note"],
            c.rows.map((r) => [r.time, r.req, r.op, r.detail, r.note ?? ""]),
          ),
        ])
      : ["No check failed or warned."]),
  );
  section(
    "Events summary",
    `${fact(model, "Events processed")} events were processed.`,
    ...(model.eventOps.length
      ? [
          "",
          "Operations in the causal events above:",
          "",
          ...table(
            ["Operation", "Count"],
            model.eventOps.map((o) => [o.op, String(o.count)]),
          ),
        ]
      : []),
  );
  section(
    "Sources",
    ...(extra.sources.length
      ? extra.sources.map(
          (s) =>
            `- [${mdText(s.title)}](${s.url.replaceAll(")", "%29").replaceAll(" ", "%20")}) · ${mdText(s.via)}`,
        )
      : ["No sources are linked to this design."]),
  );
  section(
    "Reproduce",
    extra.reproduceUrl
      ? `Open <${extra.reproduceUrl}> to re-run this exact design, scenario and seed.`
      : "This design is too large for a link.",
    "",
    ...table(
      ["Setting", "Value"],
      [
        ["Engine", model.origin],
        ["Engine version", fact(model, "Engine version")],
        ["Seed", fact(model, "Seed")],
        ["Run length", fact(model, "Run length")],
        ["Result hash", fact(model, "Result hash")],
      ],
    ),
    "",
    "The same engine version, design, scenario and seed give the same result hash.",
  );
  out.push(LAST_LINE[model.origin]);
  return out.join("\n");
}
