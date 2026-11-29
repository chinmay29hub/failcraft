import { expect, test } from "@playwright/test";

test.skip(({ browserName }) => browserName !== "chromium", "static HTML is crawled once");

test("every internal link resolves and the sitemap lists exactly the linked pages", async ({
  request,
  baseURL,
}) => {
  const origin = new URL(baseURL as string).origin;
  const isFile = (p: string) => /\.[a-z0-9]+$/i.test(p);
  const seen = new Set<string>();
  const queue = ["/"];
  const problems: string[] = [];
  const images = new Set<string>();
  while (queue.length) {
    const path = queue.shift() as string;
    if (seen.has(path)) continue;
    seen.add(path);
    const res = await request.get(path, { maxRedirects: 0 });
    if (res.status() !== 200) {
      problems.push(`${path} -> ${res.status()}`);
      continue;
    }
    const html = await res.text();
    for (const [, raw] of html.matchAll(/<a\b[^>]*?\shref="([^"]+)"/g)) {
      const url = new URL(raw.replaceAll("&amp;", "&"), origin + path);
      if (url.origin !== origin) {
        if (!["https:", "mailto:"].includes(url.protocol))
          problems.push(`${path}: unsafe link ${raw}`);
        continue;
      }
      if (!url.pathname.endsWith("/") && !isFile(url.pathname))
        problems.push(`${path}: ${raw} lacks a trailing slash`);
      queue.push(url.pathname);
    }
    for (const [, src] of html.matchAll(/<meta property="og:image" content="([^"]+)"/g))
      images.add(new URL(src).pathname);
  }
  for (const img of images) {
    const r = await request.get(img);
    if (r.status() !== 200 || !r.headers()["content-type"]?.startsWith("image/png"))
      problems.push(`og:image ${img}`);
  }
  const sitemap = await (await request.get("/sitemap.xml")).text();
  const listed = [...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)]
    .map(([, u]) => new URL(u).pathname)
    .sort();
  expect(problems).toEqual([]);
  expect([...seen].filter((p) => !isFile(p)).sort()).toEqual(listed);
});
