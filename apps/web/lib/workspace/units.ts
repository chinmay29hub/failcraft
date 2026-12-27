export type Parsed = { value: number } | { error: string };

const NS_PER_MS = 1_000_000;
const MS_TEXT = /^(\d+)(?:\.(\d{1,6}))?$/;
const NUMBER = /^[+-]?(\d+\.?\d*|\.\d+)(e[+-]?\d+)?$/i;

export const U32_MAX = 4_294_967_295;

/** Milliseconds text to integer nanoseconds, exactly; null when malformed or above 2^53 − 1. */
export function parseMsToNs(text: string): number | null {
  const m = MS_TEXT.exec(text);
  if (!m) return null;
  const ns = BigInt(m[1]) * BigInt(NS_PER_MS) + BigInt((m[2] ?? "").padEnd(6, "0"));
  return ns > BigInt(Number.MAX_SAFE_INTEGER) ? null : Number(ns);
}

/** Whole part, plus the 6-digit fraction without trailing zeros when it is not zero. */
export function formatNsAsMs(ns: number): string {
  const frac = ns % NS_PER_MS;
  const whole = (ns - frac) / NS_PER_MS;
  if (frac === 0) return String(whole);
  return `${whole}.${String(frac).padStart(6, "0").replace(/0+$/, "")}`;
}

const grouped = (n: number) => n.toLocaleString("en-US");

function bounded(n: number, min?: number, max?: number): Parsed {
  if (min !== undefined && n < min) return { error: `Minimum is ${grouped(min)}.` };
  if (max !== undefined && n > max) return { error: `Maximum is ${grouped(max)}.` };
  return { value: n };
}

export function parseNumberField(text: string, min?: number, max?: number): Parsed {
  const t = text.trim();
  if (t === "") return { error: "Enter a value." };
  if (!NUMBER.test(t)) return { error: "Enter a number." };
  const n = Number(t);
  return Number.isFinite(n) ? bounded(n, min, max) : { error: "Enter a number." };
}

export function parseIntField(text: string, min?: number, max?: number): Parsed {
  const p = parseNumberField(text);
  if ("error" in p) return p;
  return Number.isInteger(p.value) ? bounded(p.value, min, max) : { error: "Whole numbers only." };
}

/** `minimum`/`maximum` from the schema, else the range of its `format` (uint32, uint64). */
export function schemaBounds(schema: Record<string, unknown>): { min?: number; max?: number } {
  const format = { uint32: U32_MAX, uint64: Number.MAX_SAFE_INTEGER }[String(schema.format)];
  return {
    min: typeof schema.minimum === "number" ? schema.minimum : format === undefined ? undefined : 0,
    max: typeof schema.maximum === "number" ? schema.maximum : format,
  };
}
