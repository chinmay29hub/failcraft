// Integer arithmetic only: truncate, never round, so no float artifacts and no "1000ms".
const MINUS = "−";

function compact(n: number, unit: number, suffix: string): string {
  const tenths = Math.floor(n / (unit / 10));
  const [whole, frac] = [Math.floor(tenths / 10), tenths % 10];
  return `${whole.toLocaleString("en-US")}${frac ? `.${frac}` : ""}${suffix}`;
}

export function fmtCount(n: number): string {
  const sign = n < 0 ? MINUS : "";
  const a = Math.floor(Math.abs(n));
  if (a < 100_000) return sign + a.toLocaleString("en-US");
  if (a < 1e6) return sign + compact(a, 1e3, "K");
  if (a < 1e9) return sign + compact(a, 1e6, "M");
  return sign + compact(a, 1e9, "B");
}

export function fmtDuration(ns: number): string {
  const n = Math.floor(ns);
  if (n < 1e6) {
    const h = Math.floor(n / 1e4);
    return `${Math.floor(h / 100)}.${String(h % 100).padStart(2, "0")}ms`;
  }
  if (n < 1e9) return `${Math.floor(n / 1e6)}ms`;
  const t = Math.floor(n / 1e8);
  return `${Math.floor(t / 10)}.${t % 10}s`;
}

export function fmtSeconds(ns: number, digits: 3 | 6): string {
  const q = Math.floor(Math.floor(ns) / 10 ** (9 - digits));
  const scale = 10 ** digits;
  return `${Math.floor(q / scale)}.${String(q % scale).padStart(digits, "0")}s`;
}
