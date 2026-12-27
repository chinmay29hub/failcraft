import { expect, test } from "vitest";
import metricVector from "../../../../testdata/calibration/accuracy-metrics.json";
import { fmtAccuracy, fmtMetricValue, METRIC_LABEL, metricLabel } from "../src/prediction";
import { CHECK_LABEL } from "../src/results";

test("labels cover the accuracy metrics in vector order", () => {
  expect(Object.keys(METRIC_LABEL)).toEqual(metricVector.metrics);
});

test("known check rows use the check label and unknown rows retain their name", () => {
  expect(metricLabel("check:oversold")).toBe(`${CHECK_LABEL.oversold} (check value)`);
  expect(metricLabel("check:future_check")).toBe("check:future_check");
  expect(metricLabel("custom_metric")).toBe("custom_metric");
});

test("formats accuracy, durations, counts and check values", () => {
  expect(fmtAccuracy(0.8344)).toBe("83.4%");
  expect(fmtMetricValue("latency_p99_ms", 12.345)).toBe("12.3 ms");
  expect(fmtMetricValue("sell_out_s", 1.5)).toBe("1.50 s");
  expect(fmtMetricValue("orders_confirmed", 1200)).toBe("1,200");
  expect(fmtMetricValue("check:fairness", 0.12345)).toBe("0.123");
});
