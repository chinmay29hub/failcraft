# Failcraft P10: Experiments, reports, embeds — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Replace the Experiments and Report stub tabs of `/sim/flashsale/` with a parameter sweep that runs points in parallel engine workers, charts them and exports CSV, and a run report that downloads as Markdown and prints to PDF; and ship `/embed/`, a minimal player that a blog or README can load in an iframe.

**Architecture:**

- Everything stays in the browser and in the static export. Sweeps reuse the P1 engine client: a pool of `createEngineClient(new Worker(…))` instances, one point per worker at a time, sized from `navigator.hardwareConcurrency`. Every point's request is the workspace request with one or two fields set, and the seed unchanged, so a point equals the workspace run of the same values, hash for hash.
- FlashSale knowledge stays in `@failcraft/sim-flashsale-ui` (React-free): which fields can be swept (`sweep.ts`, walked from the generated schema and P3a's hint labels), the per-point metrics, and the report model (`report.ts`). `apps/web` holds the generic parts: grid, worker pool, CSV, store, Markdown, charts and the React views.
- Charts are small hand-written SVG components (single series, one y axis each) with round ticks from `d3-array`. SVG prints sharply, renders in jsdom tests, and serves both the Experiments tab and the printed report.
- The report is one model rendered two ways: Markdown (`reportMarkdown`, diagram as a Mermaid block) and the on-screen/print view (diagram as SVG). Print styles swap the dark tokens for light ones under `@media print`.
- `/embed/` is a static page that reuses the workspace store, run controller and stat cards. A `:has(#embed-root)` rule hides the site chrome (no route-group restructure).

**Tech Stack:**

| Area | Tools |
|---|---|
| Existing (P1, P3a, P4) | Next.js 16 static export · React 19 · Tailwind CSS 4 · Radix via `radix-ui` · zustand 5 · Vitest 5 (jsdom, `apps/web/vitest.config.mts`) · Playwright 1.65 · `@axe-core/playwright` 4 · `@failcraft/engine-client` · `@failcraft/schema-ts` · `@failcraft/sim-flashsale-ui` · `@cfworker/json-schema` |
| Added | `d3-array` 3 (ISC; `ticks`, `nice`) and dev `@types/d3-array` 3 |

Pick the latest release within each listed major. Check API details with `PATH=/opt/homebrew/bin:$PATH npx ctx7@latest library d3-array "nice ticks"` then `… docs <id> "<question>"` before use.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md): §4 goal 9 and the labels-of-origin anti-goal, §5, §6.2 steps 6–7, §6.4 (Tabs, Embed), §8.4 (determinism, no SharedArrayBuffer, bundle), §8.6 (Charts, Reports, Embeds, Experiments, Accessibility), §10. Roadmap row P10: [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md). Conventions: [P3a plan](2026-11-29-failcraft-p3a-workspace.md) and its ledger `.superpowers/sdd/2026-11-29-failcraft-p3a-workspace/progress.md` (rulings P3a-2…11 bind here). Look: [`DESIGN.md`](../../../DESIGN.md), [`docs/mockups/workspace-v2.html`](../../mockups/workspace-v2.html).

## Scope

**In:** the Experiments tab (one or two parameters, ranges, parallel workers, small-multiple charts, results table, CSV, "open this point in the workspace"); the Report tab (Markdown download, print-to-PDF styles; scenario, diagram, metrics, charts, checks, causal events, sources, reproduce link); `/embed/` (play/pause, four key metrics, checks line, reduced motion, "Open in Failcraft") and an iframe snippet in the Share dialog.

**Out (and why):** saving experiments (session only, kept across tab switches; add IndexedDB when someone asks); real-mode "repeat N" (spec §8.6 puts it in real mode: P6b/P7); sweeping distributions or fields inside a union variant (see D7); a `/docs` page on embeds (P11 docs polish); security headers (P11, but see the embed note under Global Constraints).

## Execution gate

P10 starts when **P3b is complete** (its tasks and final review): P3b edits `components/workspace/workspace.tsx` (Compare tab), `share-dialog.tsx` (file export), `app/globals.css`, `DESIGN.md` and the e2e lists that P10 also edits. Before Task 1, the reconciler re-reads those files and fixes any name in this plan that P3b changed. If P3b landed its own chart helpers, keep this plan's SVG kit (print, jsdom) and record the overlap as a ruling instead of merging them.

## Contracts (read from the landed code on 2026-11-30)

- `@failcraft/engine-client`: `createEngineClient(worker: WorkerLike): EngineClient`; `EngineClient { info(); run(req, onUpdates): RunHandle; dispose(); readonly crashed }`; `RunHandle { done: Promise<RunSummary>; cancel() }` (`cancel()` rejects `done` with `"run cancelled"`); a dead worker rejects with a message starting `engine crashed: `; each client owns one worker.
- `apps/web/lib/engine.ts`: `getEngineClient()` (lazy singleton, recreated after a crash; throws `"engine client is only available in the browser"` without `Worker`); worker URL `/engine/${ENGINE_VERSION}/worker.js`, `{ type: "module" }`.
- `apps/web/lib/workspace/`:
  - `doc.ts`: `WorkspaceDoc { v: 1; name; preset?; request: RunRequest; layout }`, `toRunRequest`, `canonical`, `sameInputs`, `parseDoc` (requires `engine === "exact"` until P5 widens it).
  - `store.ts`: `createWorkspaceStore(doc)`, `WorkspaceState` with `doc`, `run: RunState { status; request?; runId?; buckets; summary?; parsed }`, `playback { t_ns; playing; speed }`, actions `loadDoc`, `loadRun`, `play`, `pause`, `seek`, `setNotice`, `setRequestField`; `isStale(s)`.
  - `run-controller.ts`: `createRunController(store, { client, schedule?, reducedMotion?, onDone? })` → `{ run(); cancel(); checkEngine(): Promise<EngineStatus> }`; `EngineStatus = { ok: true; version } | { ok: false; reason } | { ok: "pending" }`. It plays on start unless reduced motion, and jumps to the end on done when reduced.
  - `playback.ts`: `usePlaybackClock(store)`, `frontierNs(buckets)`.
  - `load.ts`: `docFromPreset`, `defaultDoc`, `params(doc)`, `withLayout(doc)`, `loadFromFragment(state, deps?)`, `LoadDeps`.
  - `fragment.ts`: `parseFragment(hash)`, `fragmentFor(state)`, `FragmentState`.
  - `share.ts`: `encodeShare`, `decodeShare`, `shareUrl(base, encoded)`, `MAX_SHARE_URL = 8192`.
- `components/workspace/`: `workspace.tsx` (`TABS`, `TabId`, `WorkspaceTabsContext`, `useWorkspaceTabs`, `Workspace({ controller? })`; Radix `TabsContent` unmounts inactive panels), `workspace-provider.tsx` (`WorkspaceProvider`, `useWorkspace`, `useWorkspaceStore`), `results/stat-cards.tsx` (`StatCards()`), `share-dialog.tsx`, `stub-tab.tsx`.
- `@failcraft/sim-flashsale-ui`: `SIM_ID`, `PRESETS`, `presetRequest`, `DEFAULT_SEED`, `RUN_OPTIONS`, `PARAMS_SCHEMA`, `resolve`, `boxBranch`, `validateParams`, `BOX_HINTS`, `SCENARIO_HINTS` (`FieldHint { label; options?; variantDefaults?; hidden? }`, keyed by dotted path relative to the box or the scenario, e.g. `"retry.max_attempts"`, `"skus.0.stock"`), `CATALOGUE`, `ROLE_LABEL`, `metricId`, `selectStats`, `bucketAt`, `nodeLines`, `Stat`, `StatId`, `CHECK_ORDER`, `CHECK_LABEL`, `CHECK_WHY`, `checkValue`, `witnessGroups`, `eventRows`, `EventRow`, `parseSummary`, `fmtCount`, `fmtDuration`, `fmtSeconds`, `autoLayout`.
- Preset `01-naive-rmw` boxes: `buyers`, `lb` (round_robin), `checkout` (replicas 2, threads 8, pool 10, retry exponential ×3), `pg` (read_committed, naive_rmw), `pay` (fail_prob 0.02). Requests run 10 s with `bucket_ms: 100`.
- Content (P4): `allStories` (`slug, title, presets, sources[{title,url,kind}]`) and `allBoxes` (`kind, title, sources[{title,url}]`, `url` may be a repo path) from `apps/web/lib/source.ts`; `repoFileUrl(path)`, `SITE_URL = "https://failcraft.vercel.app"`, `WORKSPACE_PATH = "/sim/flashsale/"` in `lib/site.ts`.
- Root layout (P4): skip link, `<TopBar />` (`<header>`), `<main id="main">`, `<SiteFooter />` (`<footer>`), every page. `app/lab/layout.tsx` shows the noindex pattern.
- e2e (P3a/P4): `e2e/helpers.ts` (`naive`, `runAndWait`, `oversold`, `notice`, `canvasReady`); `budget.spec.ts`, `a11y.spec.ts`, `seo.spec.ts`, `crawl.spec.ts` (sitemap must equal the linked pages).

## Decisions (each with its cost if wrong)

- **D1 Charts:** hand-written SVG + `d3-array` ticks, not uPlot (canvas) or visx. Spec §8.6 lists "visx/D3 for custom charts"; SVG prints and tests in jsdom. Cost if wrong: swap three small components.
- **D2 One series per chart.** Each chosen metric gets its own chart (small multiples); the dataviz rule "one axis" forbids a second y scale. Single-series charts need no legend; the title names the series. Cost if wrong: add a legend and series tokens (the validated order is recorded in `DESIGN.md`).
- **D3 Diagram in Markdown is Mermaid** (GitHub renders it; GitHub strips inline SVG and `data:` images); the screen/print report draws the same graph as SVG. Cost if wrong: one extra "Download SVG" button.
- **D4 Embed state** comes from the fragment, like the workspace (`#preset=…&scenario=…` or `#d=…`), and also from the query (`/embed/?preset=…`, the spec's literal form) through the same parser. The snippet uses the fragment, so the design never reaches a server (§8.5). Chrome is hidden with `body:has(#embed-root) [data-site-chrome] { display: none }`. Cost if wrong: a route group with its own root layout.
- **D5 Snippet origin is `SITE_URL`**, even from the CLI's local UI: an embed in a blog must point at the live site. Cost if wrong: one constant.
- **D6 Experiments live in a store created by `Workspace`,** not in IndexedDB: a sweep keeps running and its results stay while the user switches tabs; a reload clears them. Cost if wrong: one Dexie table.
- **D7 Sweepable fields:** integer, number, boolean and string-enum leaves of each box and of the scenario, plus tagged unions as a whole (their variant written with the hint's `variantDefaults`). Not sweepable: `Dist` fields, fields inside a union variant (`strategy.max_retries`, `retry.backoff.base_ms`), SKUs after the first, `duration_ms`, the seed. Cost if wrong: extend the walker.
- **D8 Every point keeps the base seed** (common random numbers, §8.4) and the base engine (`exact` today; P5's flow engine works unchanged once `parseDoc` accepts it). A value equal to the current one leaves the request byte-identical. Cost if wrong: none; this is what makes points comparable.
- **D9 Report sources are computed at build time** in `app/sim/flashsale/page.tsx` from the story and box collections and passed down as a prop (RSC payload, not JS bundle). Cost if wrong: a JSON import.
- **D10 The Experiments heading and the report title are `h1`:** only the active tab panel is mounted, so each tab still has exactly one `h1` (P4's a11y bar). Cost if wrong: two heading levels.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Every task's last step is: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Cloud and Kubernetes:** never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d`, `minikube` or `kubectx`, and never read or change `~/.kube/`, `KUBECONFIG` or `~/.config/gcloud/` (the owner's company contexts). P10 needs no Kubernetes. If any future change to this plan needs a cluster, it must use an isolated kind cluster whose `KUBECONFIG` file lives under the repo's `tmp/` (never `~/.kube`), and stop for the owner first.
- **Commands:**
  - Run from the repo root and prefix every JS command (pnpm, node, npx, and `make` targets that run JS) with `PATH=/opt/homebrew/bin:$PATH` (Node 26, pnpm 11).
  - Scoped gates until Task 9: `PATH=/opt/homebrew/bin:$PATH pnpm --filter <package> typecheck`, `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <your files>` then `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check <your paths>`, focused `… pnpm --filter <package> exec vitest run <files>`, and web e2e as `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e <spec names>`. Only Task 9 runs `make ci`, in an exclusive window (below).
  - e2e uses the engine assets already in `apps/web/public/engine/<version>/` (gitignored, written by `make engine-assets`). If they are missing, report it; do not run `make engine-assets` while a Rust-lane task is in flight.
  - Biome enforces 100 columns; the code here is not pre-formatted.
  - An RTK hook can condense `pnpm` output. If a result is empty, garbled or contradicts the exit code, re-run it as `rtk bypass <cmd>`.
  - Change `pnpm-lock.yaml` only through `pnpm add` (Task 1 only), and never run two pnpm commands at once. On `ERR_PNPM_IGNORED_BUILDS`, add the package to `allowBuilds` in `pnpm-workspace.yaml` as `false` (keep `esbuild: false`) and report it.
- **Static site:** Next.js `output: "export"`, `trailingSlash: true`. No server actions, ISR, middleware, request-time handlers or `useSearchParams` (read `location` in effects). No SharedArrayBuffer, so no COOP/COEP headers (they would break embeds, §8.4).
- **Embeds must stay frameable:** nothing in P10 sets `X-Frame-Options` or `frame-ancestors`. P11's security headers must exempt `/embed/` (note this in `DESIGN.md`, Task 9).
- **Bundle:** "Initial JS ≤ 300 KB gzipped" (§8.4), gated by P4's `e2e/budget.spec.ts`. The Experiments and Report tabs load through `next/dynamic` (like the canvas); `/embed/` joins the budget list in Task 9.
- **Determinism:** "the same design, scenario, seed and engine version must give identical results" (§5). A point's request is `applyField` over `structuredClone(base)` and nothing else; the seed, options and engine never change; results are stored by point index, so worker count and completion order cannot change them. P10 changes no Rust, no engine input format and no golden. If any file under `testdata/` or `schema/generated/` changes, stop and report: P10 has no documented reason to change a golden.
- **Labels of origin:** "Every number must show where it came from: exact (modelled), estimated (flow) or measured (real)" (§4). Sweep captions, the report and the embed say "Exact (modelled)" (or "Estimated (flow)" for a flow request).
- **Charts (dataviz skill, followed):** form by job — numeric parameter → line with point markers; enum or boolean parameter → columns; two parameters → heatmap; run time series → line. One y axis per chart. Single series uses `--series-1`; heatmaps use the 7-step blue sequential ramp `--seq-1…7` (low → high). Thin marks: 2px lines, ≥ 8px markers, 4px rounded bar ends on the baseline, 2px surface gaps between bars and between heatmap cells; recessive grid (`--gray-300`) and axes; numbers in Geist Mono `tabular-nums`; text in text tokens, never the series colour. Hover tooltip on every mark (crosshair band on lines, per bar, per cell); a table view sits under every chart group. No status colours in charts: a failed point is a gap or "—".
- **Validated palette (dataviz `scripts/validate_palette.js`, run 2026-11-30):** dark `--series-1: #338ced` on `#0a0a0a` passes; print `--series-1: #257de0` on white passes. Ramp (low → high) dark: `#0e3d7e #1757ac #2370cd #338ced #6aabf1 #9dc8f7 #cce3fd`; print: the same seven reversed. For a future multi-series chart the order `#338ced,#e76624,#00a888,#9887ef,#e24d8b` passes every dark check (worst adjacent CVD ΔE 12.8).
- **Look:** mockup v2 and `DESIGN.md`: dark only on screen; accent `#22d3ee` only for action, selection and live; red, green and amber only for fail, pass and warn, always with text or an icon; base text 14/20; buttons 40px (sm 32px); cards 12px radius; borders as `box-shadow: 0 0 0 1px`; text ≥ 12px; only token colour utilities exist.
- **Accessibility:** keyboard-operable, visible focus, status as text (not colour alone), reduced motion (§8.6). Each chart is `role="img"` named by its title; the results table is the keyboard and screen-reader view. Progress is not announced per point; completion is (`role="status"`).
- **Security (§10):** CSV cells that start with `=`, `+`, `-`, `@`, tab or CR and are not numbers get a leading `'`; Markdown escapes user text (`\`, `` ` ``, `*`, `_`, `[`, `]`, `|`, `#`, `<`, `>`, `&`, newlines); the iframe snippet escapes attribute text; reproduce links are built from `origin + pathname`, so the CLI's `?token=` never leaks into a report.
- **Copy:** sentence case; `en-US` grouping; U+2212 for negatives; times as seconds with 3 decimals; reuse `fmtCount`, `fmtDuration`, `fmtSeconds`.
- **Browsers:** latest two versions of Chrome, Edge, Firefox and Safari (`:has()` is in all of them); Playwright runs Chromium, Firefox and WebKit.
- **Concurrency (one shared working tree):**
  - P10 owns `apps/web/lib/{experiments,report,charts}/`, `apps/web/components/{charts,embed}/`, `apps/web/components/workspace/{experiments,report}/`, `apps/web/app/embed/`, and `sims/flashsale/ui/src/{sweep,report}.ts` with their tests.
  - Shared files, edited minimally after a fresh re-read, never rewritten: `apps/web/components/workspace/workspace.tsx`, `share-dialog.tsx`, `results/stat-cards.tsx`, `app/globals.css`, `app/layout.tsx`, `components/top-bar.tsx`, `components/site-footer.tsx`, `app/sim/flashsale/page.tsx`, `lib/engine.ts`, `sims/flashsale/ui/src/index.ts`, `apps/web/package.json`, `pnpm-lock.yaml`, `DESIGN.md`, the P4/P3a e2e lists.
  - No P2b/P2c/P2d/P5 task that edits `sims/flashsale/ui/` runs beside Tasks 2 or 3. New box kinds from those phases need no P10 change: `sweepFields` walks the schema and the report reuses `nodeLines`.
  - Builds and e2e share `apps/web/.next` and `apps/web/out`: no two tasks build or run e2e at once. `make ci` (Task 9) runs only while no other task in any lane is in flight.

## Review Focus

1. **Editing, stopping or leaving during a sweep.** The design changes after Run sweep, Stop is pressed mid-sweep, or the user switches tabs: results stay tied to the base request and are marked stale once the doc differs; finished points are kept; every worker is terminated; switching tabs neither stops nor restarts the sweep. Tests: Task 4 (`cancel stops new points…`, `every client is disposed…`), Task 5 (`cancel keeps finished points…`, `results are marked stale…`, `a running sweep survives a tab switch`).
2. **Points the engine rejects or that crash a worker** (a value rule such as `buyers.retry.max_attempts` above 10, `replicas × pool_size` above 100000, or a worker out of memory): that point shows the engine's message, the others finish, a crashed worker is replaced, there is no unhandled rejection. Tests: Task 4 (`an engine error fails only its point`, `a crashed worker fails only its point and is replaced`).
3. **Hostile text in exports:** a design name with `|`, a newline, `<script>`, backticks or `"`; an engine message starting with `=`; the CLI URL with `?token=`. Markdown, CSV and the iframe snippet stay well-formed and inert; no token appears. Tests: Task 4 (`toCsv neutralises spreadsheet formulas`), Task 6 (`tables escape pipes, newlines and HTML`, `reproduceBase drops the query and fragment`), Task 8 (`embedSnippet escapes the title and uses the live site`).
4. **Determinism of points:** the point whose values equal the current design reproduces the workspace run's `result_hash`; results are identical for 1 and 4 workers; picking the current union variant leaves its fields untouched. Tests: Task 2 (`applyField with the current value returns a request equal to the base`), Task 4 (`results do not depend on the worker count`), Task 5 e2e (`a replicas sweep … matches the workspace hash`).
5. **Embed links it cannot honour:** `#run=` / `#design=` (IndexedDB ids that do not exist inside a third-party iframe), a damaged `#d=`, an unknown preset, an engine without FlashSale: one message, the default preset, no crash, no storage access. Tests: Task 8 (`embedLoad refuses saved-run and saved-design ids`, `embedLoad opens the default preset for an empty fragment without touching storage`, `player shows the engine error`, e2e `unsupported embed fragments…`).

A sixth case: the Report tab with no run, a running run, a stale run or an unreadable summary shows a prompt or describes the run's own request, never the edited doc. Tests: Task 7.

---

## File structure

```
sims/flashsale/ui/
  src/sweep.ts            # SweepField, sweepFields(), applyField(), SWEEP_METRICS, pointMetrics(), fmtMetric(), fmtAxisValue()   (Task 2)
  src/report.ts           # ReportModel, buildReport()                                                                      (Task 3)
  src/index.ts            # + export * from "./sweep", "./report"
  test/sweep.test.ts  test/report.test.ts
apps/web/
  package.json            # + d3-array, @types/d3-array (Task 1)
  app/globals.css         # chart tokens (Task 1); @media print tokens and chrome (Task 7); embed chrome rule (Task 8)
  app/layout.tsx  components/top-bar.tsx  components/site-footer.tsx   # data-site-chrome on skip link, header, footer (Task 7)
  app/sim/flashsale/page.tsx                  # passes report sources (Task 7)
  app/embed/page.tsx                          # /embed/ (Task 8)
  lib/charts/scale.ts                         # linear(), niceDomain(), yTicks(), seqStep()       (Task 1)
  components/charts/frame.tsx  line-chart.tsx  bar-chart.tsx  heatmap.tsx                        (Task 1)
  lib/engine.ts                               # + newEngineClient() (Task 4)
  lib/download.ts                             # downloadText(), slug() (Task 4)
  lib/experiments/sweep.ts  pool.ts  store.ts # grid, CSV, worker pool, experiment store (Tasks 4–5)
  components/workspace/experiments/experiments-tab.tsx  axis-editor.tsx  sweep-results.tsx       (Task 5)
  lib/report/markdown.ts  sources.ts          # reportMarkdown(), reproduceBase(), toReportSources(), reportSources() (Task 6)
  components/workspace/report/report-tab.tsx  report-view.tsx  design-diagram.tsx               (Task 7)
  components/workspace/workspace.tsx          # tabs wired (Tasks 5, 7), `sources` prop (Task 7)
  components/workspace/results/stat-cards.tsx # + ids, className props (Task 8)
  lib/workspace/embed.ts                      # embedState(), embedLoad(), embedHref(), embedSnippet() (Task 8)
  components/embed/embed-player.tsx  components/workspace/embed-snippet.tsx  components/workspace/share-dialog.tsx (Task 8)
  test/*.test.ts(x)  e2e/experiments.spec.ts  e2e/report.spec.ts  e2e/embed.spec.ts
  e2e/budget.spec.ts  e2e/a11y.spec.ts  e2e/seo.spec.ts       # P4 lists extended (Task 9)
DESIGN.md                                     # Charts (Task 1); Experiments, Report, Embed, print (Task 9)
```

## Parallel groups

One working tree: "parallel" means disjoint files, no interface dependency, no shared `pnpm` install, and neither task's commands build or e2e what the other edits.

| Group | Tasks | Why it is safe / why it waits |
|---|---|---|
| **G1** (after the P3b gate) | **1 ∥ 2** | `apps/web` charts + tokens vs `sims/flashsale/ui/src/sweep.ts`. Task 1 runs the only `pnpm add`; Task 2 installs nothing. Task 2 adds its `index.ts` export only together with a compiling `sweep.ts`; if Task 1's `apps/web` typecheck fails inside `sims/flashsale/ui`, re-run it after Task 2 reports. |
| **G2** (after G1) | **3 ∥ 4** | `sims/…/report.ts` vs `apps/web/lib/{experiments,download}`, `lib/engine.ts`. Task 4 consumes Task 2. Same `index.ts` rule for Task 3. Neither builds. Task 3 waits for Task 2 (shared `index.ts`, same package suite). |
| **G3** (after G2) | **5 ∥ 6** | Task 5 edits `workspace.tsx` and builds + runs e2e; Task 6 writes `lib/report/` and runs only Vitest (never builds). Task 5 needs Tasks 1 and 4; Task 6 needs Task 3. |
| **G4** | **7 → 8 → 9** | Strictly in order: all three edit `globals.css`; 7 and 8 edit `workspace.tsx`/`share-dialog.tsx` and build; 9 runs `make ci` alone. Task 7 needs 1, 3, 5, 6. |

**Other lanes:** Go-lane tasks (P6b, P8, P9) may run beside any P10 task except Task 9 (`make ci`) and except while they run a web build. Rust-lane tasks (P2b, P2c, P2d, P5) may run beside Tasks 1, 4–8 if they do not touch `sims/flashsale/ui/` or rebuild engine assets during a P10 e2e; never beside Task 9.

---

### Task 1: Chart kit and chart tokens

**Files:**
- Create: `apps/web/lib/charts/scale.ts`, `apps/web/components/charts/frame.tsx`, `apps/web/components/charts/line-chart.tsx`, `apps/web/components/charts/bar-chart.tsx`, `apps/web/components/charts/heatmap.tsx`
- Modify: `apps/web/package.json` (via `pnpm add`), `pnpm-lock.yaml`, `apps/web/app/globals.css` (`:root` tokens), `DESIGN.md` (new "Charts" section)
- Test: `apps/web/test/chart-scale.test.ts` (`// @vitest-environment node`), `apps/web/test/charts.test.tsx`

**Interfaces:**
- Consumes: `cn` from `lib/utils.ts`.
- Produces:
  - `scale.ts`: `linear(domain: [number, number], range: [number, number]): (v: number) => number` (equal domain ends map to the range midpoint); `niceDomain(min: number, max: number, count = 5): [number, number]` (d3 `nice`; `min === max` → `[min − 1, max + 1]`); `yTicks(min: number, max: number, count = 5): number[]` (d3 `ticks` over `niceDomain`); `seqStep(v: number, min: number, max: number): 1 | 2 | 3 | 4 | 5 | 6 | 7` (`1 + Math.min(6, Math.floor(((v − min) / (max − min)) * 7))`; `min === max` → 4).
  - `ChartFrame({ title: string; caption?: string; children: ReactNode; tooltip: string | null; tooltipAt?: { x: number; y: number } })`: a `<figure>` with an `h3` title, the caption as `<figcaption>` text, and an absolutely positioned tooltip `div` (`role="tooltip"`) when `tooltip` is set. Charts draw into a fixed `viewBox` (width 640) at `width="100%"`.
  - `LineChart({ title; caption?; xLabel; yLabel; points: { x: number; y: number | null }[]; formatX(v: number): string; formatY(v: number): string; markers?: boolean })`: one `<path data-series>` (`M`/`L`, a new `M` after each `null`), `stroke="var(--series-1)"`, 2px; `markers` draws an 8px circle per non-null point; one transparent hit `<rect data-hit>` per point spanning half-way to its neighbours, full plot height; `pointerenter` on a hit sets the tooltip to `"<formatX(x)> · <formatY(y)>"` (or `"— no result"` for `null`) and draws a vertical crosshair; `pointerleave` clears it.
  - `BarChart({ title; caption?; xLabel; yLabel; bars: { label: string; value: number | null }[]; formatY(v: number): string })`: one `<path data-bar>` per non-null bar (4px rounded top, flat base on the zero line), 2px gap, `fill="var(--series-1)"`; a `null` bar renders the text "—" on the baseline; full-column hit rects as above, tooltip `"<label> · <formatY(value)>"`.
  - `Heatmap({ title; caption?; xLabel; yLabel; cols: string[]; rows: string[]; cells: (number | null)[][]; format(v: number): string })`: one `<rect data-cell>` per cell, `fill="var(--seq-<seqStep>)"`, 2px gaps; prints `format(v)` in each cell when `cols.length <= 10`, in `var(--seq-ink-hi)` for steps ≥ 4 and `var(--seq-ink-lo)` below; a `null` cell is `var(--gray-200)` with "—"; a legend of the seven swatches labelled with the min and max; tooltip `"<row> · <col> · <format(v)>"`.
  - All three: `<svg role="img" aria-label={title}>`, y axis with `yTicks` gridlines (`--gray-300`, 1px), tick labels 12px `--gray-900` mono `tabular-nums`, axis titles from `xLabel`/`yLabel`.
  - Tokens in `globals.css` `:root`: `--series-1: #338ced`; `--seq-1` … `--seq-7` = `#0e3d7e #1757ac #2370cd #338ced #6aabf1 #9dc8f7 #cce3fd`; `--seq-ink-lo: #ededed`; `--seq-ink-hi: #0a0a0a`. No `@theme` entries: charts use `var()` in SVG attributes only.

- [ ] **Step 1: Write the failing tests**

```ts
// chart-scale.test.ts
test("niceDomain rounds outward and widens a flat domain", () => {
  expect(niceDomain(3, 97)).toEqual([0, 100]);
  expect(niceDomain(5, 5)).toEqual([4, 6]);
});
test("yTicks gives round steps over the nice domain", () =>
  expect(yTicks(3, 97)).toEqual([0, 20, 40, 60, 80, 100]));
test("linear maps domain to range and a flat domain to the midpoint", () => {
  expect(linear([0, 10], [0, 100])(2.5)).toBe(25);
  expect(linear([4, 4], [0, 100])(4)).toBe(50);
});
test("seqStep spans 1 to 7 and puts a flat range in the middle", () => {
  expect([seqStep(0, 0, 70), seqStep(35, 0, 70), seqStep(70, 0, 70)]).toEqual([1, 4, 7]);
  expect(seqStep(3, 3, 3)).toBe(4);
});
// charts.test.tsx
test("LineChart draws one path with a gap at null values", () => {
  render(<LineChart title="Oversold units by replicas" xLabel="Replicas" yLabel="Units"
    points={[{ x: 1, y: 4 }, { x: 2, y: null }, { x: 3, y: 2 }, { x: 4, y: 0 }]}
    formatX={String} formatY={String} markers />);
  const d = document.querySelector("[data-series]")?.getAttribute("d") ?? "";
  expect(d.match(/M/g)).toHaveLength(2);
  expect(document.querySelectorAll("circle")).toHaveLength(3);
  expect(screen.getByRole("img", { name: "Oversold units by replicas" })).toBeInTheDocument();
});
test("LineChart shows a tooltip on hover with formatted x and y", () => {
  render(<LineChart title="t" xLabel="x" yLabel="y" points={[{ x: 1, y: 4 }, { x: 2, y: 9 }]}
    formatX={(v) => `${v} replicas`} formatY={(v) => `${v} units`} />);
  fireEvent.pointerEnter(document.querySelectorAll("[data-hit]")[1]);
  expect(screen.getByRole("tooltip")).toHaveTextContent("2 replicas · 9 units");
  fireEvent.pointerLeave(document.querySelectorAll("[data-hit]")[1]);
  expect(screen.queryByRole("tooltip")).toBeNull();
});
test("BarChart draws one bar per category and marks missing values", () => {
  render(<BarChart title="t" xLabel="x" yLabel="y" formatY={String}
    bars={[{ label: "Read committed", value: 3 }, { label: "Serializable", value: null }]} />);
  expect(document.querySelectorAll("[data-bar]")).toHaveLength(1);
  expect(screen.getByText("—")).toBeInTheDocument();
});
test("Heatmap colours cells by sequential step and prints values", () => {
  render(<Heatmap title="t" xLabel="x" yLabel="y" cols={["a", "b"]} rows={["r1", "r2"]}
    cells={[[0, 35], [70, null]]} format={String} />);
  const fills = [...document.querySelectorAll("[data-cell]")].map((c) => c.getAttribute("fill"));
  expect(fills).toEqual(["var(--seq-1)", "var(--seq-4)", "var(--seq-7)", "var(--gray-200)"]);
  expect(screen.getByText("35")).toBeInTheDocument();
});
```

- [ ] **Step 2: Install `d3-array` and confirm the tests fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web add d3-array@^3 && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web add -D @types/d3-array@^3`, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/chart-scale.test.ts test/charts.test.tsx`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement `scale.ts`, the frame and the three charts with the signatures above; add the tokens to `globals.css`; add a "Charts" section to `DESIGN.md`** listing the forms, the tokens, the validated values and the multi-series order from Global Constraints.

- [ ] **Step 4: Run the tests, typecheck and lint**

Run: the Step 2 vitest command, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web/lib/charts apps/web/components/charts apps/web/test DESIGN.md`
Expected: `Test Files  2 passed`; typecheck and lint exit 0.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 2: Sweepable fields and point metrics (FlashSale UI package)

**Files:**
- Create: `sims/flashsale/ui/src/sweep.ts`
- Modify: `sims/flashsale/ui/src/index.ts` (`export * from "./sweep";`, added with the implementation)
- Test: `sims/flashsale/ui/test/sweep.test.ts`

**Interfaces:**
- Consumes: `PARAMS_SCHEMA`, `resolve`, `boxBranch`, `BOX_HINTS`, `SCENARIO_HINTS`, `parseSummary`, `fmtCount`, `fmtDuration`; `RunRequest`, `RunSummary`, `FlashSaleParams` from `@failcraft/schema-ts`.
- Produces:
  - `type AxisValue = number | string | boolean`.
  - `interface SweepField { id: string; label: string; group: string; path: (string | number)[]; type: "int" | "float" | "enum"; min?: number; max?: number; options?: { value: string | boolean; label: string }[]; union?: true; variantDefaults?: Record<string, Record<string, unknown>>; current: AxisValue }`.
    - `id`: `"box:<box id>:<dotted path>"` or `"scenario:<dotted path>"`. `group`: the box id or `"Scenario"`. `label`: `"<group> · <hint label>"`; the hint key is the dotted path relative to the box or the scenario; without a hint, the last path segment with `_` → space. `path` is absolute within the `RunRequest` (`["params","design","boxes",<index>,…]` or `["params","scenario",…]`, array indexes as numbers).
  - `sweepFields(request: RunRequest): SweepField[]`: walk each box's `resolve(boxBranch(kind))` properties (skip `id`, `kind`), then `PARAMS_SCHEMA.$defs.Scenario`. Rules: a `{ $ref: "#/$defs/Dist" }` is skipped (check the `$ref` before resolving); `type: "integer"` (or `["integer","null"]`) → `int` with `min` = schema `minimum` and `max = intMax(format)`; `type: "number"` → `float`; `type: "boolean"` → `enum` with options `[{false,"Off"},{true,"On"}]`; a string `enum` → `enum` with hint option labels; a `oneOf` whose branches carry a `kind` const → `enum` + `union: true`, options in schema order, `variantDefaults` from the hint, `current` = the current `kind`; a plain object → recurse; an array → recurse into index 0 only; a field whose hint is `hidden` or whose current value is `null`/absent is skipped. Order: boxes in design order, fields in schema property order, then the scenario.
  - `intMax(format: unknown): number`: `"uint8"` 255, `"uint16"` 65535, `"uint32"` 4294967295, anything else 9007199254740991.
  - `applyField(request: RunRequest, field: SweepField, value: AxisValue): RunRequest`: returns a `structuredClone` with the value at `field.path`. For a union: a value equal to `field.current` leaves the field untouched; any other writes `{ kind: value, ...variantDefaults[value] }`. Throws `Error('no box "<id>"')` when `path` names a box index whose id no longer matches the field's group.
  - `type SweepMetricId = "orders" | "oversold" | "duplicate_orders" | "failing_checks" | "fairness" | "p50_ns" | "p99_ns" | "events"`.
  - `SWEEP_METRICS: { id: SweepMetricId; label: string; unit: "count" | "ns" | "fraction" }[]`, in this order and with these labels: Orders confirmed, Oversold units, Duplicate orders, Failing checks, Fairness, p50 latency, p99 latency, Events processed (units: count ×4, fraction, ns ×2, count).
  - `pointMetrics(summary: RunSummary): Record<SweepMetricId, number | null>`: from `parseSummary(summary.sim_summary)`: `orders` = Σ `skus[].confirmed`, `oversold`/`duplicate_orders`/`fairness` = that check's `value`, `failing_checks` = checks with status `fail`, `p50_ns`/`p99_ns` from `latency`; `events` = `summary.events_processed`. An unreadable summary gives `null` for all but `events`.
  - `fmtMetric(id: SweepMetricId, v: number | null): string` (count → `fmtCount`, ns → `fmtDuration`, fraction → `Math.round(v * 100)%`, null → `"—"`); `fmtAxisValue(field: SweepField, v: AxisValue): string` (option label for enums, `fmtCount` for ints, `String` for floats).

- [ ] **Step 1: Write the failing tests** (base = `presetRequest("01-naive-rmw")!`)

```ts
test("sweepFields lists numeric, enum and union fields of every box and the scenario", () => {
  const ids = sweepFields(base).map((f) => f.id);
  expect(ids).toEqual(expect.arrayContaining([
    "box:lb:algorithm", "box:checkout:replicas", "box:checkout:pool_size",
    "box:checkout:idempotency", "box:checkout:retry.max_attempts", "box:checkout:retry.backoff",
    "box:pg:isolation", "box:pg:strategy", "box:pay:fail_prob",
    "scenario:buyers.count", "scenario:buyers.arrival", "scenario:skus.0.stock"]));
  expect(ids).not.toEqual(expect.arrayContaining(["box:checkout:app_time"]));
  expect(ids.filter((i) => /strategy\.|backoff\.|skus\.0\.id/.test(i))).toEqual([]);
});
test("field shapes carry labels, bounds, options and the current value", () => {
  const f = Object.fromEntries(sweepFields(base).map((x) => [x.id, x]));
  expect(f["box:checkout:replicas"]).toMatchObject({ type: "int", label: "checkout · Replicas", group: "checkout", current: 2, min: 0, path: ["params", "design", "boxes", 2, "replicas"] });
  expect(f["box:pg:isolation"].options?.map((o) => o.label)).toEqual(["Read committed", "Repeatable", "Serializable"]);
  expect(f["box:pg:strategy"]).toMatchObject({ type: "enum", union: true, current: "naive_rmw" });
  expect(f["box:pg:strategy"].options?.map((o) => o.value)).toEqual(["naive_rmw", "select_for_update", "optimistic", "conditional_update"]);
  expect(f["box:checkout:idempotency"]).toMatchObject({ type: "enum", current: true, options: [{ value: false, label: "Off" }, { value: true, label: "On" }] });
  expect(f["box:pay:fail_prob"]).toMatchObject({ type: "float", current: 0.02 });
  expect(f["scenario:skus.0.stock"].path).toEqual(["params", "scenario", "skus", 0, "stock"]);
});
test("intMax follows the integer format", () =>
  expect([intMax("uint32"), intMax("uint64"), intMax(undefined)]).toEqual([4_294_967_295, 9_007_199_254_740_991, 9_007_199_254_740_991]));
test("applyField sets the value at the field's path and leaves base untouched", () => {
  const f = sweepFields(base).find((x) => x.id === "box:checkout:replicas")!;
  const r = applyField(base, f, 4);
  expect((r.params as FlashSaleParams).design.boxes[2]).toMatchObject({ replicas: 4 });
  expect((base.params as FlashSaleParams).design.boxes[2]).toMatchObject({ replicas: 2 });
});
test("applyField writes a union variant with its defaults", () => {
  const f = sweepFields(base).find((x) => x.id === "box:pg:strategy")!;
  expect((applyField(base, f, "optimistic").params as FlashSaleParams).design.boxes[3]).toMatchObject({ strategy: { kind: "optimistic", max_retries: 3 } });
});
test("applyField with the current value returns a request equal to the base", () => {
  for (const f of sweepFields(base)) expect(applyField(base, f, f.current)).toEqual(base);
});
test("applyField throws when the box is gone", () => {
  const f = sweepFields(base).find((x) => x.id === "box:checkout:replicas")!;
  const p = structuredClone(base.params) as FlashSaleParams;
  p.design.boxes.splice(2, 1);
  expect(() => applyField({ ...base, params: p }, f, 3)).toThrow('no box "checkout"');
});
test("pointMetrics reads the summary", …);   // local summary: skus confirmed [498, 3], oversold check value 4 fail, duplicate 0 pass, fairness 0.95 pass, latency p50 1e6 p99 9e7, events 13757 → { orders: 501, oversold: 4, duplicate_orders: 0, failing_checks: 1, fairness: 0.95, p50_ns: 1e6, p99_ns: 9e7, events: 13757 }
test("pointMetrics returns nulls except events when the summary is unreadable", …); // sim_summary {} → events only
test("SWEEP_METRICS ids, order and labels are fixed", …);  // exact ids and labels as listed
test("fmtMetric and fmtAxisValue format by unit and by option", …); // fraction 0.953 → "95%", null → "—", ns 90_000_000 → "90ms", strategy "optimistic" → "Optimistic version + retries"
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run test/sweep.test.ts`
Expected: FAIL (`./sweep` not found).

- [ ] **Step 3: Implement `sweep.ts` with the signatures above and add the `index.ts` export in the same step**

- [ ] **Step 4: Run the package suite, typecheck and lint**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui`
Expected: every test file passes (the existing ones plus `sweep.test.ts`); typecheck and lint exit 0.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 3: Report model (FlashSale UI package)

**Files:**
- Create: `sims/flashsale/ui/src/report.ts`
- Modify: `sims/flashsale/ui/src/index.ts` (`export * from "./report";`, with the implementation)
- Test: `sims/flashsale/ui/test/report.test.ts`

**Interfaces:**
- Consumes: `selectStats`, `Stat`, `metricId`, `nodeLines`, `CATALOGUE`, `ROLE_LABEL`, `CHECK_ORDER`, `CHECK_LABEL`, `CHECK_WHY`, `checkValue`, `witnessGroups`, `eventRows`, `EventRow`, `parseSummary`, `fmtCount`, `fmtDuration`, `fmtSeconds`.
- Produces:
  - `interface ReportModel { title: string; preset?: string; origin: "Exact (modelled)" | "Estimated (flow)"; truncated: boolean; facts: Row[]; scenario: Row[]; boxes: { id: string; kind: string; settings: string }[]; links: { from: string; to: string; role: string }[]; stats: Stat[]; series: Series[]; checks: { id: CheckId; label: string; status: "PASS" | "FAIL" | "WARN"; value: string; estimate: boolean }[]; causal: { check: CheckId; title: string; groups: number; rows: EventRow[] }[] }` with `Row = { label: string; value: string }` and `Series = { id: "orders" | "stock_left" | "p99"; label: string; unit: "count" | "ns"; points: { t_ns: number; value: number | null }[] }`.
  - `buildReport(input: { name: string; preset?: string; request: RunRequest; summary: RunSummary; buckets: BucketSnapshot[] }): ReportModel`. Everything comes from `input.request` (the request that produced the run), never from a doc.
    - `facts`, in order: Design (`name`), Preset (id or `"custom"`), Engine (`origin`), Engine version, Seed, Run length (`fmtSeconds(duration_ms × 1e6, 3)`), Events processed (`fmtCount`), Result hash.
    - `scenario`, in order: Buyers (`fmtCount(count)`), Arrival (`"Spike over 2.000s"` / `"Uniform over 10.000s"` / `"3 waves of 1.000s, 2.000s apart"`), Stock (`"<sku>: <fmtCount(stock)>"` joined by `, `), Per-user limit (number or `"none"`), Client timeout (`fmtDuration(timeout_ms × 1e6)`), Client retries (`"none"` when `max_attempts <= 1`, else `"<backoff kind with spaces> ×<max_attempts>"`), Payment window (`fmtDuration`).
    - `boxes`: `kind` = `CATALOGUE[kind].label`; `settings` = `nodeLines(box, { params, hot: false, incomingRoles })` texts joined by `" · "` (no bucket, so static lines only).
    - `stats` = `selectStats(buckets, buckets.length − 1, { params, summary: parsed })`.
    - `series` (one point per bucket at `end_ns`): `orders` = cumulative `orders_confirmed_total{sku}` of the first SKU ("Orders confirmed"); `stock_left` = gauge `stock_true{sku}` ("Stock left"); `p99` = histogram `latency_ns{box=<buyers id>}.p99_ns` ("p99 latency"), `null` when absent.
    - `checks` in `CHECK_ORDER`, `value` = `checkValue`, `estimate` = `check.estimate === true`. `causal`: for each check with status fail or warn and ≥ 1 witness group, `{ check, title: CHECK_WHY[id], groups: n, rows: eventRows(groups[0], id) }`.
    - Unreadable summary → `checks: []`, `causal: []`, stats from buckets only.

- [ ] **Step 1: Write the failing tests** (local helper `fixture()` builds 100 buckets of 100 ms for preset 01 with `metricId`, and a summary with 4 oversell witness groups, in the style of `apps/web/test/fixtures.ts` `fixtureRun`)

```ts
test("buildReport describes the run's request", () => {
  const m = buildReport({ name: "naive-checkout", preset: "01-naive-rmw", request: base, ...fixture() });
  expect(m.facts.map((r) => r.label)).toEqual(["Design", "Preset", "Engine", "Engine version", "Seed", "Run length", "Events processed", "Result hash"]);
  expect(m.facts).toContainEqual({ label: "Engine", value: "Exact (modelled)" });
  expect(m.facts).toContainEqual({ label: "Seed", value: "000000000000002a" });
  expect(m.facts).toContainEqual({ label: "Run length", value: "10.000s" });
});
test("scenario rows follow the request's scenario", …);  // labels in order; Buyers = fmtCount(scenario.buyers.count)
test("boxes carry kind labels and static settings; links carry role labels", () => {
  expect(m.boxes).toContainEqual({ id: "checkout", kind: "Checkout", settings: "2 × 8 threads · pool 10 per replica" });
  expect(m.links).toContainEqual({ from: "checkout", to: "pg", role: "stock store" });
});
test("stats are the end-of-run stat cards", () =>
  expect(m.stats).toEqual(selectStats(buckets, buckets.length - 1, { params, summary: parseSummary(summary.sim_summary) })));
test("series hold one point per bucket; orders are cumulative and p99 gaps are null", …);
test("checks follow CHECK_ORDER with text statuses", () =>
  expect(m.checks[0]).toEqual({ id: "oversold", label: "Oversold", status: "FAIL", value: "4", estimate: false }));
test("causal events hold the first witness group of each failing or warning check", () =>
  expect(m.causal[0]).toEqual({ check: "oversold", title: "Why it oversold", groups: 4, rows: eventRows(witnessGroups(parsed, "oversold")[0], "oversold") }));
test("an unreadable summary gives no checks and no causal events", …);
test("a flow request is labelled estimated and truncation is reported", …); // engine "flow" → origin "Estimated (flow)"; summary.truncated true → m.truncated true
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run test/report.test.ts`
Expected: FAIL (`./report` not found).

- [ ] **Step 3: Implement `report.ts` and the `index.ts` export**

- [ ] **Step 4: Run the package suite, typecheck and lint** (same commands as Task 2 Step 4). Expected: all pass, exit 0.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 4: Sweep grid, worker pool, CSV and downloads

**Files:**
- Create: `apps/web/lib/experiments/sweep.ts`, `apps/web/lib/experiments/pool.ts`, `apps/web/lib/download.ts`
- Modify: `apps/web/lib/engine.ts` (factor out `newEngineClient`)
- Test: `apps/web/test/experiments-sweep.test.ts`, `apps/web/test/experiments-pool.test.ts` (both `// @vitest-environment node`), `apps/web/test/download.test.ts`

**Interfaces:**
- Consumes: `SweepField`, `AxisValue`, `applyField`, `fmtAxisValue`, `SWEEP_METRICS`, `pointMetrics` (Task 2); `EngineClient`, `RunHandle`; `RunRequest`, `RunSummary`.
- Produces:
  - `lib/engine.ts`: `newEngineClient(): EngineClient` creates a client on a fresh `new Worker("/engine/${ENGINE_VERSION}/worker.js", { type: "module" })` (same browser-only throw); `getEngineClient()` calls it.
  - `sweep.ts`:
    - `MAX_STEPS = 20`, `MAX_POINTS = 100`; `class SweepError extends Error`.
    - `type RangeSpec = { kind: "range"; from: number; to: number; steps: number } | { kind: "values"; values: AxisValue[] }`; `interface Axis { field: SweepField; spec: RangeSpec }`.
    - `interface AxisDraft { fieldId: string; from: string; to: string; steps: string; values: AxisValue[] }` (input text as typed).
    - `defaultDraft(field: SweepField): AxisDraft`: int → `from = max(min ?? 0, 1)`, `to = max(2 × current, from + 1)`, `steps = min(5, to − from + 1)`; float → `from 0`, `to 1`, `steps 5`; enum → every option value. (Replicas 2 → 1, 4, 4.)
    - `parseAxis(draft: AxisDraft, fields: SweepField[]): Axis`: unknown field → `SweepError("pick a parameter")`; numbers parsed with `Number()` on trimmed text, empty or non-finite → `SweepError("<label>: from, to and steps must be numbers")`; then `axisValues` validates.
    - `axisValues(axis: Axis): AxisValue[]`, messages exactly: `"<label>: from must be less than to"`, `"<label>: steps must be a whole number from 2 to 20"`, `"<label>: from and to must be whole numbers"` (int), `"<label>: values must be between <min> and <max>"` (`fmtCount`), `"<label>: pick at least one value"`, `"<label>: <value> is not an option"`, `"<label>: a range needs a number parameter"`, `"<label>: pick values from the list"`. Int values: `Math.round(from + i × (to − from) / (steps − 1))`, duplicates dropped, order kept. Float: `Math.round((from + i × (to − from) / (steps − 1)) × 1e6) / 1e6`. Enum: chosen values in option order.
    - `interface Point { index: number; values: AxisValue[]; request: RunRequest }`; `buildPoints(base: RunRequest, axes: Axis[]): Point[]`: 1 or 2 axes (`"pick one or two parameters"`), distinct field ids (`"pick two different parameters"`), product ≤ `MAX_POINTS` (`"<n> points; the limit is 100"`); row-major (axis 0 outer); `request = applyField(applyField(base, f0, v0), f1, v1)`.
    - `toCsv(input: { axes: Axis[]; points: Point[]; results: (PointResult | undefined)[] }): string`: header = axis labels, `status`, `error`, every `SWEEP_METRICS` id, `seed`, `engine_version`, `result_hash`; one row per point (`status` = `done` | `error` | `not run`); booleans `true`/`false`, numbers `String(n)`, nulls empty; RFC 4180 quoting (`"` doubled; quote when a cell has `,`, `"`, CR or LF); a string cell starting with `=`, `+`, `-`, `@`, tab or CR gets a leading `'` before quoting; lines end with `\r\n`.
  - `pool.ts`:
    - `type PointResult = { status: "done"; summary: RunSummary } | { status: "error"; message: string }`.
    - `MAX_WORKERS = 8`; `poolSize(points: number, hardwareConcurrency: number | undefined): number` = `max(1, min(points, MAX_WORKERS, (hardwareConcurrency ?? 2) − 1))`.
    - `interface SweepRun { done: Promise<(PointResult | undefined)[]>; cancel(): void }`.
    - `runPoints(points: Point[], opts: { size: number; newClient: () => EngineClient; onResult(index: number, r: PointResult): void }): SweepRun`: `size` loops, each with its own client, take the next unstarted index, `client.run(point.request, () => {}).done` (bucket updates are dropped); a rejection records `{ status: "error", message }`; if the client is then `crashed`, dispose it and use `newClient()` for that loop's next point (the failed point is not retried). `cancel()`: no new points start, every in-flight handle is cancelled (its point stays `undefined`), `done` resolves. Every client is disposed when `done` settles. `done` never rejects.
  - `download.ts`: `downloadText(filename: string, mime: string, text: string): void` (Blob, `URL.createObjectURL`, a temporary `<a download>` click, `URL.revokeObjectURL` after the click); `slug(name: string): string` (lowercase, runs of non-`[a-z0-9]` → `-`, trimmed, at most 60 chars, empty → `"design"`).

- [ ] **Step 1: Write the failing tests**

```ts
// experiments-sweep.test.ts (replicas = sweepFields(base) "box:checkout:replicas"; iso = "box:pg:isolation")
test("defaultDraft brackets the current value", () =>
  expect(defaultDraft(replicas)).toMatchObject({ from: "1", to: "4", steps: "4" }));
test("axisValues spreads an integer range and drops duplicates", () => {
  expect(axisValues({ field: replicas, spec: { kind: "range", from: 1, to: 4, steps: 4 } })).toEqual([1, 2, 3, 4]);
  expect(axisValues({ field: replicas, spec: { kind: "range", from: 1, to: 3, steps: 5 } })).toEqual([1, 2, 3]);
});
test("axisValues rounds float steps to 6 decimals", () =>
  expect(axisValues({ field: failProb, spec: { kind: "range", from: 0, to: 0.3, steps: 4 } })).toEqual([0, 0.1, 0.2, 0.3]));
test.each([
  [{ from: 4, to: 1, steps: 3 }, "checkout · Replicas: from must be less than to"],
  [{ from: 1, to: 4, steps: 1 }, "checkout · Replicas: steps must be a whole number from 2 to 20"],
  [{ from: 1, to: 40, steps: 21 }, "checkout · Replicas: steps must be a whole number from 2 to 20"],
  [{ from: 1.5, to: 4, steps: 3 }, "checkout · Replicas: from and to must be whole numbers"],
  [{ from: -1, to: 4, steps: 3 }, "checkout · Replicas: values must be between 0 and 4,294,967,295"],
])("axisValues rejects %o", (spec, message) =>
  expect(() => axisValues({ field: replicas, spec: { kind: "range", ...spec } })).toThrow(message));
test("enum axes take chosen options in option order and refuse others", () => {
  expect(axisValues({ field: iso, spec: { kind: "values", values: ["serializable", "read_committed"] } })).toEqual(["read_committed", "serializable"]);
  expect(() => axisValues({ field: iso, spec: { kind: "values", values: [] } })).toThrow("pg · Isolation level: pick at least one value");
  expect(() => axisValues({ field: iso, spec: { kind: "values", values: ["dirty"] } })).toThrow("dirty is not an option");
});
test("parseAxis names the bad input", () =>
  expect(() => parseAxis({ ...defaultDraft(replicas), to: "four" }, fields)).toThrow("checkout · Replicas: from, to and steps must be numbers"));
test("buildPoints makes the row-major product with both values applied", () => {
  const pts = buildPoints(base, [rangeAxis(replicas, 1, 2, 2), valuesAxis(iso, ["read_committed", "serializable"])]);
  expect(pts.map((p) => p.values)).toEqual([[1, "read_committed"], [1, "serializable"], [2, "read_committed"], [2, "serializable"]]);
  expect((pts[3].request.params as FlashSaleParams).design.boxes[3]).toMatchObject({ isolation: "serializable" });
});
test("buildPoints refuses more than 100 points, zero or three axes, and a repeated parameter", …); // 11 × 10 → "110 points; the limit is 100"
test("toCsv writes one row per point with RFC 4180 quoting and CRLF", …); // header line exact; "checkout · Replicas" unquoted; error `say "hi", now` → `"say ""hi"", now"`; undefined result → status "not run"
test("toCsv neutralises spreadsheet formulas", …); // error "=HYPERLINK(1)" → cell "'=HYPERLINK(1)"; a metric of −4 stays "-4"
// experiments-pool.test.ts (fakeClient(): run() resolves after a random 0–5 ms with result_hash = canonical point value, records dispose/cancel; pattern of test/run-controller.test.ts)
test("poolSize uses hardwareConcurrency minus one, capped", () =>
  expect([poolSize(10, 8), poolSize(10, 16), poolSize(3, 16), poolSize(10, undefined), poolSize(10, 1)]).toEqual([7, 8, 3, 1, 1]));
test("runPoints runs every point once and keeps results by index", …);
test("results do not depend on the worker count", async () =>
  expect(await runPoints(pts, { size: 1, newClient, onResult }).done).toEqual(await runPoints(pts, { size: 4, newClient, onResult }).done));
test("an engine error fails only its point", …); // point 2 rejects "checkout: replicas × pool_size must be ≤ 100000" → results[2] = { status: "error", message: that }; newClient called `size` times
test("a crashed worker fails only its point and is replaced", …); // rejection "engine crashed: out of memory" + crashed = true → newClient called size + 1 times; the crashed client disposed; every other point done
test("cancel stops new points, cancels running ones and disposes every client", …); // unstarted → undefined; in-flight handle.cancel called; done resolves
test("every client is disposed when the sweep finishes", …);
// download.test.ts
test("downloadText clicks a blob link and revokes it", …); // stub URL.createObjectURL/revokeObjectURL; anchor download = filename
test("slug makes a file-safe name", () => expect([slug("Naive checkout (v2)!"), slug("—")]).toEqual(["naive-checkout-v2", "design"]));
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/experiments-sweep.test.ts test/experiments-pool.test.ts test/download.test.ts`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement `newEngineClient`, `sweep.ts`, `pool.ts` and `download.ts` with the signatures above**

- [ ] **Step 4: Run the web suite, typecheck and lint**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web/lib apps/web/test`
Expected: every test file passes; typecheck and lint exit 0.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 5: Experiments tab

**Files:**
- Create: `apps/web/lib/experiments/store.ts`, `apps/web/components/workspace/experiments/experiments-tab.tsx` (default export), `apps/web/components/workspace/experiments/axis-editor.tsx`, `apps/web/components/workspace/experiments/sweep-results.tsx`, `apps/web/e2e/experiments.spec.ts`
- Modify: `apps/web/components/workspace/workspace.tsx` (Experiments panel, experiment store, `onOpenPoint`), `apps/web/test/workspace-shell.test.tsx` (the Experiments stub expectation only)
- Test: `apps/web/test/experiments-store.test.ts` (`// @vitest-environment node`), `apps/web/test/experiments-tab.test.tsx`

**Interfaces:**
- Consumes: Task 1 charts; Task 2 `sweepFields`, `SWEEP_METRICS`, `pointMetrics`, `fmtMetric`, `fmtAxisValue`; Task 4 `parseAxis`, `defaultDraft`, `buildPoints`, `toCsv`, `runPoints`, `poolSize`, `newEngineClient`, `downloadText`, `slug`; P3a `useWorkspace`, `useWorkspaceTabs`, `toRunRequest`, `sameInputs`, `withLayout`, `EngineStatus`.
- Produces:
  - `store.ts`: `createExperimentStore(deps: { newClient: () => EngineClient; hardwareConcurrency?: () => number | undefined }): StoreApi<ExperimentState>` with
    - state `drafts: AxisDraft[]` (starts `[]`), `metrics: SweepMetricId[]` (starts `["oversold", "p99_ns"]`), `status: "idle" | "running" | "done" | "cancelled"`, `base?: RunRequest`, `axes: Axis[]`, `points: Point[]`, `results: (PointResult | undefined)[]`, `workers: number`, `error: string | null`;
    - actions `addAxis(field: SweepField)` (appends `defaultDraft`, at most 2), `setDraft(i: number, patch: Partial<AxisDraft>)` (a new `fieldId` resets the draft to that field's default), `removeAxis(i)`, `toggleMetric(id)` (keeps at least one), `start(base: RunRequest, fields: SweepField[])`, `cancel()`.
    - `start` is ignored while running; it parses the drafts and builds the points (a `SweepError` sets `error` and returns), then sets `status: "running"`, `base`, `results` of `undefined`, `workers = poolSize(points.length, hardwareConcurrency())`, runs `runPoints` and stores each result as it arrives; when `done` resolves, `status` becomes `done` (or `cancelled` if `cancel()` was called).
  - `ExperimentsTab({ store, checkEngine, onOpenPoint }: { store: StoreApi<ExperimentState>; checkEngine(): Promise<EngineStatus>; onOpenPoint(request: RunRequest, label: string): void })`, layout top to bottom:
    - `h1` "Experiments", then the lede "Sweep one or two parameters across a range and chart the results. Every point uses the design's seed, so points differ only in the swept values."
    - "Parameters" card: one `AxisEditor` per draft (a native `<select>` of `sweepFields(doc.request)` grouped by `group` with `<optgroup>`; for `int`/`float` three labelled number inputs From, To, Steps; for `enum` one checkbox per option; a Remove button), an "Add parameter" button (disabled at 2), the point count preview (`"<n> points"`) or the first `SweepError` message (`role="alert"`, red text with an icon).
    - Metrics: one toggle button per `SWEEP_METRICS` entry (`aria-pressed`).
    - "Run sweep" (accent) — disabled with the reason as text when the drafts are invalid, there is no axis, or `checkEngine` is not ok; it awaits `checkEngine()` then `store.start(toRunRequest(doc), fields)`. "Stop" replaces it while running. Progress text `"<finished> of <total> points · <workers> workers"` (not live); on finish a `role="status"` line `"Sweep finished: <n> points, <e> failed"` or `"Sweep stopped: <n> of <total> points"`.
    - Stale banner when `base` exists and `!sameInputs(base, toRunRequest(doc))`: "The design changed after this sweep. These results describe the design as it was."
    - `SweepResults`: a 2-column chart grid, one chart per chosen metric: one numeric axis → `LineChart` with markers (x = values, y = metric, `null` on error or not run); one enum axis → `BarChart`; two axes → `Heatmap` (rows = axis 0 values, cols = axis 1 values). Title `"<metric label> by <axis 0 label>"` (two axes: `"… by <axis 0> and <axis 1>"`); caption `"Exact (modelled) · seed <seed> · <n> points"` (`Estimated (flow)` for a flow base). Below: a results table (caption "Sweep results"; columns: each axis, every metric, Status, Result hash, Actions) with an "Open in workspace" button per done row, and "Export CSV" (`downloadText("failcraft-sweep-<slug(name)>-<seed>.csv", "text/csv", toCsv(...))`). Error rows show the message with an icon and the text "Failed".
  - `workspace.tsx`: `const [experiments] = useState(() => createExperimentStore({ newClient: newEngineClient, hardwareConcurrency: () => navigator.hardwareConcurrency }))`; the Experiments panel renders `ExperimentsTab` through `next/dynamic` (`ssr: false`, "Loading experiments…" placeholder, like `Canvas`) with `checkEngine={ctl.checkEngine}` and `onOpenPoint={(request, label) => { ctl.cancel(); store.getState().loadDoc(withLayout({ ...doc, name: \`${doc.name} · ${label}\`.slice(0, 200), request })); setTab("workspace"); }}` where `label` is `"<axis label> = <fmtAxisValue>"` joined by `", "`. Remove the Experiments entry's `stub`.

- [ ] **Step 1: Write the failing tests**

```ts
// experiments-store.test.ts (fake clients as in Task 4)
test("start validates drafts and sets an error without running", …); // draft to "x" → error "checkout · Replicas: from, to and steps must be numbers", status idle, newClient never called
test("start runs the grid and records results as they arrive", …);    // 4 points → results fill, status done, workers = poolSize(4, hc)
test("cancel keeps finished points and marks the sweep cancelled", …);
test("start while running is ignored", …);
test("toggleMetric keeps at least one metric", …);
// experiments-tab.test.tsx (withStore + a store from createExperimentStore with fake clients)
test("adding a parameter shows a default range that includes the current value", async () => {
  render(withStore(<ExperimentsTab store={exp} checkEngine={ok} onOpenPoint={vi.fn()} />));
  expect(screen.getByRole("heading", { level: 1, name: "Experiments" })).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Add parameter" }));
  await user.selectOptions(screen.getByLabelText("Parameter 1"), "box:checkout:replicas");
  expect(screen.getByLabelText("From")).toHaveValue(1);
  expect(screen.getByLabelText("To")).toHaveValue(4);
  expect(screen.getByLabelText("Steps")).toHaveValue(4);
  expect(screen.getByText("4 points")).toBeInTheDocument();
});
test("Run sweep is disabled with the reason when the range is invalid", …); // To = 0 → button disabled; alert "checkout · Replicas: from must be less than to"
test("Run sweep is disabled with the engine's reason", …);                  // checkEngine → { ok: false, reason: "This engine build (v0.1.0) has no FlashSale simulation." }
test("a finished sweep shows one chart per chosen metric and a row per point", …); // 2 figures named "Oversold units by checkout · Replicas" and "p99 latency by …"; 4 body rows
test("Open in workspace passes that point's request and label", …);        // onOpenPoint(points[2].request, "checkout · Replicas = 3")
test("results are marked stale when the design changes after the sweep", …);
test("Export CSV downloads failcraft-sweep-naive-checkout-000000000000002a.csv", …); // vi.mock("@/lib/download")
test("a running sweep survives a tab switch", …); // start with deferred fake clients, unmount ExperimentsTab, resolve the points, remount with the same store → "Sweep finished: 4 points, 0 failed" and 4 rows
```

Update `workspace-shell.test.tsx`: after `{ArrowRight}`, expect Experiments selected and `await screen.findByRole("heading", { level: 1, name: "Experiments" })` instead of "Not available yet." Keep every other line (P3b's edits included).

```ts
// e2e/experiments.spec.ts
test("a replicas sweep charts every point and the current value matches the workspace hash", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Runs" }).click();
  const hash = await page.getByTestId("run-hash").first().textContent();
  await page.getByRole("tab", { name: "Experiments" }).click();
  await page.getByRole("button", { name: "Add parameter" }).click();
  await page.getByLabel("Parameter 1").selectOption("box:checkout:replicas");
  await page.getByRole("button", { name: "Run sweep" }).click();
  await expect(page.getByRole("status")).toContainText("Sweep finished: 4 points, 0 failed", { timeout: 60_000 });
  await expect(page.getByRole("img", { name: /^Oversold units by checkout · Replicas$/ })).toBeVisible();
  await expect(page.getByTestId("point-hash-1")).toHaveText(hash as string);  // values [1,2,3,4]; index 1 = current replicas 2
});
test("the sweep exports CSV with a header and one row per point", …); // waitForEvent("download"); 5 non-empty lines; header starts "checkout · Replicas,status,error,orders,"
test("Open in workspace loads the point and Run reproduces it", …);    // open row 3 → workspace title contains "checkout · Replicas = 4"
```

- [ ] **Step 2: Run the unit tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/experiments-store.test.ts test/experiments-tab.test.tsx test/workspace-shell.test.tsx`
Expected: FAIL (modules not found; the shell test still finds the stub).

- [ ] **Step 3: Implement the store, `AxisEditor`, `SweepResults`, `ExperimentsTab` and the `workspace.tsx` wiring** (`point-hash-<index>` test ids on the hash cells; the table cell holds the full hash).

- [ ] **Step 4: Run the web suite, typecheck and lint** (Task 4 Step 4 commands). Expected: all pass, exit 0.

- [ ] **Step 5: Build and run the affected e2e specs**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e experiments workspace budget`
Expected: all pass on chromium, firefox and webkit (budget on chromium); `/sim/flashsale/` stays within 300 KB because the tab loads lazily.

- [ ] **Step 6: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 6: Report Markdown and sources

**Files:**
- Create: `apps/web/lib/report/markdown.ts`, `apps/web/lib/report/sources.ts`
- Test: `apps/web/test/report-markdown.test.ts`, `apps/web/test/report-sources.test.ts` (both `// @vitest-environment node`)

**Interfaces:**
- Consumes: `ReportModel` (Task 3); `repoFileUrl` from `lib/site.ts`.
- Produces:
  - `sources.ts`:
    - `interface ReportSources { stories: { slug: string; title: string; presets: string[]; sources: { title: string; url: string }[] }[]; boxes: { kind: string; title: string; sources: { title: string; url: string }[] }[] }`.
    - `toReportSources(stories: StoryLike[], boxes: BoxLike[]): ReportSources` (structural types with the fields above; a source URL that is not `http(s)` becomes `repoFileUrl(url)`).
    - `interface SourceLink { title: string; url: string; via: string }`; `reportSources(all: ReportSources, preset: string | undefined, kinds: string[]): SourceLink[]`: stories whose `presets` include `preset` (`via: "story: <title>"`), then boxes whose `kind` is in `kinds` (`via: "box reference: <title>"`); first occurrence of each URL kept.
  - `markdown.ts`:
    - `mdText(s: string): string`: newlines → space; backslash-escape `` \ ` * _ [ ] | # ! ``; `&` → `&amp;`, `<` → `&lt;`, `>` → `&gt;`.
    - `reproduceBase(href: string): string` = `new URL(href).origin + new URL(href).pathname`.
    - `reportMarkdown(model: ReportModel, extra: { sources: SourceLink[]; reproduceUrl: string | null; generatedAt: string }): string`, sections in order:
      1. `# <mdText(title)> · run report`, then the line `<origin> · engine <version> · seed <seed> · generated <generatedAt>`; when `truncated`, the line `> **Warning:** the run hit its event limit, so it stopped early.`
      2. `## Run` (Field | Value table from `facts`), 3. `## Scenario` (same from `scenario`).
      4. `## Design`: a ```` ```mermaid ```` block: `flowchart LR`, one node per box `n<i>["<id> · <kind>"]` (`"` → `#quot;`), one edge per link `n<a> -- "<role>" --> n<b>`; then a Box | Kind | Settings table.
      5. `## Metrics`: Metric | Value | Note from `stats` (`label`, `value`, `foot`).
      6. `## Charts`: Time | Orders confirmed | Stock left | p99 latency, at most 20 rows sampled at bucket indexes `Math.round(i × (n − 1) / (rows − 1))` (always the first and last), times `fmtSeconds(t, 3)`, counts `fmtCount`, latency `fmtDuration` or `—`.
      7. `## Checks`: Check | Result | Value (`estimate` adds ` (estimate)` to the value); no checks → `Checks are unavailable for this run.`
      8. `## Causal events`: per entry `### <title>` + `First of <groups> groups.` + Time | Request | Operation | Detail | Note; none → `No check failed or warned.`
      9. `## Sources`: `- [<mdText(title)>](<url with ")" and " " percent-encoded>) · <via>`; none → `No sources are linked to this design.`
      10. `## Reproduce`: `Open <reproduceUrl> to re-run this exact design, scenario and seed.` as an autolink `<…>`, or `This design is too large for a link.` when null.
      11. Last line: `Numbers are modelled by Failcraft, not measured on real systems.` (`estimated by Failcraft's flow engine` for a flow origin).
    - Every table cell goes through `mdText`.

- [ ] **Step 1: Write the failing tests**

```ts
// report-markdown.test.ts (model = buildReport({ name: "naive-checkout", preset: "01-naive-rmw", request: presetRequest("01-naive-rmw")!, ...fixtureRun(presetDoc()) }))
const extra = { sources: [{ title: "Alibaba part 1", url: "https://example.com/a)b", via: "story: Alibaba Double 11, 2012" }], reproduceUrl: "https://failcraft.vercel.app/sim/flashsale/#d=abc", generatedAt: "2026-11-30" };
test("reportMarkdown renders every section in order", () => {
  expect(reportMarkdown(model, extra).split("\n").filter((l) => l.startsWith("## "))).toEqual(
    ["## Run", "## Scenario", "## Design", "## Metrics", "## Charts", "## Checks", "## Causal events", "## Sources", "## Reproduce"]);
  expect(reportMarkdown(model, extra).split("\n")[0]).toBe("# naive-checkout · run report");
});
test("the design section holds a mermaid flowchart with every box and link", () => {
  const md = reportMarkdown(model, extra);
  expect(md).toContain('```mermaid\nflowchart LR\n  n0["buyers · Buyers"]');
  expect(md).toContain('n2 -- "stock store" --> n3');
});
test("tables escape pipes, newlines and HTML", () => {
  const md = reportMarkdown({ ...model, title: "a|b\n<script>x</script>" }, extra);
  expect(md).not.toContain("<script>");
  expect(md.split("\n")[0]).toBe("# a\\|b &lt;script&gt;x&lt;/script&gt; · run report");
});
test("the charts table has at most 20 rows and ends at the last bucket", …); // 100 buckets → 20 data rows; last row time "10.000s"
test("checks show text results and causal events show the first group", …); // "| Oversold | FAIL | 4 |", "### Why it oversold", "First of 4 groups."
test("a truncated run carries a warning and a missing link says so", …);
test("source links are percent-encoded and keep their origin", () => expect(reportMarkdown(model, extra)).toContain("[Alibaba part 1](https://example.com/a%29b) · story: Alibaba Double 11, 2012"));
test("reproduceBase drops the query and fragment", () =>
  expect(reproduceBase("http://127.0.0.1:5173/sim/flashsale/?token=s3cret#preset=x")).toBe("http://127.0.0.1:5173/sim/flashsale/"));
// report-sources.test.ts
test("toReportSources turns repo paths into GitHub links", …); // "docs/research/x.md" → repoFileUrl("docs/research/x.md")
test("reportSources picks the preset's stories, then the design's box kinds, once per URL", …);
test("reportSources with no preset lists box references only", …);
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/report-markdown.test.ts test/report-sources.test.ts`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement `sources.ts` and `markdown.ts` with the signatures above**

- [ ] **Step 4: Run the tests, typecheck and lint**

Run: the Step 2 command, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web/lib/report apps/web/test`
Expected: `Test Files  2 passed`; exit 0. Do not build (Task 5 may be building).

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 7: Report tab, diagram SVG and print styles

**Files:**
- Create: `apps/web/components/workspace/report/report-tab.tsx` (default export), `apps/web/components/workspace/report/report-view.tsx`, `apps/web/components/workspace/report/design-diagram.tsx`, `apps/web/e2e/report.spec.ts`
- Modify: `apps/web/components/workspace/workspace.tsx` (Report panel; `Workspace({ controller?, sources? })`), `apps/web/app/sim/flashsale/page.tsx` (passes `sources`), `apps/web/app/globals.css` (`@media print`), `apps/web/app/layout.tsx`, `apps/web/components/top-bar.tsx`, `apps/web/components/site-footer.tsx` (`data-site-chrome` only)
- Test: `apps/web/test/report-tab.test.tsx`, `apps/web/test/design-diagram.test.tsx`

**Interfaces:**
- Consumes: Task 1 `LineChart`; Task 3 `buildReport`, `ReportModel`; Task 4 `downloadText`, `slug`; Task 6 `reportMarkdown`, `reportSources`, `reproduceBase`, `ReportSources`, `toReportSources`; P3a `useWorkspace`, `useWorkspaceTabs`, `isStale`, `withLayout`, `encodeShare`, `shareUrl`, `MAX_SHARE_URL`, `ENGINE_VERSION`, `CATALOGUE`, `ROLE_LABEL`.
- Produces:
  - `page.tsx`: `<Workspace sources={toReportSources(allStories, allBoxes)} />` (build time; D9). `Workspace` passes `sources` (default `{ stories: [], boxes: [] }`) to the Report panel, rendered through `next/dynamic` ("Loading report…"); remove the Report entry's `stub`.
  - `DesignDiagram({ design, layout }: { design: Design; layout: Layout })`: `<figure>` with an `<svg role="img" aria-label="Design diagram: <n> boxes, <m> links">`; boxes as 200×72 rounded rects (`rx 12`, fill `var(--bg-100)`, 1px `var(--gray-500)` stroke) at layout positions shifted so the top-left box sits at (24, 24), each `<g data-box={id}>` with the id (13px mono) and `CATALOGUE[kind].label` (12px `--gray-900`); links as `<path data-link>` from the source's right middle to the target's left middle with an arrow marker and the `ROLE_LABEL` at the midpoint; `viewBox` = bounding box + 24 padding. Boxes missing from `layout` get `autoLayout` positions (use `withLayout`).
  - `ReportView({ model, design, layout })`: `h1` `"<title> · run report"`; the origin line; sections `h2` Run, Scenario, Design (diagram + boxes table), Metrics (table), Charts (three `LineChart`s: Orders confirmed, Stock left, p99 latency; x = seconds via `fmtSeconds(·, 3)`; no markers), Checks, Causal events, Sources (links `rel="noreferrer"`), Reproduce. Each section `break-inside-avoid` where it is a table or figure.
  - `ReportTab({ sources }: { sources: ReportSources })`:
    - no run (`run.status` idle/cancelled with no summary) → "No run to report yet. Run the design in the Workspace tab." + "Go to Workspace" (`setTab("workspace")`); running → "Waiting for the run to finish…"; error → the run's error text.
    - done → the model from `buildReport({ name: doc.name, preset: doc.preset, request: run.request, summary: run.summary, buckets: run.buckets })`, the diagram from `params of run.request` and `withLayout({ ...doc, request: run.request }).layout`; a stale banner when `isStale(s)`: "The design changed after this run. This report describes the run, not the edited design."
    - a `print:hidden` toolbar: "Download Markdown" → `downloadText("failcraft-report-<slug(name)>-<seed>.md", "text/markdown", reportMarkdown(model, { sources: reportSources(sources, doc.preset, kinds), reproduceUrl, generatedAt: new Date().toISOString().slice(0, 10) }))`; "Print or save as PDF" → `window.print()`. `reproduceUrl` = `shareUrl(reproduceBase(location.href), await encodeShare({ v: 1, engine_version: ENGINE_VERSION, doc: { ...doc, request: run.request } }))`, or `null` when longer than `MAX_SHARE_URL`.
  - `data-site-chrome` on the skip link (`layout.tsx`), the `<header>` (`top-bar.tsx`) and the `<footer>` (`site-footer.tsx`). Nothing else changes in those files.
  - `globals.css` `@media print`: `:root` light tokens — `--page #fff`, `--bg-100 #fff`, `--gray-100 #f5f5f5`, `--gray-200 #ededed`, `--gray-300 #e0e0e0`, `--gray-400 #d4d4d4`, `--gray-500 #b0b0b0`, `--gray-900 #4d4d4d`, `--gray-1000 #0a0a0a`, `--accent #0e7490`, `--red #c4282d`, `--green #1a7f37`, `--amber #9a6700`, `--series-1 #257de0`, `--seq-1…7` reversed (`#cce3fd` … `#0e3d7e`), `--seq-ink-lo #0a0a0a`, `--seq-ink-hi #ffffff`, `color-scheme: light`; `[data-site-chrome], [role="tablist"] { display: none !important }`; `body { background: #fff; print-color-adjust: exact; -webkit-print-color-adjust: exact }`; `@page { margin: 16mm }`.

- [ ] **Step 1: Write the failing tests**

```ts
// report-tab.test.tsx (fixtureRun from test/fixtures.ts; vi.mock("@/lib/download"))
test("the report tab asks for a run when there is none", async () => {
  const tabs = { tab: "report", setTab: vi.fn() };
  render(withTabs(<ReportTab sources={EMPTY} />, tabs));   // local helper over withStore with a custom tabs value
  expect(screen.getByText("No run to report yet. Run the design in the Workspace tab.")).toBeInTheDocument();
  await user.click(screen.getByRole("button", { name: "Go to Workspace" }));
  expect(tabs.setTab).toHaveBeenCalledWith("workspace");
});
test("the report renders the run with a diagram, three charts and the checks", () => {
  const store = createWorkspaceStore(presetDoc()); const { summary, buckets } = fixtureRun(presetDoc());
  store.getState().loadRun(presetDoc(), summary, buckets, "r1");
  render(withStore(<ReportTab sources={EMPTY} />, store));
  expect(screen.getByRole("heading", { level: 1, name: "naive-checkout · run report" })).toBeInTheDocument();
  expect(screen.getByRole("img", { name: "Design diagram: 5 boxes, 4 links" })).toBeInTheDocument();
  expect(screen.getAllByRole("img", { name: /^(Orders confirmed|Stock left|p99 latency)$/ })).toHaveLength(3);
  expect(screen.getByRole("row", { name: /Oversold FAIL 4/ })).toBeInTheDocument();
});
test("the report describes the run after the design is edited", …); // setRequestField replicas 6 → stale banner; boxes table still "2 × 8 threads"
test("Download Markdown saves the report under a file-safe name", …); // downloadText called with "failcraft-report-naive-checkout-000000000000002a.md", "text/markdown", string starting "# naive-checkout · run report"
test("Print calls window.print", …);
test("an unreadable summary still renders facts and says checks are unavailable", …);
// design-diagram.test.tsx
test("the diagram draws one node per box and one edge per link inside its viewBox", …); // 5 [data-box], 4 [data-link]; every box rect within viewBox bounds
test("boxes missing from the layout get auto-layout positions", …);
```

```ts
// e2e/report.spec.ts
test("the report downloads Markdown that matches the run", async ({ page }) => {
  await page.goto(naive); await runAndWait(page);
  await page.getByRole("tab", { name: "Report" }).click();
  const [download] = await Promise.all([page.waitForEvent("download"), page.getByRole("button", { name: "Download Markdown" }).click()]);
  expect(download.suggestedFilename()).toBe("failcraft-report-naive-checkout-000000000000002a.md");
  const md = readFileSync(await download.path(), "utf8");
  for (const s of ["# naive-checkout · run report", "Exact (modelled)", "```mermaid", "| Oversold | FAIL |", "### Why it oversold", "Alibaba Double 11, 2012", "/sim/flashsale/#d="]) expect(md).toContain(s);
});
test("print styles hide the site chrome and keep the report", async ({ page, browserName }) => {
  await page.goto(naive); await runAndWait(page);
  await page.getByRole("tab", { name: "Report" }).click();
  await page.emulateMedia({ media: "print" });
  await expect(page.locator("header[data-site-chrome]")).toBeHidden();
  await expect(page.getByRole("tablist")).toBeHidden();
  await expect(page.getByRole("button", { name: "Download Markdown" })).toBeHidden();
  await expect(page.getByRole("img", { name: /^Design diagram/ })).toBeVisible();
  if (browserName === "chromium") {
    const pdf = await page.pdf({ format: "A4" });
    expect(pdf.subarray(0, 4).toString()).toBe("%PDF");
    expect(pdf.length).toBeGreaterThan(20_000);
  }
});
```

- [ ] **Step 2: Run the unit tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/report-tab.test.tsx test/design-diagram.test.tsx`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement the diagram, view, tab, wiring, chrome attributes and print styles**

- [ ] **Step 4: Run the web suite, typecheck and lint** (Task 4 Step 4 commands, plus `apps/web/components apps/web/app`). Expected: all pass, exit 0.

- [ ] **Step 5: Build and run the affected e2e specs**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e report workspace visual budget a11y`
Expected: all pass (the PDF check on chromium only; `visual` runs only under `FAILCRAFT_VISUAL=1` and is otherwise skipped). The workspace snapshot must not change: the chrome attributes are invisible on screen.

- [ ] **Step 6: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 8: Embed route, player and iframe snippet

**Files:**
- Create: `apps/web/app/embed/page.tsx`, `apps/web/components/embed/embed-player.tsx`, `apps/web/lib/workspace/embed.ts`, `apps/web/components/workspace/embed-snippet.tsx`, `apps/web/e2e/embed.spec.ts`
- Modify: `apps/web/components/workspace/share-dialog.tsx` (keep `encoded`; mount `EmbedSnippet`), `apps/web/components/workspace/results/stat-cards.tsx` (`ids?`, `className?` props), `apps/web/app/globals.css` (embed rule)
- Test: `apps/web/test/embed.test.ts` (`// @vitest-environment node`), `apps/web/test/embed-player.test.tsx`, `apps/web/test/share-dialog.test.tsx` (one added test)

**Interfaces:**
- Consumes: P3a `parseFragment`, `fragmentFor`, `FragmentState`, `loadFromFragment`, `LoadDeps`, `LoadResult`, `defaultDoc`, `withLayout`, `createWorkspaceStore`, `createRunController`, `usePlaybackClock`, `frontierNs`, `WorkspaceProvider`, `StatCards`, `getEngineClient`, `prefersReducedMotion`, `fmtSeconds`, `CHECK_LABEL`; `SITE_URL`, `WORKSPACE_PATH`.
- Produces:
  - `embed.ts`:
    - `embedState(hash: string, search: string): FragmentState` = `parseFragment(hash.replace(/^#/, "") || search.replace(/^\?/, ""))`.
    - `EMBED_ONLY = "Embeds open presets and share links only."`.
    - `embedLoad(state: FragmentState, deps?: LoadDeps): Promise<LoadResult>`: `run`/`design` → `{ doc: defaultDoc(), autoRun: false, notice: { tone: "error", text: EMBED_ONLY } }` without calling `deps`; `none` → `{ doc: defaultDoc(), autoRun: true }` without calling `deps`; otherwise `loadFromFragment(state, deps)` with `autoRun` forced true when the doc is valid (a preset embed plays on open).
    - `embedHref(state: FragmentState): string` = `WORKSPACE_PATH` + (`fragmentFor(state)` for `share`/`preset`, else `""`).
    - `embedSnippet(encoded: string, name: string): string` =
      `<iframe src="${SITE_URL}/embed/#d=${encoded}" title="${attr(`Failcraft: ${name}`)}" width="100%" height="460" style="border:0;border-radius:12px" loading="lazy"></iframe>` with `attr` escaping `&`, `<`, `>`, `"`, `'`.
  - `app/embed/page.tsx`: server component; `metadata = { ...pageMetadata({ title: "FlashSale player", description: "A minimal Failcraft player for a flash-sale design, for embedding in a post or README.", path: "/embed/" }), robots: { index: false, follow: false } }`; renders `<div id="embed-root"><EmbedPlayer /></div>`. Unlinked, so it stays out of the sitemap and the crawl.
  - `globals.css`: `body:has(#embed-root) [data-site-chrome] { display: none; }` (screen and print).
  - `EmbedPlayer({ client }: { client?: () => EngineClient })` (`"use client"`, default `getEngineClient`): on mount reads `embedState(location.hash, location.search)`, runs `embedLoad`, creates the store with `withLayout(doc)` and a run controller (no `onDone`), shows the notice if any, and if `autoRun` awaits `checkEngine()` then `run()` (an engine failure shows its `reason` in `role="alert"`). Layout in a `bg-bg-100` card filling the frame:
    - header: `h1` (16px semibold) with `doc.name`, a badge "Exact (modelled)", seed in mono, and a link "Open in Failcraft" (`href={embedHref(state)}`, `target="_blank"`, `rel="noopener"`, external icon with sr-only "(opens in a new tab)").
    - `<StatCards ids={["orders", "oversold", "stock_left", "p99"]} className="grid grid-cols-2 gap-3 sm:grid-cols-4" />`.
    - controls: a 40px button whose accessible name is "Pause" while playing and "Play" otherwise (at the end, Play seeks to 0 first); the time readout `"<fmtSeconds(t)> / <fmtSeconds(frontier)>"`; the checks line: `"<n> of <total> checks failing"` with a fail icon, `"All checks pass"` with a pass icon, or `"Running…"`.
    - reduced motion: the controller's default `prefersReducedMotion` already skips autoplay and lands on the final state; nothing else animates.
  - `StatCards({ ids?, className? }: { ids?: StatId[]; className?: string })`: filters `selectStats` to `ids` in that order; `className` replaces the grid classes. Defaults keep today's output exactly.
  - `EmbedSnippet({ encoded, name })`: label "Embed", a read-only `<textarea>` (3 rows, mono) with `embedSnippet(encoded, name)`, "Copy embed code" (same clipboard + fallback pattern as the link), and the note "Embeds load from failcraft.vercel.app and replay with its engine." `ShareDialog` keeps `{ url, encoded }` and renders `EmbedSnippet` below the link only when the link is not too large.

- [ ] **Step 1: Write the failing tests**

```ts
// embed.test.ts
test("embedState reads the fragment, then the query", () => {
  expect(embedState("#preset=01-naive-rmw", "")).toEqual({ kind: "preset", id: "01-naive-rmw" });
  expect(embedState("", "?preset=02-select-for-update&scenario=alibaba-2012-mini")).toEqual({ kind: "preset", id: "02-select-for-update", scenario: "alibaba-2012-mini" });
  expect(embedState("#d=abc", "?preset=x")).toEqual({ kind: "share", payload: "abc" });
});
test("embedLoad refuses saved-run and saved-design ids", async () => {
  const deps = { getRun: vi.fn(), getDesign: vi.fn(), recentDesigns: vi.fn() };
  for (const state of [{ kind: "run", id: "x" }, { kind: "design", id: "y" }] as const) {
    const r = await embedLoad(state, deps);
    expect(r.notice).toEqual({ tone: "error", text: "Embeds open presets and share links only." });
    expect(r.doc.preset).toBe("01-naive-rmw");
  }
  expect([deps.getRun, deps.getDesign, deps.recentDesigns].every((f) => f.mock.calls.length === 0)).toBe(true);
});
test("embedLoad opens the default preset for an empty fragment without touching storage", …); // autoRun true; recentDesigns not called
test("embedLoad plays a preset and reports an unknown one", …); // preset 04 → autoRun true; "nope" → notice 'Unknown preset "nope".'
test("embedHref links back to the workspace with the same state", () =>
  expect(embedHref({ kind: "preset", id: "01-naive-rmw", scenario: "alibaba-2012-mini" })).toBe("/sim/flashsale/#preset=01-naive-rmw&scenario=alibaba-2012-mini"));
test("embedSnippet escapes the title and uses the live site", () => {
  const s = embedSnippet("abc", `a"b<c'd`);
  expect(s).toContain('src="https://failcraft.vercel.app/embed/#d=abc"');
  expect(s).toContain('title="Failcraft: a&quot;b&lt;c&#39;d"');
});
// embed-player.test.tsx (fake client from test/run-controller.test.ts's pattern; history.replaceState to "#preset=01-naive-rmw")
test("the player shows four key metrics", …);             // stat-orders, stat-oversold, stat-stock_left, stat-p99 present; stat-pool_wait absent
test("the player autoplays and pauses", …);               // after updates + done: button "Pause"; click → "Play"
test("the player lands on the final state under reduced motion", …); // matchMedia reduce → after done: "10.000s / 10.000s", button "Play"
test("the player shows the engine error", …);             // info → sims ["toy.single-queue"] → alert "This engine build (v0.1.0) has no FlashSale simulation."
test("the player opens the workspace in a new tab", …);    // link href "/sim/flashsale/#preset=01-naive-rmw", target "_blank"
// share-dialog.test.tsx (added)
test("the share dialog offers an embed snippet with the same payload", …); // textarea value contains "/embed/#d=" + the payload in the share link
```

```ts
// e2e/embed.spec.ts
test("the embed plays a preset with key metrics and no site chrome", async ({ page }) => {
  await page.goto("/embed/#preset=01-naive-rmw");
  await expect(page.locator("[data-site-chrome]").first()).toBeHidden();
  await expect(page.getByTestId("stat-orders-value")).not.toHaveText("—", { timeout: 30_000 });
  await page.getByRole("button", { name: "Pause" }).click();
  await expect(page.getByRole("button", { name: "Play" })).toBeVisible();
});
test("the embed respects reduced motion", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/embed/#preset=01-naive-rmw");
  await expect(page.getByText("10.000s / 10.000s")).toBeVisible({ timeout: 30_000 });
  await expect(page.getByTestId("stat-oversold-value")).toHaveText(/^[1-9]/);
  await expect(page.getByRole("button", { name: "Play" })).toBeVisible();
});
test("the embed works inside an iframe on another origin", async ({ page, baseURL }) => {
  await page.setContent(`<iframe title="player" width="640" height="460" src="${baseURL}/embed/?preset=01-naive-rmw"></iframe>`);
  await expect(page.frameLocator("iframe").getByTestId("stat-orders-value")).not.toHaveText("—", { timeout: 30_000 });
});
test("unsupported embed fragments show a message and the default preset", …); // "/embed/#run=abc" → alert "Embeds open presets and share links only."; h1 "naive-checkout"
test("the share dialog's snippet opens the same design", …); // workspace → Share → read textarea → src with SITE_URL replaced by baseURL → h1 equals the doc name
```

- [ ] **Step 2: Run the unit tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/embed.test.ts test/embed-player.test.tsx test/share-dialog.test.tsx`
Expected: FAIL (modules not found; the new share-dialog test fails).

- [ ] **Step 3: Implement `embed.ts`, the page, the player, the `StatCards` props, the snippet and the CSS rule**

- [ ] **Step 4: Run the web suite, typecheck and lint** (Task 7 Step 4 commands). Expected: all pass, exit 0.

- [ ] **Step 5: Build and run the affected e2e specs**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e embed workspace crawl seo`
Expected: all pass; `crawl` still finds the sitemap equal to the linked pages (`/embed/` is unlinked).

- [ ] **Step 6: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 9: Accessibility, budget, SEO, docs and the full gate

**Files:**
- Modify: `apps/web/e2e/a11y.spec.ts`, `apps/web/e2e/budget.spec.ts`, `apps/web/e2e/seo.spec.ts` (P4/P3a lists; extend, never re-create), `DESIGN.md` (Experiments, Report and print, Embed sections), any component the audit flags (fix in place)

**Interfaces:**
- Consumes: everything above; P4's axe bar (tags `wcag2a, wcag2aa, wcag21a, wcag21aa, wcag22aa`, no violations of any impact, exactly one `h1`, chromium only).
- Produces: no new code interfaces.
  - `budget.spec.ts`: add `"/embed/"` to `paths`.
  - `a11y.spec.ts`: three tests in P3a's workspace style — the Experiments tab after a finished 4-point sweep, the Report tab after a run, and `/embed/#preset=01-naive-rmw` after its first bucket — each with exactly one `h1`.
  - `seo.spec.ts`: `test("the embed player is not indexed", …)` asserting `meta[name="robots"]` content `/noindex/` on `/embed/`, and that `/sitemap.xml` does not list it.
  - `DESIGN.md`: Experiments (forms by parameter type, metric chips, results table as the accessible view), Report (sections, print tokens, `data-site-chrome`, `break-inside-avoid`), Embed (`#embed-root` rule, snippet origin, "P11 security headers must leave `/embed/` frameable").

- [ ] **Step 1: Write the failing tests**

```ts
// a11y.spec.ts
test("experiments tab has no WCAG A/AA violations after a sweep", async ({ page }) => {
  await page.goto(naive);
  await page.getByRole("tab", { name: "Experiments" }).click();
  await page.getByRole("button", { name: "Add parameter" }).click();
  await page.getByLabel("Parameter 1").selectOption("box:checkout:replicas");
  await page.getByRole("button", { name: "Run sweep" }).click();
  await expect(page.getByRole("status")).toContainText("Sweep finished", { timeout: 60_000 });
  const { violations } = await new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"]).analyze();
  expect(violations.map((v) => `${v.id}: ${v.nodes.length}`)).toEqual([]);
  await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
});
test("report tab has no WCAG A/AA violations after a run", …);
test("embed player has no WCAG A/AA violations", …);
// seo.spec.ts
test("the embed player is not indexed", async ({ page, request }) => {
  await page.goto("/embed/");
  await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /noindex/);
  expect(await (await request.get("/sitemap.xml")).text()).not.toContain("/embed/");
});
```

- [ ] **Step 2: Build and run the new specs; fix what they find**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e a11y seo budget`
Expected: the new tests pass, or fail only on real findings, which you fix in the owning component (never by excluding a rule). `/embed/` is within 300 KB.

- [ ] **Step 3: Audit with the `web-design-guidelines` skill** over `components/charts`, `components/workspace/{experiments,report}`, `components/embed`, `embed-snippet.tsx`; fix every finding that applies; list the rest with a reason in the report. Then write the `DESIGN.md` sections.

- [ ] **Step 4: Run the full gate in an exclusive window** (no other task in any lane in flight)

Run: `PATH=/opt/homebrew/bin:$PATH make ci`
Expected: exit 0 — `cargo fmt`/`clippy` clean, schema check unchanged, every Rust, wasm and JS test passes, typecheck and lint clean, every Playwright spec passes on three browsers. Then `git status --short testdata schema/generated` prints nothing (no golden or schema changed). If a Go step fails for reasons outside P10, report it; do not fix Go code.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

## Self-review

**1. Spec coverage.**

| Spec requirement | Task |
|---|---|
| §8.6 Experiments: one or two parameters and ranges | 2 (fields), 4 (ranges, grid), 5 (UI) |
| … N points in parallel workers (`navigator.hardwareConcurrency`) | 4 (`poolSize`, `runPoints`), 5 |
| … chart the chosen metrics (dataviz) | 1, 5 (small multiples, one axis) |
| … export CSV | 4 (`toCsv`), 5 (button, e2e) |
| … use the modelled engines | D8; caption labels; `parseDoc` unchanged |
| §6.2 step 6 "pods, retry policy, pool size" | 2: `replicas`, `retry.backoff` (union), `retry.max_attempts`, `pool_size` |
| §8.6 Reports: Markdown export | 6, 7 |
| … PDF via print-to-PDF with print styles | 7 (`@media print`, e2e PDF) |
| … scenario, diagram (SVG), metrics, charts, checks, causal events, sources | 3 (model), 6 (Markdown, Mermaid per D3), 7 (SVG view) |
| §6.4 / §8.6 Embed: `/embed?...` minimal player, play/pause, key metrics | 8 (D4: query and fragment) |
| … respects `prefers-reduced-motion` | 8 (unit + e2e) |
| §6.2 step 7 "embed a mini player" (snippet) | 8 (`EmbedSnippet`) |
| §5 / §8.6 static only | Global Constraints; no request-time code anywhere |
| §8.4 no SharedArrayBuffer (embeds) | Global Constraints; workers use message passing only |
| §4 labels of origin | 3, 5, 8 |
| §5 determinism | 2, 4, 5 e2e |
| §8.4 bundle | 5, 7 lazy tabs; 9 budget on `/embed/` |
| §8.6 accessibility | 1, 5, 7, 8, 9 |
| §10 links carry no secrets | 6 (`reproduceBase`), 8 (snippet uses the share payload only) |

No gaps. "Repeat N" belongs to real mode (Out of scope).

**2. Step scan.** Every code step names the file and signatures and pins the spec's values (`MAX_POINTS`, messages, tokens, file names); the only bodies given are the `seqStep` formula and the axis value formulas, which the tests alone do not fix. No "TBD" or "handle edge cases".

**3. Type consistency.** `SweepField`, `AxisValue`, `applyField`, `SWEEP_METRICS`, `SweepMetricId`, `pointMetrics`, `fmtMetric`, `fmtAxisValue` (Task 2) are used unchanged in Tasks 4–5. `Axis`, `AxisDraft`, `Point`, `PointResult`, `RangeSpec` (Task 4) match Task 5's store. `ReportModel`/`buildReport` (Task 3) match Tasks 6–7. `ReportSources`, `SourceLink`, `reportSources`, `toReportSources`, `reproduceBase` (Task 6) match Task 7. `newEngineClient` (Task 4) is used in Task 5. `StatCards({ ids, className })` and `embedState`/`embedLoad`/`embedHref`/`embedSnippet` are defined and used in Task 8 only.

**4. Review Focus.** Five lines above plus the Report states; each has named tests in its owning task.

**5. Proportion.** About 99 KB for nine tasks (P3a: 138 KB for 15). The code blocks are test assertions, not implementations. Most of the length is the Contracts and Global Constraints, which the executors need because P3b and the Rust lane share the tree.

## Execution handoff

Plan complete and saved to `docs/superpowers/plans/2026-11-30-failcraft-p10-experiments-reports-embeds.md`. The owner has already chosen subagent-driven execution through the lane workflows; run it after the P3b gate, following Parallel groups G1–G4.
