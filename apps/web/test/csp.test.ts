import { describe, expect, it } from "vitest";
import { CSP_BASE, cspFor, injectCsp, inlineScriptHashes } from "../scripts/csp.mjs";

describe("exported Content Security Policy", () => {
  it("ignores JSON-LD data blocks", () => {
    expect(
      inlineScriptHashes('<head><script type="application/ld+json">{}</script></head>'),
    ).toEqual([]);
  });

  it("hashes inline script text once and ignores external scripts", () => {
    const html = `<head data-x=">"><script data-src="label">a</script>
      <script a="src=pretend" SRC='/x.js'>ignore me</script>
      <!-- <script>b</script> --><script>a</script></head>`;
    expect(inlineScriptHashes(html)).toEqual([
      "'sha256-ypeBEsobvcr6wjGzmiPcTaeG7/gUfE5yuYB3ha/uSLs='",
    ]);
  });

  it("permits WebAssembly and blocks evaluative or unhashed inline JavaScript", () => {
    const value = cspFor("<head><script>a</script></head>");
    expect(value.startsWith(CSP_BASE)).toBe(true);
    const script = value.split("; ").find((directive) => directive.startsWith("script-src "));
    expect(script).toMatch(/^script-src 'self' 'sha256-/);
    expect(script).toContain("'wasm-unsafe-eval'");
    expect(script).not.toContain("'unsafe-inline'");
    expect(script).not.toContain("'unsafe-eval'");
    expect(value).not.toContain("frame-ancestors");
  });

  it("allows Google Tag Manager hosts only when NEXT_PUBLIC_GTM_ID is set", () => {
    const html = "<head><script>a</script></head>";
    expect(cspFor(html)).not.toContain("googletagmanager");
    process.env.NEXT_PUBLIC_GTM_ID = "GTM-ABCD1234";
    try {
      const value = cspFor(html);
      expect(value).toContain("script-src 'self' 'sha256-");
      expect(value).toMatch(/script-src [^;]*https:\/\/www\.googletagmanager\.com/);
      expect(value).toMatch(/connect-src 'self' https:\/\/www\.googletagmanager\.com/);
      expect(value).toMatch(/img-src 'self' data: blob: https:\/\/www\.googletagmanager\.com/);
      expect(value).not.toContain("'unsafe-inline' 'wasm");
      process.env.NEXT_PUBLIC_GTM_ID = "GTM-x";
      expect(cspFor(html)).not.toContain("googletagmanager");
    } finally {
      delete process.env.NEXT_PUBLIC_GTM_ID;
    }
  });

  it("writes the policy first, replaces existing policies and is idempotent", () => {
    const html = `<html><head data-example="x"><meta content="old" http-equiv='content-security-policy'><script>a</script></head><body></body></html>`;
    const injected = injectCsp(html);
    expect(injected).toMatch(
      /^<html><head data-example="x"><meta http-equiv="Content-Security-Policy"/,
    );
    expect(injected).not.toContain('content="old"');
    expect(injectCsp(injected)).toBe(injected);
    expect(() => injectCsp("<html><body></body></html>")).toThrow("explicit head");
  });
});
