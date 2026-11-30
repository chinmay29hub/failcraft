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
import { nodeLines, type Stat, selectStats } from "./metrics";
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
  }[];
  causal: { check: CheckId; title: string; groups: number; rows: EventRow[] }[];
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
    series: COMPARE_SERIES.map(({ id, label }) => {
      const [x, y] = seriesOf(input2, id);
      return { id, label, x, y };
    }),
    checks: checks.map((c) => ({
      id: c.id,
      label: CHECK_LABEL[c.id],
      status: c.status.toUpperCase() as "PASS" | "FAIL" | "WARN",
      value: checkValue(c),
      estimate: c.estimate === true,
    })),
    causal: parsed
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
      : [],
  };
}
