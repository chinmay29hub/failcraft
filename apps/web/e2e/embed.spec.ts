import { createServer } from "node:http";
import { expect, test } from "@playwright/test";
import { SITE_URL } from "../lib/site";
import { canvasReady, naive, notice } from "./helpers";

test("the embed plays a preset with key metrics and no site chrome", async ({ page }) => {
  await page.goto("/embed/#preset=01-naive-rmw");
  await expect(page.locator("[data-site-chrome]").first()).toBeHidden();
  // Opening the embed starts nothing: it waits for the visitor to press Run.
  await expect(page.getByText(/Nothing has run yet/)).toBeVisible();
  await expect(page.getByTestId("stat-orders-value")).toHaveText("—");
  await page.getByRole("button", { name: "Run simulation" }).click();
  await expect(page.getByTestId("stat-orders-value")).not.toHaveText("—", { timeout: 30_000 });
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByRole("button", { name: "Play" })).toBeVisible();
});

test("the embed respects reduced motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/embed/#preset=01-naive-rmw");
  await page.getByRole("button", { name: "Run simulation" }).click();
  await expect(page.getByText("10.000s / 10.000s")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByTestId("stat-oversold-value")).toHaveText(/^[1-9]/);
  await expect(page.getByRole("button", { name: "Play" })).toBeVisible();
});

test("the embed works inside an iframe on another origin", async ({ page, baseURL }) => {
  await page.setContent(
    `<iframe title="player" width="640" height="460" src="${baseURL}/embed/?preset=01-naive-rmw"></iframe>`,
  );
  await page.frameLocator("iframe").getByRole("button", { name: "Run simulation" }).click();
  await expect(page.frameLocator("iframe").getByTestId("stat-orders-value")).not.toHaveText("—", {
    timeout: 30_000,
  });
});

test("unsupported embed fragments show a message and the default preset", async ({ page }) => {
  await page.goto("/embed/#run=abc");
  await expect(notice(page)).toHaveText("Embeds open presets and share links only.");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
});

test("the share dialog's snippet opens the same design", async ({ page, baseURL }) => {
  await page.goto(naive);
  await canvasReady(page);
  const name = await page.getByRole("heading", { level: 1 }).textContent();
  await page.getByRole("button", { name: "Share" }).click();
  const code = await page.getByLabel("Embed").inputValue();
  const src = code.match(/src="([^"]+)"/)?.[1];
  expect(src).toMatch(`${SITE_URL}/embed/#d=`);
  await page.goto("about:blank");
  await page.goto((src ?? "").replace(SITE_URL, baseURL ?? ""));
  await expect(page.getByRole("heading", { level: 1 })).toHaveText(name ?? "");
});

test("a damaged share link and an unknown preset show an error, not a blank player", async ({
  page,
}) => {
  for (const hash of ["#d=garbage", "#preset=no-such-preset"]) {
    await page.goto(`/embed/${hash}`);
    await expect(notice(page)).toBeVisible();
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  }
});

test("a missing fragment opens the default preset without an error", async ({ page }) => {
  await page.goto("/embed/");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
  await expect(notice(page)).toHaveCount(0);
});

const SIZES = [
  [200, 460],
  [320, 460],
  [320, 200],
  [1200, 460],
] as const;

for (const [w, h] of SIZES) {
  test(`the embed fits a ${w}x${h} frame without horizontal overflow`, async ({
    page,
    baseURL,
  }) => {
    await page.setViewportSize({ width: 1300, height: 700 });
    await page.setContent(
      `<iframe title="player" width="${w}" height="${h}" style="border:0" src="${baseURL}/embed/#preset=01-naive-rmw"></iframe>`,
    );
    const frame = page.frameLocator("iframe");
    await frame.getByRole("button", { name: "Run simulation" }).click();
    await expect(frame.getByTestId("stat-orders-value")).not.toHaveText("—", { timeout: 30_000 });
    await expect(frame.getByRole("button", { name: /^(Play|Pause)$/ })).toBeVisible();
    const [sw, cw] = await page
      .frames()[1]
      .evaluate(() => [document.documentElement.scrollWidth, document.documentElement.clientWidth]);
    expect(sw).toBeLessThanOrEqual(cw);
  });
}

test("the embed is keyboard operable and its page is noindex with a canonical", async ({
  page,
}) => {
  await page.goto("/embed/#preset=01-naive-rmw");
  await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /noindex/);
  await expect(page.locator('link[rel="canonical"]')).toHaveAttribute("href", /\/embed\/$/);
  await page.getByRole("button", { name: "Run simulation" }).click();
  await expect(page.getByTestId("stat-orders-value")).not.toHaveText("—", { timeout: 30_000 });
  const play = page.getByRole("button", { name: /^(Play|Pause)$/ });
  await play.focus();
  const before = await play.getAttribute("aria-label");
  await page.keyboard.press("Enter");
  await expect(play).not.toHaveAttribute("aria-label", before ?? "");
  await expect(page.getByRole("link", { name: /Open in Failcraft/ })).toHaveAttribute(
    "href",
    /\/sim\/flashsale\/#/,
  );
});

test("an oversized fragment shows an error, not a blank player", async ({ page }) => {
  await page.goto(`/embed/#d=${"A".repeat(200_000)}`);
  await expect(notice(page)).toBeVisible();
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
});

test("a share link from an older engine offers to re-run with the current one", async ({
  page,
}) => {
  await page.goto(naive);
  await canvasReady(page);
  await page.getByRole("button", { name: "Share" }).click();
  const code = await page.getByLabel("Embed").inputValue();
  const d = code.match(/#d=([^"]+)"/)?.[1] ?? "";
  const old = await page.evaluate(async (enc) => {
    const run = async (s: ReadableStream, t: GenericTransformStream) =>
      new Uint8Array(await new Response(s.pipeThrough(t as never)).arrayBuffer());
    const bin = atob(enc.replace(/-/g, "+").replace(/_/g, "/"));
    const raw = await run(
      new Response(Uint8Array.from(bin, (c) => c.charCodeAt(0))).body as ReadableStream,
      new DecompressionStream("deflate-raw"),
    );
    const p = JSON.parse(new TextDecoder().decode(raw));
    p.engine_version = "0.0.1-old";
    const packed = await run(
      new Response(new TextEncoder().encode(JSON.stringify(p))).body as ReadableStream,
      new CompressionStream("deflate-raw"),
    );
    return btoa(String.fromCharCode(...packed))
      .replace(/\+/g, "-")
      .replace(/\//g, "_")
      .replace(/=+$/, "");
  }, d);
  await page.goto("about:blank");
  await page.goto(`/embed/#d=${old}`);
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
  await expect(page.getByRole("button", { name: "Re-run with the current engine" })).toBeVisible({
    timeout: 30_000,
  });
});

test("the embed shows a link to the workspace when JavaScript is off", async ({ browser }) => {
  const ctx = await browser.newContext({ javaScriptEnabled: false });
  const page = await ctx.newPage();
  await page.goto("http://localhost:4173/embed/#preset=01-naive-rmw");
  await expect(page.getByText("Loading player…")).toBeHidden();
  const link = page.getByRole("link", { name: /Open in Failcraft/ });
  await expect(link).toBeVisible();
  await expect(link).toBeInViewport();
  await ctx.close();
});

test("the snippet pasted into a page on another origin loads and runs", async ({
  page,
  baseURL,
}) => {
  await page.goto(naive);
  await canvasReady(page);
  await page.getByRole("button", { name: "Share" }).click();
  const code = (await page.getByLabel("Embed").inputValue()).replace(SITE_URL, baseURL ?? "");
  const server = createServer((_, res) => {
    res.setHeader("content-type", "text/html");
    res.end(`<!doctype html><title>post</title><p>My post</p>${code}`);
  });
  await new Promise<void>((r) => server.listen(4180, "127.0.0.1", r));
  try {
    await page.goto("http://127.0.0.1:4180/");
    const frame = page.frameLocator("iframe");
    await expect(frame.getByRole("heading", { level: 1 })).toBeVisible();
    await frame.getByRole("button", { name: "Run simulation" }).click();
    await expect(frame.getByTestId("stat-orders-value")).not.toHaveText("—", { timeout: 30_000 });
  } finally {
    server.close();
  }
});
