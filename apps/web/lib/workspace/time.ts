const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;
const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ["year", 365 * DAY],
  ["month", 30 * DAY],
  ["week", 7 * DAY],
  ["day", DAY],
  ["hour", HOUR],
  ["minute", MINUTE],
];
const rtf = new Intl.RelativeTimeFormat("en", { numeric: "auto" });

/** "2 hours ago", "yesterday", "last week", "last year", "now". */
export function relativeTime(then: number, now = Date.now()): string {
  const dt = then - now;
  for (const [unit, ms] of UNITS)
    if (Math.abs(dt) >= ms) return rtf.format(Math.trunc(dt / ms), unit);
  return rtf.format(0, "second");
}
