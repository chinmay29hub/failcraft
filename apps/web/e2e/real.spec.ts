import type { RunUpdate } from "@failcraft/schema-ts";
import { expect, type Page, test } from "@playwright/test";
import preset01 from "../../../testdata/flashsale/presets/01-naive-rmw.json";

const engine = { engine_version: "t", protocol_version: 1, schema_version: 1, sims: ["flashsale"] };
const stack = {
  sim: "flashsale",
  design_id: "01-naive-rmw",
  project: "failcraft-t",
  services: [{ name: "pg", box: "pg", kind: "postgres", state: "running", health: "healthy" }],
  default_request: {
    schema_version: 1,
    sim: "flashsale",
    engine: "exact",
    seed: "000000000000002a",
    duration_ms: 1000,
    params: { design: preset01, scenario: {} },
  },
};
const read = (id: number, buyer: number, t_ns: number) => ({
  id,
  attempt: 1,
  box: "pg",
  buyer,
  t_ns,
  kind: { type: "read", sku: "tee", value: 1 },
});
const write = (id: number, buyer: number, t_ns: number) => ({
  id,
  attempt: 1,
  box: "pg",
  buyer,
  t_ns,
  kind: { type: "write", sku: "tee", value: 0 },
});
const metrics = {
  type: "metrics",
  buckets: [
    {
      start_ns: 0,
      end_ns: 1e8,
      gauges: {},
      counters: {
        'requests_total{box="buyers",outcome="ok"}': 3,
        'requests_total{box="buyers",outcome="sold_out"}': 2,
        'requests_total{box="buyers",outcome="timeout"}': 1,
        'requests_total{box="lb",outcome="ok"}': 99,
      },
      histograms: {
        'latency_ns{box="buyers"}': {
          count: 6,
          max_ns: 9e6,
          p50_ns: 1e6,
          p95_ns: 8e6,
          p99_ns: 9e6,
        },
      },
    },
  ],
};
const done = {
  type: "done",
  summary: {
    sim: "flashsale",
    seed: "000000000000002a",
    engine_version: "t",
    events_processed: 1,
    end_time_ns: 1e9,
    result_hash: "0000000000000000",
    output_hash: "0000000000000000",
    truncated: false,
    sim_summary: {
      checks: [
        { id: "oversold", status: "fail", value: 1, witnesses: [[1, 2, 3, 4]] },
        { id: "undersold", status: "pass", value: 0, witnesses: [], estimate: true },
      ],
      latency: { count: 6, max_ns: 9e6, p50_ns: 1e6, p95_ns: 8e6, p99_ns: 9e6 },
      skus: [{ id: "tee", initial: 1, confirmed: 2, row_value: 0, true_remaining: -1 }],
      witness_events: [read(1, 3, 10), read(2, 7, 11), write(3, 3, 12), write(4, 7, 13)],
    },
  },
};
const sse = (...batches: unknown[]) =>
  batches.map((b) => `event: updates\ndata: ${JSON.stringify([b])}\n\n`).join("");

async function mock(page: Page, sessionStatus = 200, batches: unknown[] = [metrics, done]) {
  await page.route("**/api/session", (r) =>
    sessionStatus === 200
      ? r.fulfill({ json: { csrf: "c", cli_version: "0", engine, stack } })
      : r.fulfill({ status: sessionStatus, body: "no" }),
  );
  await page.route("**/api/runs", (r) => r.fulfill({ status: 202, json: { id: "r1" } }));
  await page.route("**/api/runs/r1/events", (r) =>
    r.fulfill({ contentType: "text/event-stream", body: sse(...batches) }),
  );
}

test("real page runs and shows checks with the witness", async ({ page }) => {
  await mock(page);
  await page.goto("/lab/real/");
  await expect(page.getByTestId("design-id")).toHaveText("01-naive-rmw");
  await expect(page.getByText("pg (postgres): running, healthy")).toBeVisible();
  await page.getByRole("button", { name: "Run", exact: true }).first().click();
  await expect(page.getByTestId("check-oversold")).toContainText("FAIL");
  await expect(page.getByTestId("check-undersold")).toContainText("estimate");
  await expect(page.getByTestId("witness")).toHaveText(/req #\d+ and #\d+ both read stock = \d+/);
  await expect(page.getByTestId("sent")).toHaveText("6");
  await expect(page.getByTestId("ok")).toHaveText("3");
  await expect(page.getByTestId("sold-out")).toHaveText("2");
  await expect(page.getByTestId("errors")).toHaveText("1");
  await expect(page.getByTestId("p99")).toHaveText("9ms");
  await expect(page.getByText("measured (real)")).toBeVisible();
  await expect(page.getByRole("button", { name: "Run", exact: true }).first()).toBeEnabled();
});

test("real page shows predicted vs measured after done", async ({ page }) => {
  const prediction: Extract<RunUpdate, { type: "prediction" }> = {
    type: "prediction",
    profile: {
      id: "published",
      name: "Published defaults",
      source: "published",
      created: "2026-11-29T00:00:00Z",
    },
    predictions: [
      {
        engine: "exact",
        engine_version: "t",
        result_hash: "1".repeat(16),
        metrics: [{ metric: "orders_confirmed", predicted: 1, measured: 2, accuracy: 0.5 }],
      },
    ],
  };
  await mock(page, 200, [metrics, prediction, done]);
  await page.goto("/lab/real/");
  await page.getByRole("button", { name: "Run", exact: true }).first().click();
  await expect(page.getByTestId("status")).toHaveText("Done");
  const table = page.getByTestId("prediction-table");
  await expect(table.getByText("exact (modelled)")).toBeVisible();
  await expect(table.getByRole("row", { name: /Confirmed orders/ })).toContainText("50.0%");
});

test("without a session the page explains how to open it", async ({ page }) => {
  await mock(page, 401);
  await page.goto("/lab/real/");
  await expect(page.getByTestId("status")).toContainText("failcraft up");
  await expect(page.getByRole("button", { name: "Run", exact: true }).first()).toBeDisabled();
});
