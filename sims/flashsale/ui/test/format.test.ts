import { expect, test } from "vitest";
import { fmtCount, fmtDuration, fmtSeconds } from "../src";

test("format helpers", () => {
  expect([fmtCount(1233), fmtCount(-4), fmtCount(1_234_567)]).toEqual(["1,233", "−4", "1.2M"]);
  expect([fmtDuration(840e6), fmtDuration(2.1e9), fmtDuration(420_000)]).toEqual([
    "840ms",
    "2.1s",
    "0.42ms",
  ]);
  expect([fmtSeconds(3_204_999_999, 3), fmtSeconds(2_401_203_000, 6)]).toEqual([
    "3.204s",
    "2.401203s",
  ]);
});

test("fmtCount edges", () => {
  expect([fmtCount(99_999), fmtCount(100_000), fmtCount(123_456), fmtCount(-2_500_000)]).toEqual([
    "99,999",
    "100K",
    "123.4K",
    "−2.5M",
  ]);
  expect(fmtCount(1_000_000_000)).toBe("1B");
});

test("fmtDuration truncates and never rounds up a unit", () => {
  expect([fmtDuration(0), fmtDuration(999_999), fmtDuration(999_999_999)]).toEqual([
    "0.00ms",
    "0.99ms",
    "999ms",
  ]);
});
