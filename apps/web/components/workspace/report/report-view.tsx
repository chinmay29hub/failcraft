import type { Design } from "@failcraft/schema-ts";
import { fmtDuration, fmtSeconds, type ReportModel } from "@failcraft/sim-flashsale-ui";
import { CircleCheck, OctagonX, TriangleAlert } from "lucide-react";
import type { ReactNode } from "react";
import { LineChart } from "@/components/charts/line-chart";
import { Card } from "@/components/ui/card";
import type { SourceLink } from "@/lib/report/sources";
import type { Layout } from "@/lib/workspace/doc";
import { DesignDiagram } from "./design-diagram";

const TH = "h-10 px-4 text-left text-xs font-medium text-gray-900";
const TD = "px-4 py-3 align-top";
const NUM = "font-mono tabular-nums";

const STATUS = {
  FAIL: { icon: OctagonX, tone: "text-red" },
  PASS: { icon: CircleCheck, tone: "text-green" },
  WARN: { icon: TriangleAlert, tone: "text-amber" },
} as const;

const seconds = (s: number) => fmtSeconds(s * 1e9, 3);
const grouped = (n: number) => n.toLocaleString("en-US");
const yText = (id: string, v: number | null) =>
  v === null ? "—" : id === "p99" ? fmtDuration(v * 1e6) : grouped(v);

function Section({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section className="mt-10">
      <h2 className="mb-3 text-base font-semibold">{title}</h2>
      {children}
    </section>
  );
}

function Table({
  caption,
  head,
  rows,
  mono = [],
}: {
  caption: string;
  head: string[];
  rows: ReactNode[][];
  /** Columns shown in Geist Mono. */
  mono?: number[];
}) {
  return (
    <Card
      className="break-inside-avoid overflow-x-auto"
      role="region"
      aria-label={caption}
      tabIndex={0}
    >
      <table className="w-full text-sm">
        <caption className="sr-only">{caption}</caption>
        <thead className="border-b border-gray-400">
          <tr>
            {head.map((h) => (
              <th key={h} scope="col" className={TH}>
                {h}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {rows.map((cells, r) => (
            // biome-ignore lint/suspicious/noArrayIndexKey: static rows, never reordered
            <tr key={r} className="border-b border-gray-400 last:border-b-0">
              {cells.map((c, i) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: a cell is its column
                <td key={i} className={`${TD} ${mono.includes(i) ? NUM : ""}`}>
                  {c}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </Card>
  );
}

const fact = (m: ReportModel, label: string) => m.facts.find((f) => f.label === label)?.value ?? "";

/** The printable report of one run; everything comes from the model, never the edited design. */
export function ReportView({
  model,
  design,
  layout,
  sources,
  reproduceUrl,
}: {
  model: ReportModel;
  design: Design;
  layout: Layout;
  sources: SourceLink[];
  /** `undefined` while the link is being made, `null` when it is too long. */
  reproduceUrl: string | null | undefined;
}) {
  const xs = model.series[0]?.x ?? [];
  return (
    <article>
      <h1 className="text-xl font-semibold tracking-[-0.4px] wrap-anywhere">
        {model.title} · run report
      </h1>
      <p className="mt-2 font-mono text-sm tabular-nums text-gray-900">
        {model.origin} · engine {fact(model, "Engine version")} · seed {fact(model, "Seed")}
      </p>
      {model.truncated && (
        <p className="mt-4 flex items-center gap-2 text-sm text-amber">
          <TriangleAlert aria-hidden="true" className="size-4 shrink-0" />
          The run hit its event limit, so it stopped early.
        </p>
      )}

      <Section title="Run">
        <Table
          caption="Run"
          head={["Field", "Value"]}
          rows={model.facts.map((f) => [f.label, f.value])}
          mono={[1]}
        />
      </Section>
      <Section title="Scenario">
        <Table
          caption="Scenario"
          head={["Field", "Value"]}
          rows={model.scenario.map((f) => [f.label, f.value])}
          mono={[1]}
        />
      </Section>
      <Section title="Design">
        <Card className="break-inside-avoid p-4">
          <DesignDiagram design={design} layout={layout} />
        </Card>
        <div className="mt-4">
          <Table
            caption="Boxes"
            head={["Box", "Kind", "Settings"]}
            rows={model.boxes.map((b) => [b.id, b.kind, b.settings])}
            mono={[0]}
          />
        </div>
      </Section>
      <Section title="Metrics">
        <Table
          caption="Metrics"
          head={["Metric", "Value", "Note"]}
          rows={model.stats.map((s) => [s.label, s.value, s.foot])}
          mono={[1]}
        />
      </Section>
      <Section title="Charts">
        <div className="grid gap-4 lg:grid-cols-3">
          {model.series.map((s) => (
            <Card key={s.id} className="min-w-0 break-inside-avoid p-4">
              <LineChart
                title={s.label}
                xLabel="Time"
                yLabel={s.label}
                points={s.x.map((x, i) => ({ x, y: s.y[i] }))}
                formatX={seconds}
                formatY={(v) => yText(s.id, v)}
              />
            </Card>
          ))}
        </div>
        <details className="mt-4 print:hidden">
          <summary className="cursor-pointer text-sm text-gray-900">Chart data as a table</summary>
          <div className="mt-3">
            <Table
              caption="Chart data"
              head={["Time", ...model.series.map((s) => s.label)]}
              rows={xs.map((x, i) => [seconds(x), ...model.series.map((s) => yText(s.id, s.y[i]))])}
              mono={[0, 1, 2, 3]}
            />
          </div>
        </details>
      </Section>
      <Section title="Checks">
        {model.checks.length ? (
          <Table
            caption="Checks"
            head={["Check", "Result", "Value"]}
            rows={model.checks.map((c) => {
              const { icon: Icon, tone } = STATUS[c.status];
              return [
                c.label,
                <span key="s" className={`inline-flex items-center gap-1.5 font-medium ${tone}`}>
                  <Icon aria-hidden="true" className="size-4 shrink-0" />
                  {c.status}
                </span>,
                c.value,
              ];
            })}
            mono={[2]}
          />
        ) : (
          <p className="text-sm text-gray-900">Checks are unavailable for this run.</p>
        )}
      </Section>
      <Section title="Causal events">
        {model.causal.length ? (
          model.causal.map((c) => (
            <div key={c.check} className="mt-4 first:mt-0">
              <h3 className="text-sm font-medium">{c.title}</h3>
              <p className="mt-1 mb-3 text-sm text-gray-900">First of {c.groups} groups.</p>
              <Table
                caption={c.title}
                head={["Time", "Request", "Operation", "Detail", "Note"]}
                rows={c.rows.map((r) => [r.time, r.req, r.op, r.detail, r.note ?? ""])}
                mono={[0, 1]}
              />
            </div>
          ))
        ) : (
          <p className="text-sm text-gray-900">No check failed or warned.</p>
        )}
      </Section>
      <Section title="Sources">
        {sources.length ? (
          <ul className="grid gap-2 text-sm">
            {sources.map((s) => (
              <li key={s.url}>
                <a
                  href={s.url}
                  rel="noreferrer"
                  className="text-accent underline underline-offset-4"
                >
                  {s.title}
                </a>{" "}
                <span className="text-gray-900">· {s.via}</span>
              </li>
            ))}
          </ul>
        ) : (
          <p className="text-sm text-gray-900">No sources are linked to this design.</p>
        )}
      </Section>
      <Section title="Reproduce">
        <p className="text-sm">
          {reproduceUrl === undefined ? (
            "Making a link…"
          ) : reproduceUrl === null ? (
            "This design is too large for a link."
          ) : (
            <>
              Open{" "}
              <a
                href={reproduceUrl}
                className="break-all font-mono text-xs text-accent underline underline-offset-4"
              >
                {reproduceUrl}
              </a>{" "}
              to re-run this exact design, scenario and seed.
            </>
          )}
        </p>
      </Section>
    </article>
  );
}
