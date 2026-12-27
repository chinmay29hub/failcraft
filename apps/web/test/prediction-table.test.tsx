import type { Prediction, ProfileRef } from "@failcraft/schema-ts";
import { MODE_LABEL } from "@failcraft/sim-flashsale-ui";
import { render, screen, within } from "@testing-library/react";
import { expect, test } from "vitest";
import { PredictionTable } from "@/components/real/prediction-table";

const profile: ProfileRef = {
  id: "published",
  name: "Published defaults",
  source: "published",
  created: "2026-11-29T00:00:00Z",
};
const exact: Prediction = {
  engine: "exact",
  engine_version: "test",
  result_hash: "1".repeat(16),
  metrics: [{ metric: "ok", predicted: 90, measured: 100, accuracy: 0.9 }],
};
const flow: Prediction = {
  ...exact,
  engine: "flow",
  metrics: [
    { metric: "ok", predicted: 70, measured: 100, accuracy: 0.7 },
    { metric: "sold_out", predicted: 12, measured: 0, accuracy: 0 },
  ],
};

test("renders labels, measured value and accuracy with neutral styling", () => {
  const { container } = render(<PredictionTable profile={profile} predictions={[exact]} />);
  expect(screen.getByText(MODE_LABEL.real)).toBeVisible();
  expect(screen.getByText(MODE_LABEL.exact)).toBeVisible();
  expect(screen.getByText("Profile: Published defaults · published defaults")).toBeVisible();
  const row = screen.getByRole("row", { name: /OK replies/ });
  expect(
    within(row)
      .getAllByRole("cell")
      .map((cell) => cell.textContent),
  ).toEqual(["90", "100", "90.0%"]);
  expect(container.innerHTML).not.toMatch(/\b(text|bg|border)-(red|green|amber)\b/);
  expect(screen.queryByRole("columnheader", { name: "Predicted (flow)" })).toBeNull();
});

test("flow extends the columns and the union of metrics after exact rows", () => {
  render(<PredictionTable predictions={[flow, exact]} />);
  expect(screen.getByRole("columnheader", { name: "Predicted (flow)" })).toBeVisible();
  expect(screen.getByText(MODE_LABEL.flow)).toBeVisible();
  expect(screen.getAllByRole("rowheader").map((cell) => cell.textContent)).toEqual([
    "OK replies",
    "Sold-out replies",
  ]);
  expect(screen.getByText("70.0%")).toBeVisible();
});

test("empty predictions show the empty state", () => {
  render(<PredictionTable predictions={[]} />);
  expect(screen.getByText("This run file has no prediction.")).toBeVisible();
  expect(screen.queryByRole("table")).toBeNull();
});
