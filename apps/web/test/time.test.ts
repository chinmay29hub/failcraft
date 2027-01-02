// @vitest-environment node
import { expect, test } from "vitest";
import { relativeTime } from "@/lib/workspace/time";

const NOW = 1_700_000_000_000;
const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

test.each([
  [0, "now"],
  [MINUTE - 1, "now"],
  [MINUTE, "1 minute ago"],
  [2 * MINUTE, "2 minutes ago"],
  [HOUR - 1, "59 minutes ago"],
  [HOUR, "1 hour ago"],
  [2 * HOUR, "2 hours ago"],
  [DAY - 1, "23 hours ago"],
  [DAY, "yesterday"],
  [6 * DAY, "6 days ago"],
  [7 * DAY - 1, "6 days ago"],
  [7 * DAY, "last week"],
  [14 * DAY, "2 weeks ago"],
  [30 * DAY - 1, "4 weeks ago"],
  [30 * DAY, "last month"],
  [60 * DAY, "2 months ago"],
  [365 * DAY - 1, "12 months ago"],
  [365 * DAY, "last year"],
  [400 * DAY, "last year"],
  [730 * DAY, "2 years ago"],
])("past offset %i ms formats as %s", (offset, expected) => {
  expect(relativeTime(NOW - offset, NOW)).toBe(expected);
});

test.each([
  [MINUTE - 1, "now"],
  [MINUTE, "in 1 minute"],
  [HOUR - 1, "in 59 minutes"],
  [HOUR, "in 1 hour"],
  [DAY - 1, "in 23 hours"],
  [DAY, "tomorrow"],
  [7 * DAY - 1, "in 6 days"],
  [7 * DAY, "next week"],
  [30 * DAY - 1, "in 4 weeks"],
  [30 * DAY, "next month"],
  [365 * DAY - 1, "in 12 months"],
  [365 * DAY, "next year"],
  [730 * DAY, "in 2 years"],
])("future offset %i ms formats as %s", (offset, expected) => {
  expect(relativeTime(NOW + offset, NOW)).toBe(expected);
});
