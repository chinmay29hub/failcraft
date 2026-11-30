// @vitest-environment node
import { TOKEN_STATUS, type TokenFrames } from "@failcraft/engine-client";
import type { Link } from "@failcraft/schema-ts";
import { expect, test } from "vitest";
import {
  boxPath,
  dwellPoint,
  edgePolyline,
  LINGER_NS,
  pointAlong,
  type Rect,
  type TokenScene,
  TokenTrack,
  TRAVEL_NS,
  tokenPositions,
} from "@/lib/workspace/tokens";

type Rec = [t_ns: number, token: number, box: number, status: number];

const frames = (recs: Rec[], weight = 1): TokenFrames => ({
  weight,
  t_ns: Float64Array.from(recs, (r) => r[0]),
  token: Uint32Array.from(recs, (r) => r[1]),
  box: Uint16Array.from(recs, (r) => r[2]),
  status: Uint8Array.from(recs, (r) => r[3]),
});

const rects: Record<string, Rect> = {
  buyers: { x: 0, y: 0, w: 200, h: 100 },
  lb: { x: 300, y: 0, w: 200, h: 100 },
  checkout: { x: 600, y: 0, w: 200, h: 100 },
  pg: { x: 900, y: 0, w: 200, h: 100 },
};
const links: Link[] = [
  { from: "buyers", to: "lb", role: "http" },
  { from: "lb", to: "checkout", role: "http" },
  { from: "checkout", to: "pg", role: "stock_store" },
] as Link[];
const scene: TokenScene = {
  boxIds: ["buyers", "lb", "checkout", "pg"],
  links,
  rect: (id) => rects[id],
};
const { moving, ok } = TOKEN_STATUS;

const at = (track: TokenTrack, t: number, s = scene) => {
  const { count, out } = tokenPositions(track, t, s, new Float32Array(3));
  return Array.from({ length: count }, (_, i) => [out[3 * i], out[3 * i + 1], out[3 * i + 2]]);
};

test("a token travels along the link path during the last TRAVEL_NS before its next hop", () => {
  const track = new TokenTrack();
  track.append(
    frames([
      [0, 7, 0, 0],
      [100e6, 7, 3, 0],
    ]),
  ); // [t_ns, token, box, status]
  const { count, out } = tokenPositions(track, 100e6 - TRAVEL_NS / 2, scene, new Float32Array(3));
  expect(count).toBe(1);
  expect([out[0], out[1], out[2]]).toEqual([550, 50, 0]); // midpoint of the 700px path from (200,50) to (900,50)
});

test("a backwards hop follows the reversed link path", () => {
  const track = new TokenTrack();
  track.append(
    frames([
      [0, 1, 3, moving],
      [10e6, 1, 0, ok],
    ]),
  );
  // travel = 10 ms; a quarter of the way from pg's left edge (900,50) back to buyers' right edge (200,50).
  expect(at(track, 2.5e6)).toEqual([[725, 50, moving]]);
});

test("a token dwells below its box between hops", () => {
  const track = new TokenTrack();
  track.append(
    frames([
      [0, 9, 1, moving],
      [500e6, 9, 2, moving],
    ]),
  );
  const r = rects.lb;
  const [[x, y, s]] = at(track, 100e6);
  expect(x).toBeGreaterThanOrEqual(r.x + 8);
  expect(x).toBeLessThanOrEqual(r.x + r.w - 8);
  expect(y).toBeGreaterThanOrEqual(r.y + r.h + 8);
  expect(y).toBeLessThanOrEqual(r.y + r.h + 20);
  expect(s).toBe(moving);
  expect(at(track, 300e6)).toEqual([[x, y, s]]);
  const p = dwellPoint(r, 9);
  expect([x, y]).toEqual([Math.fround(p.x), Math.fround(p.y)]);
  expect(dwellPoint(r, 9)).toEqual(p);
});

test("a final record lingers for LINGER_NS then disappears", () => {
  const track = new TokenTrack();
  const t = 10e6;
  track.append(
    frames([
      [0, 3, 1, moving],
      [t, 3, 1, ok],
    ]),
  );
  expect(at(track, t + LINGER_NS - 1)).toEqual([[expect.any(Number), expect.any(Number), ok]]);
  expect(at(track, t + LINGER_NS)).toEqual([]);
});

test("tokens before their first record are hidden", () => {
  const track = new TokenTrack();
  track.append(frames([[50e6, 4, 0, moving]]));
  expect(at(track, 50e6 - 1)).toEqual([]);
  expect(at(track, 50e6)).toHaveLength(1);
});

test("tokens naming a box missing from the layout are skipped", () => {
  const track = new TokenTrack();
  track.append(
    frames([
      [0, 1, 0, moving],
      [100e6, 1, 3, moving], // pg-bound
      [0, 2, 3, moving], // at pg
      [0, 3, 9, moving], // box index outside the design
    ]),
  );
  const noPg: TokenScene = { ...scene, rect: (id) => (id === "pg" ? undefined : rects[id]) };
  expect(at(track, 100e6 - TRAVEL_NS / 2, noPg)).toEqual([]);
  expect(at(track, 100e6 - TRAVEL_NS / 2)).toHaveLength(2);
});

test("a token whose hop has no path is skipped", () => {
  const track = new TokenTrack();
  track.append(
    frames([
      [0, 1, 0, moving],
      [100e6, 1, 3, moving],
    ]),
  );
  expect(at(track, 90e6, { ...scene, links: links.slice(0, 2) })).toEqual([]);
});

test("TokenTrack keeps a token's records in order across chunks", () => {
  const track = new TokenTrack();
  expect(track.weight).toBe(0);
  track.append(frames([[0, 7, 0, moving]], 4));
  track.append(frames([[100e6, 7, 3, moving]], 4));
  expect(track.tokenCount).toBe(1);
  expect(track.weight).toBe(4);
  expect(at(track, 100e6 - TRAVEL_NS / 2)).toEqual([[550, 50, moving]]);
  expect(at(track, 100e6)).toEqual([
    [Math.fround(dwellPoint(rects.pg, 7).x), Math.fround(dwellPoint(rects.pg, 7).y), moving],
  ]);
});

test("records after a token's final record are ignored", () => {
  const track = new TokenTrack();
  track.append(
    frames([
      [0, 5, 0, moving],
      [10e6, 5, 0, TOKEN_STATUS.failed],
    ]),
  );
  track.append(
    frames([
      [20e6, 5, 2, moving],
      [30e6, 5, 0, ok],
    ]),
  );
  expect(at(track, 25e6)).toEqual([[expect.any(Number), expect.any(Number), TOKEN_STATUS.failed]]);
  expect(at(track, 10e6 + LINGER_NS)).toEqual([]);
});

test("tokenPositions grows the output array", () => {
  const track = new TokenTrack();
  track.append(frames([0, 1, 2, 3].map((k): Rec => [0, k, k, moving])));
  const small = new Float32Array(3);
  const { count, out } = tokenPositions(track, 1, scene, small);
  expect(count).toBe(4);
  expect(out.length).toBeGreaterThanOrEqual(12);
  expect(out).not.toBe(small);
});

test("boxPath finds the shortest undirected path and returns null when disconnected", () => {
  expect(boxPath(links, "pg", "buyers")).toEqual(["pg", "checkout", "lb", "buyers"]);
  expect(boxPath(links, "buyers", "nowhere")).toBeNull();
  expect(boxPath(links, "lb", "lb")).toEqual(["lb"]);
});

test("boxPath breaks ties in link order", () => {
  const diamond = [
    { from: "a", to: "c", role: "http" },
    { from: "a", to: "b", role: "http" },
    { from: "b", to: "d", role: "http" },
    { from: "c", to: "d", role: "http" },
  ] as Link[];
  expect(boxPath(diamond, "a", "d")).toEqual(["a", "c", "d"]);
});

test("edgePolyline goes right-middle to left-middle through the mid x", () =>
  expect(edgePolyline({ x: 0, y: 0, w: 200, h: 100 }, { x: 400, y: 200, w: 200, h: 100 })).toEqual([
    { x: 200, y: 50 },
    { x: 300, y: 50 },
    { x: 300, y: 250 },
    { x: 400, y: 250 },
  ]));

test("pointAlong walks by arc length and clamps f", () => {
  const pts = [
    { x: 0, y: 0 },
    { x: 10, y: 0 },
    { x: 10, y: 0 },
    { x: 10, y: 30 },
  ];
  expect(pointAlong(pts, 0.25)).toEqual({ x: 10, y: 0 });
  expect(pointAlong(pts, 0.5)).toEqual({ x: 10, y: 10 });
  expect(pointAlong(pts, -1)).toEqual({ x: 0, y: 0 });
  expect(pointAlong(pts, 2)).toEqual({ x: 10, y: 30 });
});
