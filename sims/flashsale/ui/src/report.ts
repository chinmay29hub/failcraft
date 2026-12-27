import type {
  BucketSnapshot,
  CheckId,
  FlashSaleParams,
  RunMode,
  RunRequest,
  RunSummary,
} from "@failcraft/schema-ts";
import { CATALOGUE } from "./catalogue";
import {
  COMPARE_SERIES,
  type CompareInput,
  type OriginLabel,
  originLabel,
  type SeriesId,
  seriesOf,
} from "./compare";
import { fmtCount, fmtDuration, fmtSeconds } from "./format";
import { metricNames, nodeLines, type Stat, selectStats } from "./metrics";
import {
  CHECK_LABEL,
  CHECK_ORDER,
  CHECK_WHY,
  checkValue,
  type EstimatedCheck,
  type EventRow,
  eventRows,
  parseSummary,
  witnessGroups,
} from "./results";
import { ROLE_LABEL } from "./roles";

export interface Row {
  label: string;
  value: string;
}
export interface Series {
  id: SeriesId;
  label: string;
  /** Seconds. */
  x: number[];
  /** Cumulative orders, oversold units, or p99 in ms; `null` where the bucket has no value. */
  y: (number | null)[];
}
export interface ReportModel {
  title: string;
  preset?: string;
  origin: OriginLabel;
  truncated: boolean;
  facts: Row[];
  scenario: Row[];
  boxes: { id: string; kind: string; settings: string }[];
  links: { from: string; to: string; role: string }[];
  stats: Stat[];
  series: Series[];
  checks: {
    id: CheckId;
    label: string;
    status: "PASS" | "FAIL" | "WARN";
    value: string;
    estimate: boolean;
    /** What the check means, in one sentence. */
    means: string;
  }[];
  causal: { check: CheckId; title: string; groups: number; rows: EventRow[] }[];
  /** One-line outcome and the check tallies. */
  verdict: { pass: number; fail: number; warn: number; text: string };
  /** Notable moments read off the buckets. */
  highlights: Row[];
  /** Operations seen in the causal events above, most frequent first. */
  eventOps: { op: string; count: number }[];
  /** Requests each box handled over the whole run, by outcome. */
  perBox: { id: string; kind: string; requests: number; outcomes: string }[];
}

const CHECK_MEANS: Record<CheckId, string> = {
  oversold: "More units were sold than were in stock.",
  undersold: "Buyers were told sold out while stock remained.",
  duplicate_orders: "One buyer ended up with more than one order for the same attempt.",
  per_user_limit: "A buyer got more units than the per-user limit allows.",
  payment_order_match: "Payments and confirmed orders do not line up one to one.",
  fairness: "Buyers who arrived later were served ahead of earlier ones.",
};

/** Time (s) of the first bucket whose value satisfies `hit`, or `undefined`. */
function firstAt(x: number[], y: (number | null)[], hit: (v: number) => boolean) {
  const i = y.findIndex((v) => v !== null && hit(v));
  return i < 0 ? undefined : x[i];
}

/** Everything comes from `request`; `mode` (a real run) overrides its engine as the origin. */
export function buildReport(input: {
  name: string;
  preset?: string;
  request: RunRequest;
  summary: RunSummary;
  buckets: BucketSnapshot[];
  mode?: RunMode;
}): ReportModel {
  const { name, preset, request, summary, buckets } = input;
  const params = request.params as FlashSaleParams;
  const { design, scenario } = params;
  const { buyers } = scenario;
  const origin = originLabel(input.mode ?? request.engine);
  const parsed = parseSummary(summary.sim_summary);
  const { arrival, retry } = buyers;

  const arrivalText =
    arrival.kind === "waves"
      ? `${arrival.count} waves of ${fmtSeconds(arrival.window_ms * 1e6, 3)}, ${fmtSeconds(arrival.gap_ms * 1e6, 3)} apart`
      : `${arrival.kind === "spike" ? "Spike" : "Uniform"} over ${fmtSeconds(arrival.window_ms * 1e6, 3)}`;

  const checks = (parsed?.checks ?? [])
    .map((c) => c as EstimatedCheck)
    .sort((a, b) => CHECK_ORDER.indexOf(a.id) - CHECK_ORDER.indexOf(b.id));
  const input2: CompareInput = { params, summary, buckets };
  const series = COMPARE_SERIES.map(({ id, label }) => {
    const [x, y] = seriesOf(input2, id);
    return { id, label, x, y };
  });
  const at = (s: number) => fmtSeconds(s * 1e9, 3);
  const highlights: Row[] = [];
  const [orders, oversold, p99] = series;
  const firstOrder = firstAt(orders.x, orders.y, (v) => v > 0);
  if (firstOrder !== undefined)
    highlights.push({ label: "First order confirmed", value: at(firstOrder) });
  const firstOver = firstAt(oversold.x, oversold.y, (v) => v > 0);
  if (firstOver !== undefined)
    highlights.push({ label: "First oversold unit", value: at(firstOver) });
  const stockId = metricNames(params).stockTrue;
  const soldOut = buckets.find((b) => stockId in b.gauges && b.gauges[stockId] <= 0);
  if (soldOut) highlights.push({ label: "Stock reached zero", value: at(soldOut.end_ns / 1e9) });
  const peak = p99.y.reduce<number>((m, v, i) => (v !== null && v > (p99.y[m] ?? -1) ? i : m), -1);
  if (peak >= 0 && p99.y[peak] !== null)
    highlights.push({
      label: "Peak p99 latency",
      value: `${fmtDuration((p99.y[peak] as number) * 1e6)} at ${at(p99.x[peak])}`,
    });
  const finalOrders = orders.y.at(-1);
  if (finalOrders != null)
    highlights.push({ label: "Orders confirmed by the end", value: fmtCount(finalOrders) });

  const status = (s: string) => checks.filter((c) => c.status === s).length;
  const [fail, warn, pass] = [status("fail"), status("warn"), status("pass")];
  const verdict = {
    pass,
    fail,
    warn,
    text: !checks.length
      ? "Checks are unavailable for this run."
      : fail
        ? `${fail} of ${checks.length} checks failed${warn ? `, ${warn} warned` : ""}.`
        : warn
          ? `No check failed; ${warn} of ${checks.length} warned.`
          : `All ${checks.length} checks passed.`,
  };

  const opCount = new Map<string, number>();
  const causal = parsed
    ? checks.flatMap((c) => {
        const groups = c.status === "pass" ? [] : witnessGroups(parsed, c.id);
        return groups.length
          ? [
              {
                check: c.id,
                title: CHECK_WHY[c.id],
                groups: groups.length,
                rows: eventRows(groups[0], c.id),
              },
            ]
          : [];
      })
    : [];
  for (const c of causal) for (const r of c.rows) opCount.set(r.op, (opCount.get(r.op) ?? 0) + 1);

  const perBox = design.boxes.flatMap((box) => {
    const prefix = `requests_total{box="${box.id}",`;
    const by = new Map<string, number>();
    for (const b of buckets)
      for (const [k, v] of Object.entries(b.counters)) {
        if (!k.startsWith(prefix)) continue;
        const outcome = /outcome="([^"]*)"/.exec(k)?.[1] ?? "all";
        by.set(outcome, (by.get(outcome) ?? 0) + v);
      }
    const requests = [...by.values()].reduce((a, v) => a + v, 0);
    if (!requests) return [];
    return [
      {
        id: box.id,
        kind: CATALOGUE[box.kind].label,
        requests,
        outcomes: [...by].map(([o, v]) => `${o.replaceAll("_", " ")} ${fmtCount(v)}`).join(" · "),
      },
    ];
  });

  return {
    title: name,
    preset,
    origin,
    truncated: summary.truncated,
    facts: [
      { label: "Design", value: name },
      { label: "Preset", value: preset ?? "custom" },
      { label: "Engine", value: origin },
      { label: "Engine version", value: summary.engine_version },
      { label: "Seed", value: request.seed },
      { label: "Run length", value: fmtSeconds(request.duration_ms * 1e6, 3) },
      { label: "Events processed", value: fmtCount(summary.events_processed) },
      { label: "Result hash", value: summary.result_hash },
    ],
    scenario: [
      { label: "Buyers", value: fmtCount(buyers.count) },
      { label: "Arrival", value: arrivalText },
      {
        label: "Stock",
        value: scenario.skus.map((s) => `${s.id}: ${fmtCount(s.stock)}`).join(", "),
      },
      { label: "Per-user limit", value: String(scenario.skus[0]?.per_user_limit ?? "none") },
      { label: "Client timeout", value: fmtDuration(buyers.timeout_ms * 1e6) },
      {
        label: "Client retries",
        value:
          retry.max_attempts <= 1
            ? "none"
            : `${retry.backoff.kind.replaceAll("_", " ")} ×${retry.max_attempts}`,
      },
      { label: "Payment window", value: fmtDuration(scenario.payment_window_ms * 1e6) },
    ],
    boxes: design.boxes.map((box) => ({
      id: box.id,
      kind: CATALOGUE[box.kind].label,
      settings: nodeLines(box, {
        params,
        hot: false,
        incomingRoles: design.links.filter((l) => l.to === box.id).map((l) => l.role),
        engine: request.engine,
      })
        .map((l) => l.text)
        .join(" · "),
    })),
    links: design.links.map((l) => ({ from: l.from, to: l.to, role: ROLE_LABEL[l.role] })),
    stats: selectStats(buckets, buckets.length - 1, {
      params,
      summary: parsed,
      engine: request.engine,
    }),
    series,
    checks: checks.map((c) => ({
      id: c.id,
      label: CHECK_LABEL[c.id],
      status: c.status.toUpperCase() as "PASS" | "FAIL" | "WARN",
      value: checkValue(c),
      estimate: c.estimate === true,
      means: CHECK_MEANS[c.id],
    })),
    causal,
    verdict,
    highlights,
    eventOps: [...opCount].map(([op, count]) => ({ op, count })).sort((a, b) => b.count - a.count),
    perBox,
  };
}
