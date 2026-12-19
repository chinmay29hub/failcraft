import { execFile } from "node:child_process";
import { mkdir, readdir, readFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { chromium } from "@playwright/test";

const minimums = { performance: 0.9, accessibility: 0.95, "best-practices": 0.95, seo: 0.9 };
const categories = Object.keys(minimums);
const audit = promisify(execFile);
const app = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const [baseURL, output] = process.argv.slice(2);
if (!baseURL || !output) {
  throw new Error("usage: node scripts/lighthouse.mjs <baseUrl> <outDir>");
}
const base = new URL(baseURL);
const loopback = ["localhost", "127.0.0.1", "[::1]"].includes(base.hostname);
const outDir = resolve(output);
await mkdir(outDir, { recursive: true });

async function firstPage(path) {
  const entries = await readdir(join(app, "out", path), { withFileTypes: true });
  const page = entries
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name)
    .sort()[0];
  if (!page) {
    throw new Error(`no exported pages under ${path}`);
  }
  return `/${path}/${page}/`;
}

function seoWithoutCanonical(report) {
  let sum = 0;
  let weight = 0;
  for (const ref of report.categories.seo.auditRefs) {
    const score = report.audits[ref.id]?.score;
    if (ref.id !== "canonical" && typeof score === "number") {
      sum += score * ref.weight;
      weight += ref.weight;
    }
  }
  return weight > 0 ? sum / weight : report.categories.seo.score;
}

const paths = [
  "/",
  await firstPage("stories"),
  "/docs/",
  await firstPage("docs/boxes"),
  "/sim/flashsale/",
];
const results = [];
const errors = [];
for (const [index, path] of paths.entries()) {
  const reportPath = join(outDir, `lh-${index + 1}.json`);
  await audit(
    "npx",
    [
      "-y",
      "lighthouse@13.6.0",
      new URL(path, base).href,
      "--preset=desktop",
      `--only-categories=${categories.join(",")}`,
      "--quiet",
      "--chrome-flags=--headless=new",
      "--output=json",
      `--output-path=${reportPath}`,
    ],
    {
      env: { ...process.env, CHROME_PATH: process.env.CHROME_PATH ?? chromium.executablePath() },
    },
  );
  const report = JSON.parse(await readFile(reportPath, "utf8"));
  const canonicalOnLocalhost = loopback && report.audits.canonical?.score === 0;
  if (canonicalOnLocalhost) {
    console.log(`${path} has an off-origin canonical for this local audit`);
  }
  const row = { page: path };
  for (const name of categories) {
    const score =
      name === "seo" && canonicalOnLocalhost
        ? seoWithoutCanonical(report)
        : report.categories[name]?.score;
    row[name] = score;
    if (typeof score !== "number" || score < minimums[name]) {
      errors.push(`${path} ${name} scored ${score ?? "unavailable"}, minimum ${minimums[name]}`);
    }
  }
  results.push(row);
  if (path === "/sim/flashsale/" && errors.some((error) => error.startsWith(`${path} `))) {
    const opportunities = Object.values(report.audits)
      .filter(({ details }) => details?.type === "opportunity")
      .sort((a, b) => (b.details.overallSavingsMs ?? 0) - (a.details.overallSavingsMs ?? 0))
      .slice(0, 3);
    for (const item of opportunities) {
      console.log(`${path} ${item.title}${item.displayValue ? ` (${item.displayValue})` : ""}`);
    }
  }
}

console.table(results);
if (errors.length > 0) {
  console.error(errors.join("\n"));
  process.exitCode = 1;
}
