/** Chart scales. `niceDomain` and `yTicks` follow d3-array's tick algorithm (no dependency, P10-3). */

export function linear(domain: [number, number], range: [number, number]): (v: number) => number {
  const [d0, d1] = domain;
  const [r0, r1] = range;
  if (d0 === d1) return () => (r0 + r1) / 2;
  return (v) => r0 + ((v - d0) / (d1 - d0)) * (r1 - r0);
}

/** d3's tickIncrement: a positive step, or a negative `-1/step` for steps below 1 (avoids float noise). */
function tickIncrement(start: number, stop: number, count: number): number {
  const step = (stop - start) / Math.max(0, count);
  const power = Math.floor(Math.log10(step));
  const error = step / 10 ** power;
  const factor =
    error >= Math.sqrt(50) ? 10 : error >= Math.sqrt(10) ? 5 : error >= Math.sqrt(2) ? 2 : 1;
  return power >= 0 ? 10 ** power * factor : -(10 ** -power) / factor;
}

const at = (i: number, inc: number) => (inc < 0 ? i / -inc : i * inc);
const index = (v: number, inc: number) => (inc < 0 ? v * -inc : v / inc);

export function niceDomain(min: number, max: number, count = 5): [number, number] {
  if (min === max) return [min - 1, max + 1];
  let [lo, hi] = [min, max];
  let prev = Number.NaN;
  for (let n = 0; n < 10; n++) {
    const inc = tickIncrement(lo, hi, count);
    if (inc === prev) break;
    prev = inc;
    lo = at(Math.floor(index(lo, inc)), inc);
    hi = at(Math.ceil(index(hi, inc)), inc);
  }
  return [lo, hi];
}

export function yTicks(min: number, max: number, count = 5): number[] {
  const [lo, hi] = niceDomain(min, max, count);
  const inc = tickIncrement(lo, hi, count);
  const ticks: number[] = [];
  for (let i = Math.round(index(lo, inc)); i <= Math.round(index(hi, inc)); i++) {
    ticks.push(at(i, inc));
  }
  return ticks;
}

export function seqStep(v: number, min: number, max: number): 1 | 2 | 3 | 4 | 5 | 6 | 7 {
  if (min === max) return 4;
  return (1 + Math.min(6, Math.floor(((v - min) / (max - min)) * 7))) as 1 | 2 | 3 | 4 | 5 | 6 | 7;
}
