import { readFileSync } from "node:fs";
import { join } from "node:path";
import { gzipSync } from "node:zlib";
import { expect, test } from "@playwright/test";
import { boxes, stories } from "./content";

test.skip(({ browserName }) => browserName !== "chromium", "static HTML is read once");

const BUDGET = 300 * 1024;
const out = join(__dirname, "..", "out");
const paths = [
  "/",
  "/scenarios/",
  "/sim/flashsale/",
  "/embed/",
  `/stories/${stories()[0].slug}/`,
  "/docs/",
  "/docs/boxes/",
  `/docs/boxes/${boxes()[0].kind}/`,
];

for (const path of paths) {
  test(`initial JS on ${path} is within the budget`, () => {
    const html = readFileSync(join(out, path, "index.html"), "utf8");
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
