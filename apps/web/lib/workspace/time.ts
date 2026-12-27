const UNITS: [Intl.RelativeTimeFormatUnit, number][] = [
  ["day", 86_400_000],
  ["hour", 3_600_000],
  ["minute", 60_000],
];
const rtf = new Intl.RelativeTimeFormat("en", { numeric: "auto" });

/** "2 hours ago", "yesterday", "now". */
export function relativeTime(then: number, now = Date.now()): string {
  const dt = then - now;
  for (const [unit, ms] of UNITS)
    if (Math.abs(dt) >= ms) return rtf.format(Math.trunc(dt / ms), unit);
  return rtf.format(0, "second");
}
