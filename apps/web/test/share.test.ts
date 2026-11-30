// @vitest-environment node
import { describe, expect, test } from "vitest";
import type { WorkspaceDoc } from "@/lib/workspace/doc";
import {
  decodeShare,
  encodeShare,
  MAX_DECODED_BYTES,
  MAX_SHARE_CHARS,
  type SharePayload,
  shareUrl,
} from "@/lib/workspace/share";

const ok = () => null;
const sampleDoc = (over: { seed?: string; params?: unknown } = {}): WorkspaceDoc => ({
  v: 1,
  name: "Naive RMW",
  preset: "01-naive-rmw",
  request: {
    schema_version: 1,
    sim: "flashsale",
    engine: "exact",
    seed: over.seed ?? "0000000000000001",
    duration_ms: 10_000,
    options: { bucket_ms: 100, max_events: 1_000_000 },
    params: over.params ?? { boxes: [{ id: "a" }] },
  },
  layout: { a: { x: 1, y: 2 } },
});
const payload: SharePayload = { v: 1, engine_version: "0.1.0", doc: sampleDoc() };

async function deflateB64(text: string): Promise<string> {
  const body = new Response(new TextEncoder().encode(text)).body as ReadableStream<
    Uint8Array<ArrayBuffer>
  >;
  const bytes = new Uint8Array(
    await new Response(body.pipeThrough(new CompressionStream("deflate-raw"))).arrayBuffer(),
  );
  return btoa(String.fromCharCode(...bytes))
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
}

describe("share", () => {
  test("encodeShare/decodeShare round-trips a doc exactly", async () => {
    const p = {
      v: 1,
      engine_version: "0.1.0",
      doc: sampleDoc({ seed: "ffffffffffffffff", params: { p: 0.07 } }),
    } as const;
    expect(await decodeShare(await encodeShare(p), ok)).toEqual(p);
  });
  test("encoded payload is base64url without padding", async () =>
    expect(await encodeShare(payload)).toMatch(/^[A-Za-z0-9_-]+$/));
  const blob = (length: number): SharePayload => ({
    ...payload,
    doc: sampleDoc({ params: { blob: Array.from({ length }, (_, i) => `${i}-${Math.sin(i)}`) } }),
  });
  test("encodes large documents (chunked btoa)", async () => {
    const big = blob(3500);
    const encoded = await encodeShare(big);
    // More than one 0x8000-byte btoa chunk, still under the decode cap.
    expect(encoded.length).toBeGreaterThan((0x8000 * 4) / 3);
    expect(encoded.length).toBeLessThanOrEqual(MAX_SHARE_CHARS);
    expect(await decodeShare(encoded, ok)).toEqual(big);
  });
  test("a link over the cap encodes but does not decode", async () =>
    await expect(decodeShare(await encodeShare(blob(20000)), ok)).rejects.toMatchObject({
      code: "too_large",
    }));
  test("decodeShare rejects text that is not base64url", async () =>
    await expect(decodeShare("ab+/=", ok)).rejects.toMatchObject({ code: "malformed" }));
  test("decodeShare rejects empty input", async () =>
    await expect(decodeShare("", ok)).rejects.toMatchObject({ code: "malformed" }));
  test("decodeShare rejects truncated payloads", async () => {
    const s = await encodeShare(payload);
    await expect(decodeShare(s.slice(0, s.length >> 1), ok)).rejects.toMatchObject({
      code: "malformed",
    });
  });
  test("decodeShare rejects non-JSON", async () =>
    await expect(decodeShare(await deflateB64("not json"), ok)).rejects.toMatchObject({
      code: "malformed",
    }));
  test("decodeShare rejects invalid UTF-8", async () => {
    const body = new Response(new Uint8Array([0xff, 0xfe, 0xfd])).body as ReadableStream<
      Uint8Array<ArrayBuffer>
    >;
    const bytes = new Uint8Array(
      await new Response(body.pipeThrough(new CompressionStream("deflate-raw"))).arrayBuffer(),
    );
    const s = btoa(String.fromCharCode(...bytes))
      .replace(/\+/g, "-")
      .replace(/\//g, "_")
      .replace(/=+$/, "");
    await expect(decodeShare(s, ok)).rejects.toMatchObject({ code: "malformed" });
  });
  test("decodeShare rejects a decompression bomb", async () => {
    expect(MAX_DECODED_BYTES).toBe(1_048_576);
    await expect(decodeShare(await deflateB64(" ".repeat(2_000_000)), ok)).rejects.toMatchObject({
      code: "too_large",
    });
  });
  test("decodeShare rejects a newer version", async () =>
    await expect(
      decodeShare(await encodeShare({ ...payload, v: 2 } as never), ok),
    ).rejects.toMatchObject({ code: "unsupported_version" }));
  test("decodeShare rejects a wrong shape and names the field", async () => {
    const bad = {
      ...payload,
      doc: { ...payload.doc, request: { ...payload.doc.request, seed: "XYZ" } },
    };
    await expect(decodeShare(await encodeShare(bad), ok)).rejects.toMatchObject({
      code: "invalid",
      message: expect.stringContaining("seed"),
    });
  });
  test("decodeShare rejects a non-object and a missing engine_version", async () => {
    await expect(decodeShare(await deflateB64("[]"), ok)).rejects.toMatchObject({
      code: "invalid",
    });
    const { engine_version: _e, ...rest } = payload;
    await expect(decodeShare(await encodeShare(rest as never), ok)).rejects.toMatchObject({
      code: "invalid",
      message: expect.stringContaining("engine_version"),
    });
  });
  test("decodeShare reports the params validator's message", async () =>
    await expect(
      decodeShare(await encodeShare(payload), () => "design: boxes is required"),
    ).rejects.toMatchObject({
      code: "invalid",
      message: expect.stringContaining("boxes is required"),
    }));
  test("decodeShare rejects an oversized payload before decoding it", async () =>
    await expect(decodeShare("A".repeat(MAX_SHARE_CHARS + 1), ok)).rejects.toMatchObject({
      code: "too_large",
    }));
  test("shareUrl puts the payload in the fragment", () =>
    expect(shareUrl("https://failcraft.dev/sim/flashsale/", "abc")).toBe(
      "https://failcraft.dev/sim/flashsale/#d=abc",
    ));
});
