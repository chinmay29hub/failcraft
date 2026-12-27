import { TOKEN_STATUS, type TokenFrames } from "@failcraft/engine-client";
import type { Link } from "@failcraft/schema-ts";

export const TRAVEL_NS = 40_000_000; // shortcut: visual tuning knob (sim time a dot spends on links)
export const LINGER_NS = 150_000_000; // a finished request stays visible this long

export type Rect = { x: number; y: number; w: number; h: number };
export type Point = { x: number; y: number };

export interface TokenScene {
  /** The run request's design order (box index → id). */
  boxIds: string[];
  /** The run request's links. */
  links: Link[];
  /** The box's current flow-space rectangle. */
  rect(id: string): Rect | undefined;
}

/** One token's records, time-ordered. `done` once a final (non-moving) record is in. */
type Records = { t: number[]; box: number[]; status: number[]; done: boolean };

export class TokenTrack {
  /** Requests each dot stands for; 0 until the first chunk. */
  weight = 0;
  private readonly tokens = new Map<number, Records>();

  /** Groups records per token, keeping time order across chunks. */
  append(f: TokenFrames): void {
    this.weight = f.weight;
    for (let i = 0; i < f.t_ns.length; i++) {
      let r = this.tokens.get(f.token[i]);
      if (!r) {
        r = { t: [], box: [], status: [], done: false };
        this.tokens.set(f.token[i], r);
      }
      // Server work that goes on after a client timeout is not drawn (P3b-4).
      if (r.done) continue;
      const t = f.t_ns[i];
      let at = r.t.length;
      while (at > 0 && r.t[at - 1] > t) at--;
      r.t.splice(at, 0, t);
      r.box.splice(at, 0, f.box[i]);
      r.status.splice(at, 0, f.status[i]);
      if (f.status[i] !== TOKEN_STATUS.moving) r.done = true;
    }
  }

  get tokenCount(): number {
    return this.tokens.size;
  }

  /** Each token's records, for `tokenPositions`. */
  entries(): IterableIterator<[number, Records]> {
    return this.tokens.entries();
  }
}

/** Index of the last time ≤ t, or −1. */
function lastAtOrBefore(ts: number[], t: number): number {
  let lo = 0;
  let hi = ts.length;
  while (lo < hi) {
    const mid = (lo + hi) >> 1;
    if (ts[mid] <= t) lo = mid + 1;
    else hi = mid;
  }
  return lo - 1;
}

/** [x, y, status] per visible dot; grows `out` when needed and returns the array it wrote. */
export function tokenPositions(
  track: TokenTrack,
  t_ns: number,
  scene: TokenScene,
  out: Float32Array,
): { count: number; out: Float32Array } {
  let count = 0;
  const rectOf = (box: number) => {
    const id = scene.boxIds[box];
    return id === undefined ? undefined : scene.rect(id);
  };
  // Paths are per call: the layout can change between frames.
  const paths = new Map<number, Point[] | null>();
  const pathOf = (from: number, to: number) => {
    const key = from * 65_536 + to;
    let p = paths.get(key);
    if (p === undefined) {
      p = hopPolyline(scene, from, to);
      paths.set(key, p);
    }
    return p;
  };
  const emit = (p: Point, status: number) => {
    if (out.length < 3 * (count + 1)) {
      const grown = new Float32Array(Math.max(2 * out.length, 3 * (count + 1)));
      grown.set(out);
      out = grown;
    }
    out[3 * count] = p.x;
    out[3 * count + 1] = p.y;
    out[3 * count + 2] = status;
    count++;
  };

  for (const [token, r] of track.entries()) {
    const i = lastAtOrBefore(r.t, t_ns);
    if (i < 0) continue;
    const ti = r.t[i];
    const status = r.status[i];
    if (status !== TOKEN_STATUS.moving) {
      const rect = rectOf(r.box[i]);
      if (rect && t_ns - ti < LINGER_NS) emit(dwellPoint(rect, token), status);
      continue;
    }
    const n = i + 1;
    if (n < r.t.length && r.box[n] !== r.box[i]) {
      const travel = Math.min(TRAVEL_NS, r.t[n] - ti);
      const start = r.t[n] - travel;
      if (t_ns >= start) {
        const path = pathOf(r.box[i], r.box[n]);
        if (path) emit(pointAlong(path, (t_ns - start) / travel), TOKEN_STATUS.moving);
        continue;
      }
    }
    const rect = rectOf(r.box[i]);
    if (rect) emit(dwellPoint(rect, token), status);
  }
  return { count, out };
}

/** The polyline from box index `from` to `to` along the link path, or null (rule 5–6). */
function hopPolyline(scene: TokenScene, from: number, to: number): Point[] | null {
  const a = scene.boxIds[from];
  const b = scene.boxIds[to];
  if (a === undefined || b === undefined) return null;
  const ids = boxPath(scene.links, a, b);
  if (!ids) return null;
  const rects: Rect[] = [];
  for (const id of ids) {
    const r = scene.rect(id);
    if (!r) return null;
    rects.push(r);
  }
  const points: Point[] = [];
  for (let j = 0; j + 1 < ids.length; j++) {
    const forward = scene.links.some((l) => l.from === ids[j] && l.to === ids[j + 1]);
    points.push(
      ...(forward
        ? edgePolyline(rects[j], rects[j + 1])
        : edgePolyline(rects[j + 1], rects[j]).reverse()),
    );
  }
  return points;
}

/** Shortest path over links taken as undirected; ties go to the earlier link. */
export function boxPath(links: Link[], from: string, to: string): string[] | null {
  const parent = new Map<string, string>([[from, from]]);
  const queue = [from];
  for (let q = 0; q < queue.length; q++) {
    const at = queue[q];
    if (at === to) {
      const path = [to];
      for (let c = to; c !== from; ) {
        c = parent.get(c) as string;
        path.push(c);
      }
      return path.reverse();
    }
    for (const l of links) {
      const next = l.from === at ? l.to : l.to === at ? l.from : undefined;
      if (next !== undefined && !parent.has(next)) {
        parent.set(next, at);
        queue.push(next);
      }
    }
  }
  return null;
}

/** a right-middle → (midX, a.cy) → (midX, b.cy) → b left-middle, matching the canvas handles. */
export function edgePolyline(a: Rect, b: Rect): Point[] {
  const ax = a.x + a.w;
  const ay = a.y + a.h / 2;
  const by = b.y + b.h / 2;
  const mid = (ax + b.x) / 2;
  return [
    { x: ax, y: ay },
    { x: mid, y: ay },
    { x: mid, y: by },
    { x: b.x, y: by },
  ];
}

/** The point at fraction `f` (clamped to [0, 1]) of the polyline's arc length. */
export function pointAlong(points: Point[], f: number): Point {
  const lens: number[] = [];
  let total = 0;
  for (let j = 0; j + 1 < points.length; j++) {
    const d = Math.hypot(points[j + 1].x - points[j].x, points[j + 1].y - points[j].y);
    lens.push(d);
    total += d;
  }
  let left = Math.min(1, Math.max(0, f)) * total;
  for (let j = 0; j < lens.length; j++) {
    if (lens[j] > 0 && left <= lens[j]) {
      const k = left / lens[j];
      const p = points[j];
      const q = points[j + 1];
      return { x: p.x + (q.x - p.x) * k, y: p.y + (q.y - p.y) * k };
    }
    left -= lens[j];
  }
  return points[points.length - 1];
}

/** A stable spot for `token` in the band just below the box: [x+8, x+w−8] × [y+h+8, y+h+20]. */
export function dwellPoint(r: Rect, token: number): Point {
  const h = Math.imul(token ^ 0x9e3779b9, 0x85ebca6b) >>> 0;
  const fx = (h & 0xffff) / 0xffff;
  const fy = (h >>> 16) / 0xffff;
  return { x: r.x + 8 + fx * Math.max(0, r.w - 16), y: r.y + r.h + 8 + fy * 12 };
}
