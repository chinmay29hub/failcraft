// @vitest-environment node
import { expect, test } from "vitest";
import { formatNsAsMs, parseIntField, parseMsToNs, parseNumberField } from "@/lib/workspace/units";

test("parseMsToNs converts exactly", () =>
  expect(["1.234567", "0.000001", "2100"].map(parseMsToNs)).toEqual([1_234_567, 1, 2_100_000_000]));

test("parseMsToNs rejects", () =>
  expect(["1.2345678", "-1", "1e3", "", " 1", "9007199254.740992"].map(parseMsToNs)).toEqual(
    Array(6).fill(null),
  ));

test("parseMsToNs accepts the largest safe value", () =>
  expect(parseMsToNs("9007199254.740991")).toBe(Number.MAX_SAFE_INTEGER));

test("formatNsAsMs round-trips", () => {
  for (const ns of [0, 1, 999_999, 1_234_567, 2_100_000_000, 1_500_000]) {
    expect(parseMsToNs(formatNsAsMs(ns))).toBe(ns);
  }
  expect(formatNsAsMs(1_500_000)).toBe("1.5");
  expect(formatNsAsMs(2_100_000_000)).toBe("2100");
  expect(formatNsAsMs(1)).toBe("0.000001");
});

test("parseIntField rejects decimals, negatives and values above u32", () => {
  const u32 = { min: 0, max: 4_294_967_295 };
  expect(parseIntField("", u32.min, u32.max)).toEqual({ error: "Enter a value." });
  expect(parseIntField("abc", u32.min, u32.max)).toEqual({ error: "Enter a number." });
  expect(parseIntField("1.5", u32.min, u32.max)).toEqual({ error: "Whole numbers only." });
  expect(parseIntField("-1", u32.min, u32.max)).toEqual({ error: "Minimum is 0." });
  expect(parseIntField("4294967296", u32.min, u32.max)).toEqual({
    error: "Maximum is 4,294,967,295.",
  });
  expect(parseIntField("4294967295", u32.min, u32.max)).toEqual({ value: 4_294_967_295 });
  expect(parseIntField(" 12 ", 0, 100)).toEqual({ value: 12 });
});

test("parseNumberField takes decimals and optional bounds", () => {
  expect(parseNumberField("0.25")).toEqual({ value: 0.25 });
  expect(parseNumberField("")).toEqual({ error: "Enter a value." });
  expect(parseNumberField("x")).toEqual({ error: "Enter a number." });
  expect(parseNumberField("-0.5", 0)).toEqual({ error: "Minimum is 0." });
  expect(parseNumberField("2", 0, 1)).toEqual({ error: "Maximum is 1." });
  expect(parseNumberField("1e999")).toEqual({ error: "Enter a number." });
  expect(parseNumberField("-1e999")).toEqual({ error: "Enter a number." });
  expect(parseIntField("1e999")).toEqual({ error: "Enter a number." });
});
