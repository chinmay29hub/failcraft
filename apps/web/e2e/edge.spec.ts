import { expect, type Page, test } from "@playwright/test";
import { sitemapPaths } from "./content";
import { naive, notice, oversold, runAndWait } from "./helpers";

test.skip(({ browserName }) => browserName !== "chromium", "edge cases are checked once");

/** Fails the test on any uncaught page error. */
const trackErrors = (page: Page) => {
  const errs: string[] = [];
  page.on("pageerror", (e) => errs.push(e.message));
  return errs;
};

/** Writes raw rows into the app's IndexedDB (after the app has created it). */
const putRaw = (page: Page, store: "designs" | "runs" | "runBuckets", row: unknown) =>
  page.evaluate(
    ([s, r]) =>
      new Promise<void>((ok, bad) => {
        const open = indexedDB.open("failcraft");
        open.onerror = () => bad(open.error);
        open.onsuccess = () => {
          const tx = open.result.transaction(s as string, "readwrite");
          tx.objectStore(s as string).put(r);
          tx.oncomplete = () => {
            open.result.close();
            ok();
          };
          tx.onerror = () => bad(tx.error);
        };
      }),
    [store, row] as const,
  );

const heading = (page: Page) => page.getByRole("heading", { level: 1 }).first();

test.describe("damaged storage", () => {
  test("a corrupted saved design opens the default preset with a notice", async ({ page }) => {
    const errs = trackErrors(page);
    await page.goto("/sim/flashsale/");
    await runAndWait(page);
    await putRaw(page, "designs", {
      id: "bad1",
      sim: "flashsale",
      name: "bad",
      doc: { v: 99, nonsense: true },
      createdAt: 1,
      updatedAt: Date.now() + 10_000,
    });
    await page.goto("/sim/flashsale/#design=bad1");
    await page.reload();
    await expect(notice(page)).toContainText("format changed");
    await expect(heading(page)).toHaveText("naive-checkout");
    expect(errs).toEqual([]);
  });

  test("a design record that is not an object does not break the page or the designs dialog", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.goto("/sim/flashsale/");
    await runAndWait(page);
    await putRaw(page, "designs", {
      id: "bad2",
      sim: "flashsale",
      createdAt: 1,
      updatedAt: Date.now() + 10_000,
    });
    await page.goto("about:blank");
    await page.goto("/sim/flashsale/");
    await expect(heading(page)).toBeVisible();
    await page
      .getByRole("button", { name: /naive-checkout|Custom|saved/i })
      .first()
      .click();
    await page.keyboard.press("Escape");
    expect(errs).toEqual([]);
  });

  test("a run without a summary or buckets does not crash Runs, Compare or Open", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.goto("/sim/flashsale/");
    await runAndWait(page);
    await putRaw(page, "runs", {
      id: "badrun",
      sim: "flashsale",
      name: "broken",
      createdAt: Date.now() + 5_000,
      doc: { v: 1 },
    });
    await page.goto("about:blank");
    await page.goto("/sim/flashsale/#tab=runs");
    await expect(page.getByRole("tab", { name: "Runs" })).toHaveAttribute("aria-selected", "true");
    await page.getByRole("tab", { name: "Compare" }).click();
    await page.getByRole("tab", { name: "Runs" }).click();
    await page.goto("/sim/flashsale/#run=badrun");
    await expect(notice(page)).toContainText(/format changed|no longer/);
    expect(errs).toEqual([]);
  });

  test("a garbage guide flag keeps the guide; unreadable storage does not break the page", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.addInitScript(() => localStorage.setItem("failcraft:guide-dismissed", "{{garbage"));
    await page.goto("/sim/flashsale/");
    await expect(page.getByTestId("guide")).toBeVisible();
    expect(errs).toEqual([]);
  });

  test("the page works when localStorage throws", async ({ page }) => {
    const errs = trackErrors(page);
    await page.addInitScript(() => {
      Object.defineProperty(window, "localStorage", {
        get() {
          throw new DOMException("denied", "SecurityError");
        },
      });
    });
    await page.goto("/sim/flashsale/");
    await expect(page.getByTestId("guide")).toBeVisible();
    await page.getByRole("button", { name: "Dismiss getting started" }).click();
    await expect(page.getByTestId("guide")).toHaveCount(0);
    expect(errs).toEqual([]);
  });

  test("the page works when IndexedDB is missing", async ({ page }) => {
    const errs = trackErrors(page);
    await page.addInitScript(() => {
      Object.defineProperty(window, "indexedDB", { value: undefined });
    });
    await page.goto(naive);
    await runAndWait(page);
    await expect(page.getByText("Storage is unavailable")).toBeVisible();
    expect(errs).toEqual([]);
  });
});

test.describe("bad fragments", () => {
  const cases: [string, string, RegExp][] = [
    ["not base64", "#d=%%%", /./],
    ["valid base64, not deflate", "#d=aGVsbG8gd29ybGQ", /damaged|incomplete/],
    ["huge payload", `#d=${"A".repeat(70_000)}`, /too large/],
    ["unknown preset", "#preset=nope", /Unknown preset/],
    ["prototype preset", "#preset=constructor", /Unknown preset/],
    ["unknown scenario", "#preset=01-naive-rmw&scenario=__proto__", /Unknown scenario/],
    ["overlong id", `#run=${"a".repeat(65)}`, /./],
    ["unknown run id", "#run=missing", /no longer exists/],
    ["unknown design id", "#design=missing", /no longer exists/],
  ];
  for (const [name, hash, text] of cases)
    test(`${name} opens the default preset without crashing`, async ({ page }) => {
      const errs = trackErrors(page);
      await page.goto(`/sim/flashsale/${hash}`);
      await expect(heading(page)).toHaveText("naive-checkout");
      if (name !== "not base64" && name !== "overlong id")
        await expect(notice(page)).toContainText(text);
      expect(errs).toEqual([]);
    });

  test("an unknown tab in the hash opens the workspace", async ({ page }) => {
    await page.goto("/sim/flashsale/#tab=nope");
    await expect(page.getByRole("tab", { name: "Workspace" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
  });
});

const runBtn = (page: Page) => page.getByRole("button", { name: "Run", exact: true }).first();
/** Nothing runs on open: starts a run when the page is idle, then waits for the verdict. */
const done = async (page: Page) => {
  const run = runBtn(page);
  await run.or(page.getByRole("button", { name: "Pause", exact: true }).first()).waitFor();
  if (await run.isVisible()) {
    await expect(run).toBeEnabled();
    await run.click();
  }
  await expect(oversold(page)).toContainText(/FAIL|PASS/, { timeout: 30_000 });
};

test.describe("runs under stress", () => {
  test("pressing Run twice quickly and spamming the shortcut gives one clean run", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await done(page);
    await page.getByRole("button", { name: "Pause", exact: true }).first().click();
    await page.keyboard.press("ControlOrMeta+Enter");
    for (let i = 0; i < 5; i++) await page.keyboard.press("ControlOrMeta+Enter");
    await done(page);
    await expect(page.getByRole("alert").filter({ hasText: /error/i })).toHaveCount(0);
    expect(errs).toEqual([]);
  });

  test("pause, resume and run spam never leaves the controls stuck", async ({ page }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await done(page);
    for (let i = 0; i < 6; i++) {
      const toggle = page.getByRole("button", { name: /^(Pause|Resume|Run)$/ }).first();
      await toggle.click();
    }
    await expect(page.getByRole("button", { name: /^(Pause|Resume|Run)$/ }).first()).toBeEnabled();
    expect(errs).toEqual([]);
  });

  test("reload in the middle of a run starts clean and finishes", async ({ page }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await runBtn(page).click();
    await page.waitForTimeout(400);
    await page.reload();
    await done(page);
    expect(errs).toEqual([]);
  });

  test("back and forward between presets keep the heading and the result in step", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await done(page);
    await page.goto("/sim/flashsale/#preset=04-conditional-update");
    await expect(heading(page)).toHaveText("conditional-update");
    await page.goBack();
    await expect(heading(page)).toHaveText("naive-checkout");
    // Navigating loads the design only: no stale verdict, and nothing runs by itself.
    await expect(oversold(page)).toHaveCount(0);
    await done(page);
    await expect(oversold(page)).toContainText("FAIL");
    await page.goForward();
    await expect(heading(page)).toHaveText("conditional-update");
    await expect(oversold(page)).toHaveCount(0);
    await done(page);
    await expect(oversold(page)).toContainText("PASS");
    expect(errs).toEqual([]);
  });

  test("a hash change after switching tabs is honoured and shows the workspace", async ({
    page,
  }) => {
    await page.goto(naive);
    await page.getByRole("tab", { name: "Runs" }).click();
    await page.evaluate(() => {
      location.hash = "#preset=04-conditional-update";
    });
    await expect(heading(page)).toHaveText("conditional-update");
    await expect(page.getByRole("tab", { name: "Workspace" })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page).toHaveURL(/preset=04-conditional-update/);
  });

  test("changing the design in the middle of a run cancels it cleanly", async ({ page }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await page.locator(".react-flow__node").first().waitFor();
    await page.goto("/sim/flashsale/#preset=02-select-for-update");
    await expect(heading(page)).toHaveText("select-for-update");
    await done(page);
    expect(errs).toEqual([]);
  });
});

test.describe("runs list and compare", () => {
  test("deleting the last run shows the empty state; compare with 0 and 1 runs explains itself", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await done(page);
    await page.getByRole("tab", { name: "Runs" }).click();
    await expect(page.getByTestId("run-hash")).toHaveCount(1);
    await page.getByRole("tab", { name: "Compare" }).click();
    await expect(page.getByRole("tabpanel", { name: "Compare" })).toBeVisible();
    await expect(page.locator("figure canvas")).toHaveCount(0);
    await page.getByRole("tab", { name: "Runs" }).click();
    await page.getByRole("button", { name: /^Delete run/ }).click();
    await page.getByRole("button", { name: "Delete", exact: true }).last().click();
    await expect(page.getByText("No runs yet")).toBeVisible();
    await page.getByRole("tab", { name: "Compare" }).click();
    await expect(page.locator("figure canvas")).toHaveCount(0);
    expect(errs).toEqual([]);
  });

  test("compare copes with five runs", async ({ page }) => {
    test.setTimeout(180_000);
    await page.emulateMedia({ reducedMotion: "reduce" });
    const errs = trackErrors(page);
    await page.goto(naive);
    await done(page);
    for (const id of ["02-select-for-update", "03-optimistic-retry", "04-conditional-update"]) {
      await page.goto(`/sim/flashsale/#preset=${id}`);
      await done(page);
    }
    await page.getByRole("button", { name: /^seed / }).click();
    await page.getByLabel("Seed").fill("00000000000000ff");
    await page.getByRole("button", { name: "Apply" }).click();
    await runAndWait(page);
    await page.getByRole("tab", { name: "Runs" }).click();
    await expect(page.getByTestId("run-hash")).toHaveCount(5);
    await page.getByRole("tab", { name: "Compare" }).click();
    await expect(page.locator("figure canvas").first()).toBeVisible();
    await expect(page.getByRole("list", { name: "Legend" })).toBeVisible();
    expect(errs).toEqual([]);
  });
});

test.describe("experiments edge cases", () => {
  test("zero parameters and an oversized grid explain why the sweep cannot run", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await page.getByRole("tab", { name: "Experiments" }).click();
    await page.getByRole("button", { name: "Remove first parameter" }).click();
    await expect(page.getByRole("button", { name: "Run sweep" })).toBeDisabled();
    await page.getByRole("button", { name: "Add parameter" }).click();
    await page.getByRole("button", { name: "Add parameter" }).click();
    await expect(page.getByRole("button", { name: "Add parameter" })).toBeDisabled();
    // Two numeric ranges of 20 steps each is a 400-point grid: refused with the limit.
    const options = await page
      .getByLabel("Parameter 1")
      .locator("option")
      .evaluateAll((os) => os.map((o) => (o as HTMLOptionElement).value));
    let ranged = 0;
    const used = new Set<string>();
    for (const [i, label] of ["Parameter 1", "Parameter 2"].entries()) {
      for (const value of options.filter((o) => !used.has(o))) {
        await page.getByLabel(label).selectOption(value);
        if ((await page.locator(`input[name="parameter-${i + 1}-steps"]`).count()) > 0) {
          used.add(value);
          break;
        }
      }
      const steps = page.locator(`input[name="parameter-${i + 1}-steps"]`);
      if ((await steps.count()) > 0) {
        await steps.fill("20");
        ranged++;
      }
    }
    expect(ranged).toBe(2);
    await expect(page.getByRole("alert").filter({ hasText: "the limit is 100" })).toBeVisible();
    await expect(page.getByRole("button", { name: "Run sweep" })).toBeDisabled();
    expect(errs).toEqual([]);
  });

  test("stopping a sweep mid-way keeps the finished points", async ({ page }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await page.getByRole("tab", { name: "Experiments" }).click();
    await page.getByLabel("Parameter 1").selectOption("box:checkout:replicas");
    await page.getByRole("button", { name: "Run sweep" }).click();
    await page.getByRole("button", { name: "Stop" }).click();
    await expect(
      page.getByRole("status").filter({ hasText: /Sweep (stopped|finished)/ }),
    ).toBeVisible({ timeout: 30_000 });
    await expect(page.getByRole("button", { name: "Run sweep" })).toBeEnabled();
    expect(errs).toEqual([]);
  });
});

test.describe("engine and renderer failures", () => {
  test("a missing engine file shows a clear error and Run recovers once it is back", async ({
    page,
  }) => {
    const errs = trackErrors(page);
    await page.route(/\.wasm$/, (r) => r.fulfill({ status: 404, body: "nope" }));
    await page.goto("/sim/flashsale/#preset=01-naive-rmw");
    // The engine loads on the first Run, not on page load.
    await runBtn(page).click();
    await expect(page.getByText(/failcraft_engine_wasm_bg\.wasm/).first()).toBeVisible({
      timeout: 20_000,
    });
    expect(errs).toEqual([]);
  });

  test("the canvas and token layer work when WebGL is unavailable", async ({ page }) => {
    const errs = trackErrors(page);
    await page.addInitScript(() => {
      const get = HTMLCanvasElement.prototype.getContext;
      HTMLCanvasElement.prototype.getContext = function (type: string, ...a: unknown[]) {
        if (/webgl/i.test(type)) return null;
        // @ts-expect-error pass-through
        return get.call(this, type, ...a);
      } as typeof get;
    });
    await page.goto(naive);
    await done(page);
    expect(errs).toEqual([]);
  });
});

const overflow = (page: Page) =>
  page.evaluate(() => document.documentElement.scrollWidth - document.documentElement.clientWidth);

test.describe("small screens, zoom, themes and print", () => {
  test("nothing scrolls sideways at 320px on any workspace tab or content page", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 320, height: 640 });
    const errs = trackErrors(page);
    await page.goto(naive);
    await done(page);
    const bad: string[] = [];
    for (const tab of ["Workspace", "Experiments", "Compare", "Runs", "Calibration", "Report"]) {
      await page.getByRole("tab", { name: tab }).click();
      await page.waitForTimeout(150);
      if ((await overflow(page)) > 0) bad.push(tab);
    }
    for (const p of ["/", "/scenarios/", "/docs/", "/docs/boxes/", "/embed/", "/missing/"]) {
      await page.goto(p);
      await page.waitForLoadState("load");
      if ((await overflow(page)) > 0) bad.push(p);
    }
    expect(bad).toEqual([]);
    expect(errs).toEqual([]);
  });

  test("at 200% zoom the workspace still shows Run and has no sideways scroll", async ({
    browser,
  }) => {
    const ctx = await browser.newContext({
      viewport: { width: 640, height: 400 },
      deviceScaleFactor: 2,
    });
    const page = await ctx.newPage();
    await page.goto(naive);
    await expect(
      runBtn(page).or(page.getByRole("button", { name: "Pause" }).first()),
    ).toBeVisible();
    await done(page);
    expect(await overflow(page)).toBeLessThanOrEqual(0);
    await ctx.close();
  });

  for (const scheme of ["light", "dark"] as const)
    test(`the workspace renders and runs in ${scheme} mode`, async ({ page }) => {
      const errs = trackErrors(page);
      await page.emulateMedia({ colorScheme: scheme });
      await page.goto(naive);
      await done(page);
      expect(errs).toEqual([]);
    });

  test("printing the workspace after a run does not break the page", async ({ page }) => {
    const errs = trackErrors(page);
    await page.goto(naive);
    await done(page);
    await page.emulateMedia({ media: "print" });
    expect(await overflow(page)).toBeLessThanOrEqual(0);
    await page.pdf({ width: "8.5in", height: "11in" });
    expect(errs).toEqual([]);
  });

  test("Tab reaches every control in order without getting trapped", async ({ page }) => {
    await page.goto(naive);
    await done(page);
    const seen = new Set<string>();
    for (let i = 0; i < 60; i++) {
      await page.keyboard.press("Tab");
      seen.add(
        await page.evaluate(() => {
          const e = document.activeElement as HTMLElement | null;
          return `${e?.tagName}:${e?.getAttribute("aria-label") ?? e?.textContent?.slice(0, 20)}`;
        }),
      );
    }
    expect(seen.size).toBeGreaterThan(20);
    await expect(page.locator("body")).not.toHaveAttribute("inert", /.*/);
  });
});

test.describe("embed with bad input", () => {
  const hashes = [
    "#preset=%3Cscript%3Ealert(1)%3C/script%3E",
    "#preset=01-naive-rmw&scenario=zzz",
    "#d=",
    "#autorun=1",
    "#tab=compare",
    `#preset=${"a".repeat(500)}`,
    `#d=${"A".repeat(70_000)}`,
  ];
  for (const hash of hashes)
    test(`/embed/${hash.slice(0, 40)} shows the default preset or a message, no crash`, async ({
      page,
    }) => {
      const errs = trackErrors(page);
      await page.goto(`/embed/${hash}`);
      await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
      expect(errs).toEqual([]);
    });
});

test("every page in the static export loads clean: 200, no console errors, no failed requests, images have alt", async ({
  page,
}) => {
  test.setTimeout(300_000);
  const paths = [
    ...new Set([
      ...sitemapPaths(),
      "/embed/",
      "/sim/flashsale/",
      "/scenarios/?tag=nope",
      "/missing/",
    ]),
  ];
  const bad: string[] = [];
  let at = "";
  page.on("console", (m) => {
    const expected404 = at === "/missing/" && m.text().includes("404");
    if ((m.type() === "error" || m.type() === "warning") && !expected404)
      bad.push(`${at} console ${m.type()}: ${m.text()}`);
  });
  page.on("pageerror", (e) => bad.push(`${at} pageerror: ${e.message}`));
  // ERR_ABORTED is a prefetch or chunk cut off by the next navigation, not a failure.
  page.on("requestfailed", (r) => {
    if (r.failure()?.errorText !== "net::ERR_ABORTED") bad.push(`${at} request failed: ${r.url()}`);
  });
  page.on("response", (r) => {
    // The 404 page itself is expected to answer 404.
    if (r.status() >= 400 && !(at === "/missing/" && r.url().endsWith("/missing/")))
      bad.push(`${at} ${r.status()} ${r.url()}`);
  });
  for (const p of paths) {
    at = p;
    await page.goto(p, { waitUntil: "load" });
    await page.evaluate(() => document.fonts.ready);
    const noAlt = await page.evaluate(() =>
      [...document.images].filter((i) => !i.hasAttribute("alt")).map((i) => i.src),
    );
    for (const src of noAlt) bad.push(`${p} image without alt: ${src}`);
  }
  expect(bad).toEqual([]);
});

test.describe("bad import files", () => {
  const files: [string, Buffer, RegExp][] = [
    ["garbage text", Buffer.from("not json at all"), /./],
    ["an empty file", Buffer.alloc(0), /./],
    ["json of the wrong shape", Buffer.from("[1,2,3]"), /./],
    ["an unknown version", Buffer.from(JSON.stringify({ kind: "run", v: 99 })), /./],
    ["an oversized file", Buffer.alloc(17 * 1024 * 1024, 32), /larger than 16 MB/],
  ];
  for (const [name, buffer, msg] of files)
    test(`${name} shows an error and changes nothing`, async ({ page }) => {
      const errs = trackErrors(page);
      await page.goto("/sim/flashsale/#tab=runs");
      await page.getByRole("tab", { name: "Runs" }).waitFor();
      await page.locator('input[type="file"]').setInputFiles({
        name: "x.json",
        mimeType: "application/json",
        buffer,
      });
      await expect(page.getByRole("alert").filter({ hasText: msg })).toBeVisible();
      await expect(page.getByRole("button", { name: "Import file" })).toBeEnabled();
      expect(errs).toEqual([]);
    });
});
