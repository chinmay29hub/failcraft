import type {
  BucketSnapshot,
  DomainEvent,
  Environment,
  FlashSaleSummary,
  LedgerSummary,
  RunSummary,
} from "@failcraft/schema-ts";
import { type BoxKind, metricId } from "@failcraft/sim-flashsale-ui";
import { createElement, type ReactElement, type ReactNode } from "react";
import { vi } from "vitest";
import { WorkspaceTabsContext } from "@/components/workspace/workspace";
import { WorkspaceProvider } from "@/components/workspace/workspace-provider";
import type { WorkspaceDoc } from "@/lib/workspace/doc";
import { docFromPreset, params } from "@/lib/workspace/load";
import type { RunRecord } from "@/lib/workspace/storage";
import { createWorkspaceStore } from "@/lib/workspace/store";

export function presetDoc(id = "01-naive-rmw"): WorkspaceDoc {
  const doc = docFromPreset(id);
  if (!doc) throw new Error(`unknown preset ${id}`);
  return doc;
}

/** The id of the first box of that kind. */
export function boxId(doc: WorkspaceDoc, kind: BoxKind): string {
  const box = (
    doc.request.params as { design: { boxes: { id: string; kind: string }[] } }
  ).design.boxes.find((b) => b.kind === kind);
  if (!box) throw new Error(`no ${kind} box`);
  return box.id;
}

/** Wraps `ui` in the workspace store and a tabs context whose `setTab` is a spy. */
export function withStore(ui: ReactNode, store = createWorkspaceStore(presetDoc())): ReactElement {
  const tabs = createElement(
    WorkspaceTabsContext.Provider,
    { value: { tab: "workspace", setTab: vi.fn() } },
    ui,
  );
  // biome-ignore lint/correctness/noChildrenProp: createElement's overloads require `children` in the props here
  return createElement(WorkspaceProvider, { store, children: tabs });
}

// Where the four oversell groups end: the first matches the mockup's events (2.406377 s).
const OVERSELL_ENDS_NS = [2_406_377_000, 2_640_118_000, 2_710_552_000, 3_020_904_000];

/** 100 buckets of 100 ms over 10 s, with the preset's metric ids and a summary of 4 oversells. */
export function fixtureRun(doc: WorkspaceDoc): { buckets: BucketSnapshot[]; summary: RunSummary } {
  const { scenario } = params(doc);
  const id = (kind: BoxKind) => boxId(doc, kind);
  const sku = scenario.skus[0].id;
  const ids = {
    orders: metricId("orders_confirmed_total", { sku }),
    oversold: metricId("oversold_units", { sku }),
    stock: metricId("stock_true", { sku }),
    latency: metricId("latency_ns", { box: id("buyers") }),
    wait: metricId("pool_wait_ns", { box: id("checkout") }),
    soldOut: metricId("requests_total", { box: id("buyers"), outcome: "sold_out" }),
  };
  const stock = scenario.skus[0].stock;
  const hist = (p: number) => ({ count: 100, max_ns: p, p50_ns: p / 4, p95_ns: p, p99_ns: p });
  let confirmed = 0;
  const buckets = Array.from({ length: 100 }, (_, i): BucketSnapshot => {
    const extra = OVERSELL_ENDS_NS.filter((t) => Math.floor(t / 100_000_000) === i).length;
    const orders = (i < stock / 20 ? 20 : 0) + extra;
    confirmed += orders;
    return {
      start_ns: i * 100_000_000,
      end_ns: (i + 1) * 100_000_000,
      counters: { [ids.orders]: orders, [ids.soldOut]: i < stock / 20 ? 0 : 12 },
      gauges: {
        [ids.oversold]: Math.max(0, confirmed - stock),
        [ids.stock]: stock - confirmed,
      },
      histograms: { [ids.latency]: hist((200 + 8 * i) * 1e6), [ids.wait]: hist(2e6 * i) },
    };
  });
  const read = (n: number, t_ns: number, attempt: number, value: number): DomainEvent => ({
    id: n,
    t_ns,
    box: id("postgres"),
    buyer: attempt,
    attempt,
    kind: { type: "read", sku, value },
  });
  const write = (n: number, t_ns: number, attempt: number): DomainEvent => ({
    ...read(n, t_ns, attempt, 0),
    kind: { type: "write", sku, value: 0 },
  });
  const witness_events = OVERSELL_ENDS_NS.flatMap((end, g) => [
    read(4 * g + 1, end - 5_174_000, 4512 + 10 * g, 1),
    read(4 * g + 2, end - 5_168_000, 4513 + 10 * g, 1),
    write(4 * g + 3, end - 259_000, 4512 + 10 * g),
    write(4 * g + 4, end, 4513 + 10 * g),
  ]);
  witness_events.push({
    id: 17,
    t_ns: 1_000_000_000,
    box: id("buyers"),
    buyer: 7,
    attempt: 7,
    kind: { type: "arrive" },
  });
  const sim_summary: FlashSaleSummary = {
    checks: [
      {
        id: "oversold",
        status: "fail",
        value: 4,
        witnesses: [0, 1, 2, 3].map((g) => [1, 2, 3, 4].map((k) => 4 * g + k)),
      },
      { id: "duplicate_orders", status: "pass", value: 0, witnesses: [] },
      { id: "fairness", status: "warn", value: 0.71, witnesses: [[17]] },
    ],
    witness_events,
    skus: [{ id: sku, initial: stock, confirmed, true_remaining: stock - confirmed, row_value: 0 }],
    latency: hist(992e6),
  };
  return {
    buckets,
    summary: {
      end_time_ns: 10_000_000_000,
      engine_version: "0.1.0",
      events_processed: 123_456,
      output_hash: "0".repeat(16),
      result_hash: "1".repeat(16),
      seed: "000000000000002a",
      sim: "flashsale",
      sim_summary,
      truncated: false,
    },
  };
}

/** Empties the Dexie database between tests (fake-indexeddb lives for the whole file). */
export async function wipeStorage(): Promise<void> {
  const { Dexie } = await import("dexie");
  const d = new Dexie("failcraft");
  try {
    await d.open();
    await Promise.all(d.tables.map((t) => t.clear()));
  } catch {
    // The database does not exist yet, so there is nothing to clear.
  } finally {
    d.close();
  }
}

/** A saved run of the preset; `over` replaces fields. */
export function runRecord(over: Partial<RunRecord> = {}): RunRecord {
  const doc = presetDoc();
  const { summary, buckets } = fixtureRun(doc);
  return {
    id: "r",
    sim: "flashsale",
    name: doc.name,
    createdAt: 1,
    doc,
    // A distinct output hash per id, so saveRun's same-run dedupe leaves test runs alone.
    summary: { ...summary, output_hash: `${over.id ?? "r"}`.padStart(16, "0").slice(-16) },
    buckets,
    ...over,
  };
}

/** What a real run ran on. */
export const env = (): Environment => ({
  target: "docker",
  cli_version: "0.1.0",
  docker_version: "27.3.1",
  compose_version: "2.30.3",
  docker_os: "linux",
  docker_arch: "arm64",
  docker_cpus: 8,
  docker_mem_bytes: 8_589_934_592,
  host_os: "darwin",
  host_arch: "arm64",
  images: { "failcraft/checkout": `sha256:${"a".repeat(64)}` },
});

/** What a real run's traffic generator did. */
export const ledger = (): LedgerSummary => ({
  planned: 2_000,
  sent: 1_998,
  skipped_after_end: 2,
  outcomes: { ok: 400, sold_out: 1_598 },
  max_lag_ns: 1_500_000,
  latency: { count: 1_998, p50_ns: 4e6, p95_ns: 9e6, p99_ns: 12e6, max_ns: 20e6 },
  faults: [{ at_ns: 2_000_000_000, role: "store", kind: "pause", error: null }],
});

/** A frames v1 buffer (`decodeFrames`) of `[t_ns, token, box, status]` records. */
export function framesBuffer(recs: [number, number, number, number][], weight = 1): ArrayBuffer {
  const n = recs.length;
  const buf = new ArrayBuffer(16 + 15 * n);
  const dv = new DataView(buf);
  new Uint8Array(buf, 0, 4).set([0x46, 0x43, 0x54, 0x31]); // "FCT1"
  dv.setUint32(4, n, true);
  dv.setUint32(8, weight, true);
  recs.forEach(([t, token, box, status], i) => {
    dv.setFloat64(16 + 8 * i, t, true);
    dv.setUint32(16 + 8 * n + 4 * i, token, true);
    dv.setUint16(16 + 12 * n + 2 * i, box, true);
    dv.setUint8(16 + 14 * n + i, status);
  });
  return buf;
}
