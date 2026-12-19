// @vitest-environment node
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test } from "vitest";
import { vercelConfig, writeOutput } from "../scripts/vercel-output.mjs";

function apply(path: string, preview = false) {
  const headers: Record<string, string> = {};
  for (const route of vercelConfig({ preview }).routes) {
    if ("handle" in route) break; // assertion paths exist in the static fixture
    const pattern = new RegExp(route.src);
    if (!pattern.test(path)) continue;
    for (const [name, value] of Object.entries(route.headers ?? {})) {
      headers[name] = path.replace(pattern, value);
    }
    if (route.status && !route.continue) return { status: route.status, headers };
  }
  return { status: 200, headers };
}

test("canonical page URLs redirect while static assets stay at their original paths", () => {
  for (const page of ["/docs", "/stories/x"]) {
    expect(apply(page)).toEqual({ status: 308, headers: { Location: `${page}/` } });
  }
  for (const asset of ["/og.png", "/engine/0.1.0/worker.js", "/sitemap.xml"]) {
    expect(apply(asset).status).toBe(200);
  }
});

test("normal pages deny framing and cross-origin embeds stay frameable", () => {
  for (const path of ["/", "/docs/"]) {
    expect(apply(path).headers).toMatchObject({
      "Content-Security-Policy": "frame-ancestors 'none'",
      "X-Frame-Options": "DENY",
      "X-Content-Type-Options": "nosniff",
    });
  }
  const embed = apply("/embed/").headers;
  expect(embed["X-Frame-Options"]).toBeUndefined();
  expect(embed["Content-Security-Policy"]).toBeUndefined();
  expect(embed["Cross-Origin-Opener-Policy"]).toBeUndefined();
  expect(embed["Cross-Origin-Embedder-Policy"]).toBeUndefined();
});

test("only immutable assets use the one-year cache and previews are noindex", () => {
  for (const path of ["/engine/0.1.0/worker.js", "/_next/static/chunk.js"]) {
    expect(apply(path).headers["Cache-Control"]).toBe("public, max-age=31536000, immutable");
  }
  expect(apply("/docs/").headers["Cache-Control"]).toBeUndefined();
  expect(apply("/docs/", true).headers["X-Robots-Tag"]).toBe("noindex");
  expect(apply("/docs/").headers["X-Robots-Tag"]).toBeUndefined();
});

test("copies the exported pages and creates the Build Output config", () => {
  const scratch = mkdtempSync(join(tmpdir(), "failcraft-vercel-"));
  try {
    const outDir = join(scratch, "out");
    const destDir = join(scratch, ".vercel", "output");
    mkdirSync(outDir);
    writeFileSync(join(outDir, "index.html"), "home");
    writeFileSync(join(outDir, "404.html"), "missing");
    writeOutput({ outDir, destDir, preview: true });
    expect(readFileSync(join(destDir, "static/index.html"), "utf8")).toBe("home");
    expect(readFileSync(join(destDir, "static/404.html"), "utf8")).toBe("missing");
    expect(JSON.parse(readFileSync(join(destDir, "config.json"), "utf8"))).toEqual(
      vercelConfig({ preview: true }),
    );
    expect(() => writeOutput({ outDir, destDir: outDir, preview: false })).toThrow(
      "separate directories",
    );
  } finally {
    rmSync(scratch, { recursive: true });
  }
});
