/**
 * Frames buffer v1 (engine `tokens.rs`), little-endian structure of arrays:
 * `"FCT1"`, `count: u32`, `weight: u32` (requests per token), `0u32`, then `t_ns: f64 × count`,
 * `token: u32 × count`, `box: u16 × count`, `status: u8 × count`.
 */
export const FRAMES_HEADER_BYTES = 16;
export const TOKEN_STATUS = { moving: 0, ok: 1, rejected: 2, failed: 3 } as const;

export interface TokenFrames {
  /** Requests each token stands for. */
  weight: number;
  t_ns: Float64Array;
  token: Uint32Array;
  box: Uint16Array;
  status: Uint8Array;
}

const MAGIC = [0x46, 0x43, 0x54, 0x31]; // "FCT1"

/** Views into `buf` (no copy). Throws Error("frames: bad magic") or Error("frames: truncated"). */
export function decodeFrames(buf: ArrayBuffer): TokenFrames {
  if (buf.byteLength < FRAMES_HEADER_BYTES) throw new Error("frames: truncated");
  const head = new Uint8Array(buf, 0, 4);
  if (MAGIC.some((b, i) => head[i] !== b)) throw new Error("frames: bad magic");
  const dv = new DataView(buf);
  const n = dv.getUint32(4, true);
  if (buf.byteLength < FRAMES_HEADER_BYTES + 15 * n) throw new Error("frames: truncated");
  // Each view starts at a multiple of its element size: 16, 16 + 8n, 16 + 12n, 16 + 14n.
  const o1 = FRAMES_HEADER_BYTES + 8 * n;
  const o2 = o1 + 4 * n;
  const o3 = o2 + 2 * n;
  return {
    weight: dv.getUint32(8, true),
    t_ns: new Float64Array(buf, FRAMES_HEADER_BYTES, n),
    token: new Uint32Array(buf, o1, n),
    box: new Uint16Array(buf, o2, n),
    status: new Uint8Array(buf, o3, n),
  };
}
