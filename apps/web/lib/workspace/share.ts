import { DocError, parseDoc, type WorkspaceDoc } from "./doc";

export const SHARE_VERSION = 1;
export const MAX_SHARE_URL = 8192;
export const MAX_DECODED_BYTES = 1_048_576;
/** Links over `MAX_SHARE_URL` are never made; this only stops a huge fragment before decoding. */
export const MAX_SHARE_CHARS = 65_536;

export interface SharePayload {
  v: 1;
  engine_version: string;
  doc: WorkspaceDoc;
}

export class ShareError extends Error {
  override name = "ShareError";
  constructor(
    readonly code: "malformed" | "too_large" | "unsupported_version" | "invalid",
    message: string,
  ) {
    super(message);
  }
}

// Response/ReadableStream rather than Blob.stream(): jsdom's Blob has no stream().
const toStream = (b: Uint8Array) =>
  new Response(b as BodyInit).body as ReadableStream<Uint8Array<ArrayBuffer>>;

export async function encodeShare(p: SharePayload): Promise<string> {
  const packed = toStream(new TextEncoder().encode(JSON.stringify(p))).pipeThrough(
    new CompressionStream("deflate-raw"),
  );
  const bytes = new Uint8Array(await new Response(packed).arrayBuffer());
  let bin = "";
  for (let i = 0; i < bytes.length; i += 0x8000)
    bin += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

async function inflate(s: string): Promise<string> {
  if (s.length > MAX_SHARE_CHARS) throw new ShareError("too_large", "share link is too long");
  if (!/^[A-Za-z0-9_-]+$/.test(s)) throw new ShareError("malformed", "not base64url");
  const bin = atob(s.replace(/-/g, "+").replace(/_/g, "/")); // length % 4 === 1 throws
  const reader = toStream(Uint8Array.from(bin, (c) => c.charCodeAt(0)))
    .pipeThrough(new DecompressionStream("deflate-raw"))
    .getReader();
  const chunks: Uint8Array[] = [];
  let n = 0;
  for (;;) {
    const { done, value } = await reader.read();
    if (done) break;
    n += value.length;
    if (n > MAX_DECODED_BYTES) {
      await reader.cancel().catch(() => {});
      throw new ShareError("too_large", "decoded payload is too large");
    }
    chunks.push(value);
  }
  const all = new Uint8Array(n);
  let at = 0;
  for (const c of chunks) {
    all.set(c, at);
    at += c.length;
  }
  return new TextDecoder("utf-8", { fatal: true }).decode(all);
}

export async function decodeShare(
  s: string,
  validateParams: (p: unknown) => string | null,
): Promise<SharePayload> {
  let v: unknown;
  try {
    v = JSON.parse(await inflate(s));
  } catch (e) {
    if (e instanceof ShareError) throw e;
    throw new ShareError("malformed", "share link is damaged");
  }
  if (typeof v !== "object" || v === null || Array.isArray(v))
    throw new ShareError("invalid", "payload must be an object");
  const o = v as Record<string, unknown>;
  if (typeof o.v === "number" && o.v > SHARE_VERSION)
    throw new ShareError("unsupported_version", `share version ${o.v} is not supported`);
  if (o.v !== SHARE_VERSION) throw new ShareError("invalid", "payload.v must be 1");
  for (const k of Object.keys(o))
    if (!["v", "engine_version", "doc"].includes(k))
      throw new ShareError("invalid", `payload: unknown field "${k}"`);
  if (typeof o.engine_version !== "string")
    throw new ShareError("invalid", "payload.engine_version must be a string");
  try {
    return { v: 1, engine_version: o.engine_version, doc: parseDoc(o.doc, validateParams) };
  } catch (e) {
    if (e instanceof DocError) throw new ShareError("invalid", e.message);
    throw e;
  }
}

export const shareUrl = (base: string, encoded: string): string => `${base}#d=${encoded}`;
