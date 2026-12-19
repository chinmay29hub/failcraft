import { readdirSync, readFileSync } from "node:fs";
import { dirname, join, sep } from "node:path";
import { gzipSync } from "node:zlib";
import { expect, test } from "@playwright/test";
import { ENGINE_VERSION } from "../lib/engine-version.generated";
import { stories } from "./content";

test.skip(({ browserName }) => browserName !== "chromium", "static HTML is read once");

const BUDGET = 300 * 1024;
const ENGINE_BUDGET = 1.5 * 1024 * 1024;
const out = join(__dirname, "..", "out");

function exportedPages(directory: string): string[] {
  const pages = readdirSync(directory, { recursive: true, encoding: "utf8" })
    .filter((file) => file === "index.html" || file.endsWith(`${sep}index.html`))
    .map((file) => dirname(file))
    .map((path) => (path === "." ? "/" : `/${path.split(sep).join("/")}/`))
    .filter((path) => !path.startsWith("/lab/"));
  return [...pages, "/404.html"].sort();
}

const paths = exportedPages(out);

test("every public page family is covered by the budget", () => {
  expect(paths).toEqual(
    expect.arrayContaining([
      "/",
      "/scenarios/",
      "/sim/flashsale/",
      "/docs/",
      "/docs/boxes/",
      "/embed/",
      `/stories/${stories()[0].slug}/`,
      "/404.html",
    ]),
  );
  expect(paths.some((path) => path.startsWith("/lab/"))).toBe(false);
});

test("the browser engine is within its budget", () => {
  const engine = join(out, "engine", ENGINE_VERSION);
  const worker = gzipSync(readFileSync(join(engine, "worker.js"))).length;
  const wasm = gzipSync(readFileSync(join(engine, "failcraft_engine_wasm_bg.wasm"))).length;
  expect(worker + wasm, `worker.js ${worker} bytes\nWebAssembly ${wasm} bytes`).toBeLessThanOrEqual(
    ENGINE_BUDGET,
  );
});

test("the default build ships no analytics", () => {
  const files = readdirSync(out, { recursive: true, withFileTypes: true });
  const found = files.flatMap((file) => {
    if (!file.isFile()) return [];
    const path = join(file.parentPath, file.name);
    const data = readFileSync(path);
    return data.includes("/_vercel/insights") || data.includes("@vercel/analytics") ? [path] : [];
  });
  expect(found).toEqual([]);
});

for (const path of paths) {
  test(`initial JS on ${path} is within the budget`, () => {
    const html = readFileSync(join(out, path === "/404.html" ? path : `${path}index.html`), "utf8");
    const srcs = new Set(
      [...html.matchAll(/<script\b[^>]*?\ssrc="([^"]+)"/g)].map(
        ([, s]) => new URL(s, "http://x").pathname,
      ),
    );
    const sizes = [...srcs].map((s) => [s, gzipSync(readFileSync(join(out, s))).length] as const);
    const total = sizes.reduce((n, [, b]) => n + b, 0);
    expect(total, sizes.map(([s, b]) => `${s} ${b}`).join("\n")).toBeLessThanOrEqual(BUDGET);
  });
}
