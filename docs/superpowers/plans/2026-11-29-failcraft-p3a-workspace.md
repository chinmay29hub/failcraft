# Failcraft P3a: Workspace UI — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Ship the FlashSale workspace at `/sim/flashsale/`: edit a design of smart boxes, run it in the browser engine, scrub the recorded run, see the stat cards, correctness checks and "Why it oversold", save designs and runs locally, and share the exact setup as a link.

**Architecture:**

- One statically exported client page per simulation. All workspace state comes from the URL fragment (`#preset=<id>&scenario=<id>`, the deep link P4's story and preset pages already build (ruling P4-17); `#d=…`, `#design=…`, `#run=…`) or IndexedDB. Nothing touches a server.
- The workspace document is a `RunRequest` plus box layout. A run sends exactly that request. The UI derives everything else (nodes, stats, markers) with pure functions.
- `@failcraft/sim-flashsale-ui` (new, React-free, at `sims/flashsale/ui` per spec §8.2) holds the FlashSale knowledge: catalogue, typed-role table, capability matrix, validation mirror, presets, inspector hints and metric selectors. `apps/web` renders it generically: a JSON-Schema-driven inspector and a React Flow canvas.
- Heavy code loads lazily: React Flow with the canvas, Dexie on first storage call. P4's budget spec (`apps/web/e2e/budget.spec.ts`) holds first-load JS at 300 KB gzipped or less.

**Tech stack:**

| Area | Tools |
|---|---|
| Existing (P1, P4) | Next.js 16 static export · React 19 · Tailwind CSS 4 · shadcn/ui (Radix, via the `radix-ui` package) · Vitest 5 (`apps/web/vitest.config.mts`) · Playwright 1.65 · `@axe-core/playwright` 4 · `@failcraft/engine-client` · `@failcraft/schema-ts` (with the FlashSale types) |
| Added | `@xyflow/react` 12 (canvas) · `zustand` 5 (UI store) · `dexie` 4 (IndexedDB) · `@cfworker/json-schema` 4 (schema validation without `eval`, so a strict CSP stays possible; MIT) · `cmdk` 1 via the shadcn `command` component |
| Added (dev) | `@testing-library/react` 16 · `@testing-library/user-event` 14 · `@testing-library/jest-dom` 6 · `jsdom` · `@vitejs/plugin-react` · `fake-indexeddb` 6 |

Pick the latest release within each listed major. Check API details with `PATH=/opt/homebrew/bin:$PATH npx ctx7@latest docs <id> "<question>"` before using them (React Flow: `/websites/reactflow_dev`; Dexie: `/dexie/dexie.js`).

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md): §6.2, §6.4, §7.3–7.7, §8.4–8.6, §9. Approved look: [`docs/mockups/workspace-v2.html`](../../mockups/workspace-v2.html) and [`DESIGN.md`](../../../DESIGN.md). Data model: [P2a brief](2026-11-29-failcraft-p2a-architecture-brief.md). Roadmap: [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md).

## Scope: P3a and P3b

**P3a (this plan) ships on its own:** the workspace route and tabs; the canvas (React Flow HTML nodes, typed links, add-box menu, connect and delete with typed-role feedback, auto layout, zoom); the schema-driven inspector and scenario panel; run controls, engine badge and seed; live stat cards; timeline playback and scrubbing with violation markers; the checks panel; "Why it oversold"; IndexedDB designs (autosave) and runs; share links; the **Runs** tab. Experiments, Compare, Calibration and Report are stub tabs.

**P3b (next plan):**
- **Compare** tab: 2–4 runs, uPlot overlays, metric and check diffs, seed and scenario mismatch warnings.
- **PixiJS request tokens:** needs engine-side sampled token positions and the reserved `frames` message (transferable `ArrayBuffer`s). P2a emits neither.
- Design and run **file export/import**, validated against the schema (spec §8.5, §10).
- Design library management (rename, delete).

Without tokens, P3a's canvas shows live node metrics and red failing paths instead. Every number is still real.

The mockup inspector's **Faults** switches come with P2c's role-targeted fault timeline. The inspector is schema-driven, so the new fields render as soon as the schema has them, and the hints test (Task 8) forces their copy. Top-bar links such as Changelog belong to P4.

## Execution gates

Reconciled on 2026-11-30 against the landed code: P1 with the fix wave, the engine-client hardening (T0), P4 (complete in `apps/web`) and P2a Tasks 0–5. The rulings (P3a-2 to P3a-11) are in the ledger.

| Gate | Needs | Tasks |
|---|---|---|
| **A — start now** | Landed today: P1 + fix wave + T0; P4 in `apps/web`; P2a Tasks 1–2 (`schema/generated/flashsale-{params,summary}.schema.json` and the FlashSale types in `@failcraft/schema-ts`) | 1, 2, 3, 4 |
| **B** | P2a Task 12: `testdata/flashsale/presets/*.json` and `testdata/flashsale/scenarios/alibaba-2012-mini.json` | 3b, 5–11 |
| **C** | P2a closed (Task 14 done): sim `"flashsale"` registered and built into wasm (P2a Task 13), and P2a's final `make ci` finished | 4b, 12, 13 |

Order inside P3a (one working tree; see Concurrency under Global Constraints):

- **Gate A:** Tasks 1 and 3 each run `pnpm install`, so they run one after the other (either order). Then Task 2 (`apps/web`) runs beside Task 4 (`sims/flashsale/ui`).
- **Gate B:** 3b → 5 → 6 → 7 → 8 → 9 → 10 → 11, strictly in order (Tasks 5–11 all edit `components/workspace/workspace.tsx`, and each consumes the one before).
- **Gate C:** 4b → 12 → 13. Task 4b can start as soon as Gate C opens and 3b is done, but never beside a task that builds `apps/web` (`make engine-assets` writes `apps/web/public/engine/`).

If a later P2a change renames something below, fix the name in this plan and in the one adapter that uses it (`schema.ts`, `metrics.ts` or `results.ts`), not across the UI.

## Contracts (reconciled 2026-11-30)

**From P1, the fix wave and T0 (verified in the repo):**

- `@failcraft/engine-client`:
  - `createEngineClient(worker: WorkerLike): EngineClient`.
  - `EngineClient`: `info(): Promise<EngineInfo>` (rejects on a protocol mismatch), `run(req, onUpdates: (u: RunUpdate[]) => void): RunHandle`, `dispose()`, `readonly crashed`.
  - `RunHandle { done: Promise<RunSummary>; cancel(): void }`. `cancel()` rejects `done` with `"run cancelled"`.
  - Protocol `ToWorker` = `info | run | cancel`; `FromWorker` = `info | updates | error | fatal | frames` (`frames` is reserved and ignored).
  - Errors: a `Runner` constructor throw (invalid params) reaches `done` as `Error(<the engine's message>)`, unchanged. A trap or a dead worker gives a message starting with `engine crashed: `; a failed wasm boot, `engine failed to load: `.
- `apps/web/lib/engine.ts`: `getEngineClient()` (a fresh worker after a crash). It throws `"engine client is only available in the browser"` where `Worker` is undefined (prerender, jsdom). `ENGINE_VERSION` comes from `lib/engine-version.generated.ts` (gitignored; written by `make engine-assets`; present in the tree today).
- `@failcraft/schema-ts`:
  - `RunRequest { schema_version; sim; engine: "exact" | "flow"; seed: Seed; duration_ms; params: unknown; options?: { bucket_ms?; max_events? } }`. `RunOptions` is not re-exported; use `RunRequest["options"]`.
  - `RunUpdate` = `progress{now_ns, events_processed}` | `metrics{buckets}` | `done{summary}` | `error{message}`.
  - `BucketSnapshot { start_ns; end_ns; counters; gauges; histograms }` and `HistSummary { count; p50_ns; p95_ns; p99_ns; max_ns }`.
  - `RunSummary { engine_version; sim; seed; end_time_ns; events_processed; truncated; result_hash; output_hash; sim_summary: unknown }`.
  - `EngineInfo { engine_version; schema_version; protocol_version; sims }`.
  - `Dist` = `constant{ns}` | `uniform{min_ns, max_ns}` | `exponential{mean_ns}` | `log_normal{median_ns, sigma}`, tagged by `kind`.
- **Metric IDs:** `name{k="v",…}`, labels sorted by key, values not escaped (`engine/core/src/metrics.rs`). Counters and histograms appear in a bucket only when touched; gauges carry over.
- `SCHEMA_VERSION` = 1; seeds are 16 lowercase hex chars; `MAX_DURATION_MS` = 9_007_199_254.

**From P2a (C1–C10, each checked against the landed code or the reconciled P2a plan):**

| # | Contract as it stands | Status | Used in |
|---|---|---|---|
| C1 | Sim id `"flashsale"` (`SIM_ID` in `sims/flashsale/model/src/lib.rs`). `EngineInfo.sims` lists `"toy.single-queue"`, then `"flashsale"` once P2a Task 13 adds the registry row | Id landed; registry row in P2a Task 13 (Gate C). Until then a real engine has no FlashSale and Run stays disabled | 6, 4b, 12 |
| C2 | `schema/generated/flashsale-params.schema.json`: draft 2020-12, `$defs`, root `FlashSaleParams { design, scenario }` with `additionalProperties: false`. **There is no `$defs.BoxConfig`.** `$defs.BoxSpec` is `{ type: "object", properties: { id: { $ref: Ident } }, required: ["id"], oneOf: [five branches] }`; each branch carries `kind` as a `const` and has **no** `additionalProperties` (serde `flatten`), so the schema alone accepts unknown box fields that serde rejects. `PARAMS_SCHEMA` adds `unevaluatedProperties: false` to `$defs.BoxSpec` (ruling P3a-7). String enums are `{ type: "string", enum }`; tagged unions (`StockStrategy`, `Backoff`, `Arrival`, `Dist`) are `oneOf` branches with a `kind` const and `additionalProperties: false`; `Dist` fields are `{ $ref: "#/$defs/Dist" }`; `Sku.per_user_limit` is `type: ["integer", "null"]`; integers carry `format` `uint32`/`uint64` and `minimum: 0` but no `maximum`. `flashsale-summary.schema.json` (lenient output schema) is exported too | Landed (P2a Task 2) | 3, 4, 8 |
| C3 | Types in `@failcraft/schema-ts`: `FlashSaleParams`, `Design { boxes; links }`, `BoxSpec` (= `{ id } & <union tagged by kind>`; **no `BoxConfig` export**, so `BoxKind = BoxSpec["kind"]`), `Link { from; to; role }`, `Role`, `LbAlgorithm`, `PerUserLimitCheck`, `Isolation`, `StockStrategy` (field-less variants stay `{ "kind": "naive_rmw" }` on the wire, P2a-26), `RetryPolicy`, `Backoff`, `Scenario { skus; buyers; payment_window_ms }`, `Sku { id; stock; per_user_limit?: number \| null }`, `BuyersSpec { count; arrival; double_click_prob; double_click_delay; think_time; retry; timeout_ms }` (**`timeout_ms` added by P2a-1**), `Arrival`, `Dist`, `DomainEvent`, `DomainEventKind`, `Check`, `CheckId`, `CheckStatus`, `FlashSaleSummary`, `SkuOutcome`, `AbortReason`, `RejectReason` | Landed (P2a Task 2) | 3–9 |
| C4 | Field names as assumed: `load_balancer.algorithm` ∈ `round_robin \| least_conn \| p2c`; `checkout { replicas, threads_per_replica, pool_size, app_time, idempotency, per_user_limit_check, db_timeout_ms, retry }` with `per_user_limit_check` ∈ `none \| naive \| unique_constraint`; `postgres { isolation, max_connections, cpu_cores, stmt_time, commit_time, strategy }` with isolation ∈ `read_committed \| repeatable_read \| serializable`; `payment { latency, fail_prob, timeout_ms }` | Holds (landed) | 3, 4, 8 |
| C5 | `sim_summary` is a `FlashSaleSummary` = `{ checks: Check[]; witness_events: DomainEvent[]; skus: SkuOutcome[]; latency: HistSummary }`. `Check { id; status: "pass" \| "fail" \| "warn"; value: number; witnesses: number[][]; estimate?: boolean }`: `estimate` arrives with P2a Task 10 (PD3) and is absent or false in the exact engine. Check ids as assumed. Fairness `value` is a fraction in [0, 1]; it never fails and warns below 0.90 (P2a-6). Witness lists appear only on failing or warning checks, at most 100 each. `parseSummary` validates against the generated summary schema (ruling P3a-9) | Types landed; values from P2a Task 10 | 4, 9 |
| C6 | `DomainEvent { id; t_ns; box; buyer; attempt; kind }`; `kind` is tagged by `type` with the twelve variants as assumed (`read{sku,value}`, `write{sku,value}`, `lock_wait{sku}`, `lock_acquire{sku}`, `commit`, `abort{reason}`, `order_created{order}`, `payment_captured`, `payment_failed`, `rejected{reason}`, `restored{sku,value}`, `arrive`). Abort reasons: `serialization_failure, timeout, too_many_clients, unique_violation, optimistic_conflict, payment_timeout`. Rejected reasons: `sold_out, limit_exceeded, error, client_timeout` | Holds (landed types) | 4 |
| C7 | Metric IDs (P2a Task 11 table). Buyers: `requests_total{box,outcome}` (`ok, sold_out, payment_failed, limit_exceeded, error, timeout`), `retries_total{box}`, histogram `latency_ns{box}`. Load balancer: `requests_total{box,outcome="forwarded"}`. Checkout: `requests_total{box,outcome}`, `errors_total{box,code}`, `retries_total{box}`, gauge `queue_depth{box}`, histogram `pool_wait_ns{box}`. Postgres: `requests_total{box,outcome}` (`commit, abort`), `lock_waits_total{box}`, gauges `queue_depth{box}` (CPU run queue), `db_connections{box}`, `cpu_busy{box}`, histogram `lock_wait_ns{box,sku}`. Payment: `requests_total{box,outcome}` (`captured, failed, timeout`). Per SKU: `orders_confirmed_total{sku}`, gauges `stock_remaining{sku}` (row value), `stock_true{sku}` (truth, negative under oversell), `oversold_units{sku}`. Init sets every gauge, so the first bucket carries them | Planned (P2a Task 11); the `metricId` format is verified in `engine/core/src/metrics.rs` | 4 |
| C8 | Box-scoped validation errors start with `"<box-id>: "` (`sims/flashsale/model/src/validate.rs`), e.g. `"checkout: needs exactly one stock_store link"`. Other errors start with `link <from>-><to>: `, `design: `, `scenario: `, `invalid params: ` or `engine must be`. The wasm `Runner` constructor throws the message, and the worker passes it on unchanged | Validation landed (P2a Task 3); thrown by wasm from P2a Task 13 | 3, 6 |
| C9 | Presets `testdata/flashsale/presets/01-naive-rmw.json`, `02-select-for-update.json`, **`03-optimistic-retry.json`** (the content-contract id, P2a-11), `04-conditional-update.json`: each a `Design` with boxes `buyers, lb, checkout, pg, pay` (P2a D14). Scenario `testdata/flashsale/scenarios/alibaba-2012-mini.json` (D13; `undersell-demo.json` also exists and is unused here). P2a's goldens run presets for 60 s; P3a's preset requests keep 10 s for a readable timeline (a different request, each deterministic) | Lands in P2a Task 12 (Gate B) | 3b |
| C10 | `validate.rs` rules, in this order: unique ids; links reference existing boxes; the role table (identical to `ROLE_TABLE` below); exactly one `buyers`; **`buyers` has exactly one outgoing `http` link; every load balancer has at least one outgoing `http` link**; no `http` cycles; **at most 4 load balancers in a chain from the box `buyers` sends to**; every checkout reachable from `buyers` over `http`, with exactly one `stock_store` link and at most one `payment_provider` link. Then value rules (counts > 0, probabilities in [0, 1], `replicas × pool_size ≤ 100000`, `base_ms ≤ cap_ms`, `unique_constraint` needs `per_user_limit: 1` on every SKU, sizes ≤ 2^53 − 1), which the UI leaves to the engine (ruling P3a-8). Ids match `^[a-z][a-z0-9-]{0,31}$` through the schema's `Ident`. Duplicate links are accepted | Landed (P2a Task 3) | 3 |

**From P4 (landed in `apps/web`):**

- `lib/site.ts`: `WORKSPACE_PATH: string | null = null`. Task 11 sets it to `"/sim/flashsale/"`.
- `lib/content/presets.ts`: `PRESETS` (ten entries; 01–04 `available`) and `workspaceHref(id, scenario, path)`, which builds `<path>#preset=<id>[&scenario=<id>]` with `URLSearchParams` (ruling P4-17). Story pages pass the story's `scenario` (`alibaba-2012-mini` or null); the scenario library passes null. The file stays in `apps/web` (ruling P3a-6).
- `components/top-bar.tsx`: sticky, `z-40`, 64px, with a `breadcrumb?: ReactNode` prop rendered right after the brand link. `app/layout.tsx` renders `<TopBar />`, then `<main id="main">` (the page's only `main`), then `SiteFooter`.
- `lib/seo.ts`: `pageMetadata({ title, description, path, image? })`; the root layout's title template appends ` · Failcraft`. `sitemapPaths(...)` feeds `app/sitemap.ts`, and `e2e/crawl.spec.ts` requires the sitemap to equal the set of linked pages.
- `vitest.config.mts` (ruling P4-19): node environment, `include: ["test/**/*.test.ts"]`, alias `@` → `apps/web`. Six P4 test files.
- `e2e/budget.spec.ts`: the 300 KB gzip budget over each listed page's unique scripts (chromium only). `e2e/a11y.spec.ts`: axe on listed pages with tags `wcag2a, wcag2aa, wcag21a, wcag21aa`, no violations of any impact, exactly one `h1` (the whole file skips non-chromium browsers).
- `next.config.mjs` (not `.ts`): `output: "export"`, `trailingSlash`, `transpilePackages: ["@failcraft/engine-client"]`, and `turbopack.root` set to the repo root, so imports from `sims/`, `schema/` and `testdata/` already resolve.
- The Fumadocs `RootProvider` (with its `⌘K`) lives only in `app/docs/layout.tsx`, so the workspace owns `⌘K`.
- `components/ui/` holds only `badge`, `button`, `card` and `tabs`. `app/globals.css` maps only these shadcn names to tokens: `background`, `foreground`, `card`, `card-foreground`, `muted`, `muted-foreground`, `border`, `ring`.

**Produced by P3a for other plans:** the `#topbar-slot` element inside P4's TopBar (Task 1); `WORKSPACE_PATH = "/sim/flashsale/"` and the `#preset=<id>&scenario=<id>` handling P4's links rely on (Task 11); the `@failcraft/sim-flashsale-ui` exports (P3b); the share-link format `#d=` v1. P6a's real-mode `EngineClient` (P6a Task 15) can later plug into `createRunController({ client })` (Task 6) without changes here.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Every task's last step is: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Commands:**
  - Run from the repo root and prefix every JS command (pnpm, node, npx, and `make` targets that run JS) with `PATH=/opt/homebrew/bin:$PATH` (Node 26, pnpm 11.22.0).
  - shadcn components: `cd apps/web && PATH=/opt/homebrew/bin:$PATH pnpm dlx shadcn@latest add <names> --yes`. Never pass `--overwrite`: P1/P4's `button`, `card`, `badge` and `tabs` stay as they are.
  - Until Gate C, gates are scoped (ruling P3a-10): `PATH=/opt/homebrew/bin:$PATH pnpm --filter <package> typecheck` and `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check <your paths>` replace the root `pnpm typecheck` and `pnpm lint`; web e2e runs as `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e <spec names>` (Playwright treats the names as file filters). Only Gate C tasks run `make engine-assets`, `make e2e` or `make ci`: they compile the crates P2a and P6a edit.
  - Biome enforces 100 columns and the code blocks here are not pre-formatted. Run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <the files you changed>` (JSON included) before linting.
  - An RTK hook can condense or rewrite `pnpm` output. If a result is empty, garbled or contradicts the exit code, re-run it as `rtk bypass <cmd>`.
  - Change `pnpm-lock.yaml` only through `pnpm add` or `pnpm install`, and never run two pnpm commands at once. If an install stops on `ERR_PNPM_IGNORED_BUILDS`, add that package to `allowBuilds` in `pnpm-workspace.yaml` as `false` (keep `esbuild: false`) and report it.
- **License:** Apache-2.0 project code; dependencies OSI-licensed (MIT, Apache-2.0, BSD, ISC, MPL-2.0).
- **Static site:** Next.js `output: "export"`, `trailingSlash: true`. No server actions, ISR, middleware or request-time code (ruling P4-1 allows build-time `force-static` handlers; P3a adds none). "Client-only workspace" (spec §8.6).
- **Bundle:** "Initial JS ≤ 300 KB gzipped; engine ≤ 1.5 MB gzipped, loaded when the workspace opens" (§8.4). The gate is P4's `e2e/budget.spec.ts`; Task 1 adds `/sim/flashsale/` to its page list. React Flow (through `next/dynamic`) and Dexie (through `import()`) load lazily; uPlot and PixiJS are not used in P3a.
- **Concurrency (one shared working tree; ruling P3a-10):**
  - P2a owns `schema/`, `engine/`, `sims/flashsale/model/`, `testdata/flashsale/` and `Cargo.*` until its Task 14 is done. P3a only reads them. Never hand-edit `schema/generated/*` or `packages/schema-ts/src/generated.ts`; P2a Task 10 regenerates them (additively, for PD3).
  - P2a Tasks 13 and 14 run `make test|e2e|ci`, which run every JS package's tests, rebuild `apps/web/out` and run every Playwright spec. They start only while no P3a task is in flight, and no P3a task starts while they run. The same holds for P6a Tasks 15 and 17.
  - Gate C tasks (4b, 12, 13) build the wasm and the Rust workspace, so they never overlap P6a Tasks 2–4, which edit `schema/`, `sims/flashsale/model/` and `engine/`.
  - Builds and e2e share `apps/web/.next` and `apps/web/out`: no two tasks build or run e2e at the same time.
  - Shared root files: `pnpm-workspace.yaml` (Task 3), `Makefile` (Task 13; P2a Task 14 and P6a Task 17 also edit it), `DESIGN.md` and `CONTRIBUTING.md` (Tasks 7 and 13; also P2a Task 14 and P6a Task 17). Re-read the file right before editing, make a minimal edit, never rewrite it.
  - P4 files that P3a extends instead of re-creating: `vitest.config.mts`, `components/top-bar.tsx`, `e2e/budget.spec.ts`, `e2e/a11y.spec.ts`, `e2e/seo.spec.ts`, `lib/site.ts`, `lib/seo.ts`, `test/seo.test.ts`, `next.config.mjs`, `app/globals.css`. Keep every change you did not make.
  - P6a Task 15 later adds `apps/web/app/lab/real/page.tsx`, `apps/web/e2e/real.spec.ts`, `packages/engine-client/src/real-client.ts` and an export in `packages/engine-client/package.json`. P3a edits none of these. `/lab/real/` is unlinked and noindex (P4's `app/lab/layout.tsx`), so it stays out of the sitemap, the crawl, and the budget and a11y lists.
- **Determinism:** "the same design, scenario, seed and engine version must give identical results" (§5). The UI never changes engine inputs implicitly: a run sends `doc.request` verbatim; loading validates and never coerces; widgets write a field only when the user edits that field.
- **Share links:** "Design + scenario + seed + engine version, compressed with the browser's built-in `CompressionStream`, base64url, in the URL fragment (never sent to a server). Results are recomputed on open. Designs too large for a URL fall back to 'export file'" (§8.5). Links carry no secrets (§10).
- **Labels of origin:** "Every number must show where it came from: exact (modelled), estimated (flow) or measured (real)" (§4). P3a runs `engine: "exact"` only and says so.
- **Look:** mockup v2 and `DESIGN.md`: dark only; accent `#22d3ee` for action, selection and live; red, green and amber only for fail, pass and warn, always with text or an icon; base text 14/20; page title 32/40 −1.28px; stat values 32/40; buttons 40px (sm 32px), 6px radius; cards and nodes 12px radius; borders as `box-shadow: 0 0 0 1px`; text ≥ 12px; Geist Mono with `tabular-nums` for changing numbers. Only token colour utilities exist (`--color-*: initial`). Restyle every shadcn-generated component with the tokens: only the semantic names `globals.css` maps exist (see Contracts, From P4), so classes such as `bg-popover`, `bg-primary` or `border-input` emit nothing.
- **Accessibility:** "keyboard-operable workspace, visible focus, text labels on status (not colour alone), reduced motion" (§8.6). Build components per the `building-components` skill; audit with the `web-design-guidelines` skill (Task 13).
- **Charts:** stat cards follow the `dataviz` stat-tile contract (label, value, optional context). No other charts in P3a.
- **Copy:** sentence case; numbers with `en-US` grouping; negative numbers use U+2212 (`−4`); times as seconds with 3 decimals (`3.204s`), event times with 6 (`2.401203s`).
- **Browsers:** latest two versions of Chrome, Edge, Firefox and Safari; Playwright runs Chromium, Firefox and WebKit against the static export.

## Review Focus

1. **Damaged or hostile share links** (`#d=` truncated, not base64url, a decompression bomb, valid JSON of the wrong shape, a newer `v`, unknown fields on a box) and **deep links with an unknown `#preset=` or `&scenario=` id**: show one clear message, load the default preset (or the preset with the default scenario), never crash, never autosave. Tests: Task 2 (`decodeShare rejects …`), Task 3 (`validateParams rejects an unknown field on a box`), Task 11 (`an unknown scenario …`), Task 12 (`damaged share link …`).
2. **Editing during or after a run:** results stay tied to the request that produced them, are marked stale once the request differs, and Run sends the new request. Cancel mid-run leaves the store consistent. Tests: Task 5 (`results become stale …`), Task 6 (`cancel mid-run …`).
3. **Numeric edge cases** (empty, negative, `1.5` in an integer field, above u32, ms with more than 6 decimals, above 2^53): the field shows an error and nothing is committed; untouched fields are never rewritten. Tests: Task 8 (`NumberField rejects …`, `parseMsToNs …`).
4. **Deleting connected or special boxes** (a box with links, the selected box, the only buyers box): links go with it, selection and focus clear, validation names the problem, Run is blocked with the reason. Tests: Task 5 (`removeBox drops links …`), Task 12 (`invalid design blocks Run …`).
5. **IndexedDB unavailable or failing** (private mode, blocked, quota): the workspace still works, one notice shows, no unhandled rejection. Test: Task 10 (`storage unavailable …`).

A sixth case: an engine build **without** the `flashsale` sim, or a worker crash mid-run, disables Run with the reason or shows an error, and the next Run recovers. Test: Task 6.

---

## File map

```
pnpm-workspace.yaml                         # + "sims/*/ui" (Task 3)
Makefile                                    # + visual, visual-update (Task 13)
sims/flashsale/ui/                          # @failcraft/sim-flashsale-ui (pure TS, no React)
  package.json  tsconfig.json
  src/index.ts        # re-exports
  src/schema.ts       # PARAMS_SCHEMA (+ BoxSpec unevaluatedProperties), SUMMARY_SCHEMA, boxBranch(), validateParams()
  src/catalogue.ts    # kinds: label, icon, category, single
  src/roles.ts        # role table, canConnect(), ROLE_LABEL
  src/capabilities.ts # store kind → strategies, isolation levels
  src/validate.ts     # validateDesign(): the TS mirror of the P2a graph rules
  src/layout.ts       # autoLayout()
  src/format.ts       # number, ms and seconds formatting
  src/presets.ts      # PRESETS, SCENARIOS, DEFAULT_SCENARIO, DEFAULT_SEED, presetRequest(), newBox()   (Task 3b)
  src/metrics.ts      # metricId(), selectStats(), nodeLines(), TARGETS
  src/results.ts      # parseSummary(), checks, witness groups, markers, eventView(), eventRows()
  src/hints.ts        # inspector labels, help, widgets, variant defaults   (Task 8)
  test/*.test.ts  test/fixtures.ts  test/validation-vectors.json  test/wasm.ts (Task 4b)
apps/web/
  vitest.config.mts (P4; extended)  test/setup.ts  test/*.test.ts(x)
  app/sim/flashsale/page.tsx
  components/top-bar.tsx                    # P4; + #topbar-slot around the breadcrumb prop
  components/ui/{dialog,command,dropdown-menu,popover,switch}.tsx   # shadcn add
  components/workspace/
    workspace.tsx  workspace-provider.tsx  title-row.tsx  seed-control.tsx
    share-dialog.tsx  breadcrumb.tsx  runs-tab.tsx  stub-tab.tsx
    canvas/canvas.tsx  canvas/flow-model.ts  canvas/smart-box-node.tsx  canvas/add-box-menu.tsx
    inspector/inspector.tsx  inspector/schema-field.tsx  inspector/widgets.tsx
    inspector/dist-field.tsx  inspector/connections.tsx
    results/stat-cards.tsx  results/timeline.tsx  results/checks-panel.tsx  results/events-panel.tsx
  lib/use-media.ts
  lib/workspace/doc.ts  fragment.ts  share.ts  store.ts  playback.ts  run-controller.ts  units.ts
  lib/workspace/storage.ts  autosave.ts  load.ts
  lib/site.ts  lib/seo.ts  test/seo.test.ts # P4; WORKSPACE_PATH and the sitemap entry (Task 11)
  e2e/workspace.spec.ts  e2e/helpers.ts  e2e/visual.spec.ts           # new
  e2e/budget.spec.ts  e2e/a11y.spec.ts  e2e/seo.spec.ts               # P4; P3a adds its route to their lists
DESIGN.md  CONTRIBUTING.md                  # workspace components; sim UI package; make visual
```

No sim registry, plugin interface or `[sim]` route segment: the page imports the FlashSale package directly. Extract a shared interface when a second simulation lands.

---

### Task 1: Unit-test setup, workspace route shell and budget entry (Gate A: start now)

**Files:**
- Create: `apps/web/test/setup.ts`, `apps/web/app/sim/flashsale/page.tsx`, `apps/web/components/workspace/workspace.tsx`, `apps/web/components/workspace/stub-tab.tsx`, `apps/web/e2e/workspace.spec.ts`
- Modify: `apps/web/vitest.config.mts` (P4's, ruling P4-19), `apps/web/package.json` (dev deps), `apps/web/components/top-bar.tsx` (slot), `apps/web/e2e/budget.spec.ts` and `apps/web/e2e/seo.spec.ts` (P4's page lists)
- Test: `apps/web/test/workspace-shell.test.tsx`

No bundle script, no `bundle` package script and no `Makefile` change: P4's `e2e/budget.spec.ts` already gzips each listed page's unique scripts against the 300 KB budget (ruling P3a-3).

**Interfaces:**
- Consumes: `components/ui/tabs.tsx`, `components/top-bar.tsx`, `pageMetadata` from `lib/seo.ts`.
- Produces:
  - `vitest.config.mts` keeps P4's alias and adds `plugins: [react()]` (`@vitejs/plugin-react`), `environment: "jsdom"`, `include: ["test/**/*.test.{ts,tsx}"]` and `setupFiles: ["test/setup.ts"]`. `pnpm --filter @failcraft/web test` stays `vitest run`. P4's six test files must still pass under jsdom; if one fails only because of jsdom, add `// @vitest-environment node` as its first line and change nothing else in it.
  - `test/setup.ts` imports `@testing-library/jest-dom/vitest` and `fake-indexeddb/auto`, calls `cleanup` after each test, stubs `window.matchMedia` (default: `min-width` queries match, `prefers-reduced-motion: reduce` does not; tests override it), and installs React Flow's documented jsdom shims (`ResizeObserver`, `DOMMatrixReadOnly`, `offsetWidth/Height`, `SVGElement.getBBox`; reactflow.dev/learn/advanced-use/testing). Guard the DOM stubs with `typeof window !== "undefined"`, so files that opt into the node environment still load the setup.
  - `Workspace` (`"use client"`): Radix tabs **Workspace · Experiments · Compare · Runs · Calibration · Report**, with Workspace selected. Holds `tab` state and exposes `setTab` to children through `WorkspaceTabsContext` (`{ tab: TabId; setTab(t: TabId): void }`, `TabId = "workspace" | "experiments" | "compare" | "runs" | "calibration" | "report"`). The Workspace panel is a placeholder `<div data-testid="workspace-panel" />` for later tasks.
  - `StubTab({ title, description })`: an `h2` with the title, the description, and "Not available yet." Descriptions:
    - Experiments: "Sweep one or two parameters across a range and chart the results."
    - Compare: "Put two to four runs side by side, run with the same seed."
    - Calibration: "Tune the model from real measurements and see predicted vs measured."
    - Report: "Export the scenario, diagram, metrics, checks and causal events."
  - `/sim/flashsale/` page: a server component that exports `metadata = pageMetadata({ title: "FlashSale workspace", description: "Edit a flash-sale checkout design, run it in your browser and see exactly where it oversells.", path: "/sim/flashsale/" })` and renders `<Workspace />`. The root title template turns the title into "FlashSale workspace · Failcraft"; do not append the suffix yourself. The page renders no `<main>` (the root layout's `<main id="main">` is the only one) and keeps P4's `SiteFooter`, because the workspace page scrolls. `Workspace` draws the tab bar full width (mockup `.tabs`) and puts each panel inside `mx-auto max-w-[1440px] px-8 pt-10 pb-20` (mockup `.page`).
  - TopBar slot: replace `{breadcrumb}` (right after the brand link) with `<div id="topbar-slot" className="flex min-w-0 items-center gap-1">{breadcrumb}</div>`, so P4's `breadcrumb` prop keeps working. Task 10 portals the breadcrumb into it.
  - `e2e/budget.spec.ts`: add `"/sim/flashsale/"` to `paths`. `e2e/seo.spec.ts`: add `["/sim/flashsale/", /^FlashSale workspace · Failcraft$/, "/og.png"]` to `cases`. The route stays unlinked and out of the sitemap until Task 11, because P4's crawl spec requires the sitemap to equal the linked pages.

- [ ] **Step 1: Write the failing tests**

```ts
// test/workspace-shell.test.tsx
test("workspace tabs render with Workspace selected and arrow keys move between tabs", async () => {
  render(<Workspace />);
  const tabs = screen.getAllByRole("tab");
  expect(tabs.map((t) => t.textContent)).toEqual(["Workspace", "Experiments", "Compare", "Runs", "Calibration", "Report"]);
  expect(screen.getByRole("tab", { name: "Workspace" })).toHaveAttribute("aria-selected", "true");
  await user.click(tabs[0]); await user.keyboard("{ArrowRight}");
  expect(screen.getByRole("tab", { name: "Experiments" })).toHaveAttribute("aria-selected", "true");
  expect(screen.getByText("Not available yet.")).toBeVisible();
});
```

```ts
// e2e/workspace.spec.ts (the slot is checked here: rendering TopBar in jsdom needs the App Router)
test("workspace route renders tabs and the top-bar slot", async ({ page }) => {
  await page.goto("/sim/flashsale/");
  await expect(page.getByRole("tab", { name: "Workspace" })).toHaveAttribute("aria-selected", "true");
  await expect(page.locator("#topbar-slot")).toHaveCount(1);
  await page.getByRole("tab", { name: "Compare" }).click();
  await expect(page.getByText("Not available yet.")).toBeVisible();
});
```

- [ ] **Step 2: Install the dev deps, extend the Vitest config, and confirm the new test fails**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web add -D jsdom @vitejs/plugin-react @testing-library/react@^16 @testing-library/user-event@^14 @testing-library/jest-dom@^6 fake-indexeddb@^6` (Vitest 5 is already installed by P4). Then write `test/setup.ts`, extend `vitest.config.mts` as above, and run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test`.
Expected: FAIL only in `workspace-shell.test.tsx` (it cannot import `Workspace`); P4's six files pass.

- [ ] **Step 3: Implement the slot, page, `Workspace` and `StubTab`, and add the route to P4's budget and SEO lists**

- [ ] **Step 4: Run the unit tests, typecheck and lint**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web`
Expected: every test file passes (P4's six plus `workspace-shell.test.tsx`); typecheck and lint exit 0.

- [ ] **Step 5: Build and run the affected e2e specs**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e workspace budget seo crawl`
Expected: all pass on chromium, firefox and webkit (budget, seo and crawl run once, on chromium); `/sim/flashsale/` is within 300 KB. Do not run `make e2e` here: it rebuilds the wasm from crates P2a is still editing (ruling P3a-10).

- [ ] **Step 6: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 2: Workspace document, fragment and share-link codec (Gate A: after Task 1)

**Files:**
- Create: `apps/web/lib/workspace/doc.ts`, `apps/web/lib/workspace/fragment.ts`, `apps/web/lib/workspace/share.ts`
- Test: `apps/web/test/doc.test.ts`, `apps/web/test/fragment.test.ts`, `apps/web/test/share.test.ts` (`// @vitest-environment node`)

**Interfaces:**
- Consumes: `RunRequest` from `@failcraft/schema-ts`; P4's `workspaceHref` (tests only).
- Produces:
  - `doc.ts`:
    - `type Layout = Record<string, { x: number; y: number }>`.
    - `interface WorkspaceDoc { v: 1; name: string; preset?: string; request: RunRequest; layout: Layout }`. The request is the exact run input; `layout` and `name` never reach the engine.
    - `toRunRequest(doc): RunRequest` returns `structuredClone(doc.request)`.
    - `canonical(v: unknown): string`: JSON with object keys sorted recursively.
    - `sameInputs(a: RunRequest, b: RunRequest): boolean` = `canonical(a) === canonical(b)`.
    - `parseDoc(v: unknown, validateParams: (p: unknown) => string | null): WorkspaceDoc`. It throws `DocError` (a subclass of `Error`) whose message names the bad field. Checks: no unknown keys at the doc and request levels; `v === 1`; `name` is a string of 1–200 chars; `preset` (optional) matches `^[A-Za-z0-9_-]{1,64}$`; `request.schema_version === 1`; `sim` is a string; `engine === "exact"`; `seed` matches `^[0-9a-f]{16}$`; `duration_ms` is an integer in [1, 9_007_199_254]; `options.bucket_ms` and `options.max_events` are positive integers (both required); `validateParams(request.params)` returns null; every layout value is `{ x, y }` with finite numbers. It never fills in or fixes a value.
  - `fragment.ts`:
    - `type FragmentState = { kind: "share"; payload: string } | { kind: "run"; id: string } | { kind: "design"; id: string } | { kind: "preset"; id: string; scenario?: string } | { kind: "none" }`.
    - `parseFragment(hash: string): FragmentState` accepts the hash with or without the leading `#` and parses it with `URLSearchParams`. Precedence: `d` > `run` > `design` > `preset`. `scenario` is read only together with `preset`: that is P4's deep link `#preset=<id>&scenario=<id>` (ruling P4-17). Ids and the scenario must match `^[A-Za-z0-9_-]{1,64}$` and payloads `^[A-Za-z0-9_-]+$`; otherwise the result is `none`.
    - `fragmentFor(s: Exclude<FragmentState, { kind: "none" }>): string` returns `#d=…`, `#run=…`, `#design=…` or `#preset=…[&scenario=…]`, built with `URLSearchParams` in that key order: the same string P4's `workspaceHref` puts after the `#`.
    - Build the codec on `Response`/`ReadableStream` (`new Response(bytes).body.pipeThrough(…)`), not `Blob.stream()`: Task 11's dialog test runs it under jsdom, whose `Blob` has no `stream()`.
  - `share.ts`:
    - Constants: `SHARE_VERSION = 1`, `MAX_SHARE_URL = 8192`, `MAX_DECODED_BYTES = 1_048_576`.
    - `interface SharePayload { v: 1; engine_version: string; doc: WorkspaceDoc }`.
    - `class ShareError extends Error { code: "malformed" | "too_large" | "unsupported_version" | "invalid" }`.
    - `encodeShare(p): Promise<string>`: JSON, then `CompressionStream("deflate-raw")`, then base64url without padding. Encode via `btoa` over 0x8000-byte chunks.
    - `decodeShare(s, validateParams): Promise<SharePayload>`. Reject a bad alphabet as `malformed`. Stream through `DecompressionStream("deflate-raw")`, counting bytes, and abort as `too_large` past `MAX_DECODED_BYTES`. A stream, UTF-8 (`TextDecoder` with `fatal: true`) or JSON failure is `malformed`. `v > 1` is `unsupported_version`. Any other shape problem, including `parseDoc` errors, is `invalid`, with the `DocError` message.
    - `shareUrl(base: string, encoded: string): string` returns `${base}#d=${encoded}`.

- [ ] **Step 1: Write the failing tests**

```ts
// share.test.ts
const ok = () => null;
test("encodeShare/decodeShare round-trips a doc exactly", async () => {
  const p = { v: 1, engine_version: "0.1.0", doc: sampleDoc({ seed: "ffffffffffffffff", params: { p: 0.07 } }) };
  expect(await decodeShare(await encodeShare(p), ok)).toEqual(p);
});
test("encoded payload is base64url without padding", async () =>
  expect(await encodeShare(payload)).toMatch(/^[A-Za-z0-9_-]+$/));
test("decodeShare rejects text that is not base64url", async () =>
  await expect(decodeShare("ab+/=", ok)).rejects.toMatchObject({ code: "malformed" }));
test("decodeShare rejects truncated payloads", async () => {
  const s = await encodeShare(payload);
  await expect(decodeShare(s.slice(0, s.length >> 1), ok)).rejects.toMatchObject({ code: "malformed" });
});
test("decodeShare rejects a decompression bomb", async () =>
  await expect(decodeShare(await deflateB64(" ".repeat(2_000_000)), ok)).rejects.toMatchObject({ code: "too_large" }));
test("decodeShare rejects a newer version", async () =>
  await expect(decodeShare(await encodeShare({ ...payload, v: 2 } as never), ok)).rejects.toMatchObject({ code: "unsupported_version" }));
test("decodeShare rejects a wrong shape and names the field", async () => {
  const bad = { ...payload, doc: { ...payload.doc, request: { ...payload.doc.request, seed: "XYZ" } } };
  await expect(decodeShare(await encodeShare(bad), ok)).rejects.toMatchObject({ code: "invalid", message: expect.stringContaining("seed") });
});
test("decodeShare reports the params validator's message", async () =>
  await expect(decodeShare(await encodeShare(payload), () => "design: boxes is required")).rejects.toMatchObject({ code: "invalid", message: expect.stringContaining("boxes is required") }));
test("shareUrl puts the payload in the fragment", () =>
  expect(shareUrl("https://failcraft.dev/sim/flashsale/", "abc")).toBe("https://failcraft.dev/sim/flashsale/#d=abc"));
// doc.test.ts
test("toRunRequest returns an equal but detached copy", …);   // toEqual, not.toBe, mutation does not leak
test("sameInputs ignores key order", …);
test("parseDoc rejects unknown fields and never fills defaults", …); // extra `foo` → DocError /foo/; missing options → DocError /options/
// fragment.test.ts
test("parseFragment prefers d, then run, then design, then preset", () =>
  expect(parseFragment("#preset=a&design=b&run=c&d=xyz")).toEqual({ kind: "share", payload: "xyz" }));
test("parseFragment ignores malformed ids", () => expect(parseFragment("#design=../x")).toEqual({ kind: "none" }));
test("fragmentFor round-trips", …);
test("P4's deep link parses and fragmentFor rebuilds it", () => {
  const href = workspaceHref("01-naive-rmw", "alibaba-2012-mini", "/sim/flashsale/") as string;
  const state = { kind: "preset", id: "01-naive-rmw", scenario: "alibaba-2012-mini" } as const;
  expect(parseFragment(new URL(href, "https://x").hash)).toEqual(state);
  expect(fragmentFor(state)).toBe(href.slice(href.indexOf("#")));
});
```

`sampleDoc`, `payload` and `deflateB64` are local helpers in the test files.

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/doc.test.ts test/fragment.test.ts test/share.test.ts`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement `doc.ts`, `fragment.ts` and `share.ts` with the signatures above**

- [ ] **Step 4: Run the tests, typecheck and lint**

Run: the same command, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web/lib/workspace apps/web/test`. Expected: `Test Files  3 passed`; typecheck and lint exit 0.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 3: FlashSale UI package: schema, catalogue labels, typed roles, capabilities, validation, layout (Gate A: start now)

Everything here builds on the schema and types P2a has already landed. Test cases come from a fixture, not from the preset files, so the task does not wait for P2a Task 12 (ruling P3a-2). Presets, defaults and `newBox` are Task 3b; the engine conformance test is Task 4b.

**Files:**
- Create: `sims/flashsale/ui/package.json` (`@failcraft/sim-flashsale-ui`, `"type": "module"`, exports `./src/index.ts`, scripts `test` = `vitest run` and `typecheck` = `tsc --noEmit`; deps `@failcraft/schema-ts: workspace:*`, `@cfworker/json-schema@^4`; dev deps `vitest@^5.1.2`, `typescript@^5.9.3`, `@types/node@^22.12.0`), `sims/flashsale/ui/tsconfig.json` (as `packages/engine-client`, plus `resolveJsonModule`), `src/index.ts`, `src/schema.ts`, `src/catalogue.ts`, `src/roles.ts`, `src/capabilities.ts`, `src/validate.ts`, `src/layout.ts`, `src/format.ts`, `test/fixtures.ts`, `test/validation-vectors.json`
- Modify: `pnpm-workspace.yaml` (add `"sims/*/ui"`). `apps/web` starts depending on the package in Task 5.
- Test: `sims/flashsale/ui/test/{schema,catalogue,roles,validate,layout,format}.test.ts`

**Interfaces:**
- Consumes: the generated schemas (C2), imported as JSON from `../../../../schema/generated/flashsale-params.schema.json` and `…/flashsale-summary.schema.json`; the types (C3). Nothing from `testdata/flashsale/` yet.
- Produces (the `src/` modules are re-exported from `src/index.ts`; the `test/` helpers are not):
  - `test/fixtures.ts`: `sampleParams(): FlashSaleParams` returns a fresh copy of the design and scenario in `PRESET_SHAPE` (`schema/src/flashsale/mod.rs` tests). P2a's own validation tests accept that shape, and its boxes `buyers`, `lb`, `checkout`, `pg` and `pay` use the ids P2a's presets use (D14). Tasks 3 and 4 build every test case from it.
  - `schema.ts`:
    - `type JsonSchema = Record<string, unknown>`.
    - `PARAMS_SCHEMA: JsonSchema` is a deep copy of the generated params schema with one addition: `$defs.BoxSpec.unevaluatedProperties = false`. `BoxSpec` flattens its `kind` union, so no branch carries `additionalProperties: false`, and without this the schema accepts unknown box fields that serde rejects (ruling P3a-7). `@cfworker/json-schema` 4 counts the properties of the matching `oneOf` branch as evaluated, so `id` and the branch fields still pass.
    - `SUMMARY_SCHEMA: JsonSchema` is the generated summary schema, unchanged (Task 4 validates run results with it).
    - `resolve(node: JsonSchema): JsonSchema` follows `#/$defs/…` refs against `PARAMS_SCHEMA` until there is none.
    - `boxKinds(): BoxKind[]` lists the kinds in schema order: `$defs.BoxSpec.oneOf[i].properties.kind.const` (there is no `$defs.BoxConfig`).
    - `boxBranch(kind): JsonSchema` returns that branch. It holds every box field except `id`, which sits on `BoxSpec` itself.
    - `validateParams(p: unknown): string | null` uses `new Validator(PARAMS_SCHEMA, "2020-12")` from `@cfworker/json-schema` and returns the first error as `"<instanceLocation>: <error>"`.
  - `catalogue.ts`:
    - `type BoxKind = BoxSpec["kind"]` (`@failcraft/schema-ts` exports no `BoxConfig`); `type BoxOf<K extends BoxKind> = Extract<BoxSpec, { kind: K }>`.
    - `interface KindMeta { label: string; icon: string; category: "Traffic" | "Services" | "Data"; single: boolean }`.
    - `CATALOGUE: Record<BoxKind, KindMeta>` with labels and icons from the mockup: buyers "Buyers" `B` Traffic single; load_balancer "Load balancer" `L` Traffic; checkout "Checkout" `C` Services; postgres "Postgres" `P` Data; payment "Payment" `$` Services.
    - Defaults for new boxes come from preset 04 in Task 3b (`boxDefaults`, `newBox`).
  - `roles.ts`:
    - `ROLE_TABLE: readonly (readonly [BoxKind, Role, BoxKind])[]` = buyers→http→load_balancer, buyers→http→checkout, load_balancer→http→load_balancer, load_balancer→http→checkout, checkout→stock_store→postgres, checkout→payment_provider→payment.
    - `ROLE_LABEL: Record<Role, string>` = `{ http: "HTTP", stock_store: "stock store", payment_provider: "payment provider" }`.
    - `inferRole(from: BoxKind, to: BoxKind): Role | null`.
    - `linkKey(l: { from: string; to: string }): string` returns `${from}->${to}`.
    - `type ConnectResult = { ok: true; role: Role } | { ok: false; reason: string }`.
    - `canConnect(d: Design, from: string, to: string): ConnectResult` returns the first failing reason, in this order, with this exact copy:
      1. `"A box can't connect to itself."`
      2. `"Unknown box."`
      3. `"<from> is already connected to <to>."`
      4. `"<From label> can't connect to <To label>. <From label> connects to: <allowed target labels, joined by ", ">."` or, for a sink, `"<From label> has no outgoing links."`
      5. `"<from> already has an HTTP link (<existing>)."` when `from` is the buyers box (P2a: buyers needs exactly one `http` link).
      6. `"<from> already has a stock store (<existing>)."`
      7. `"<from> already has a payment provider (<existing>)."`
      8. `"That link would create a cycle."`
  - `capabilities.ts`:
    - `STORE_CAPABILITIES = { postgres: { strategies: ["naive_rmw", "select_for_update", "optimistic", "conditional_update"], isolations: ["read_committed", "repeatable_read", "serializable"] } }`.
    - `supportedStrategies(kind: BoxKind): string[]` and `supportedIsolations(kind)` return `[]` for a non-store.
    - `STRATEGY_LABEL: Record<string, string>` = `{ naive_rmw: "Naive read-modify-write", select_for_update: "SELECT … FOR UPDATE", optimistic: "Optimistic version + retries", conditional_update: "Conditional UPDATE" }`.
  - `validate.ts`:
    - `interface Issue { box?: string; message: string }`.
    - `validateDesign(d: Design): Issue[]` mirrors the graph rules of C10 and returns every issue it finds. Box-scoped messages start with `"<id>: "` (C8). Value rules (counts > 0, probabilities, pool cap, `unique_constraint` with a per-user limit of 1) are not mirrored: the engine reports them at Run with the box id, and `errorBox` selects that box (ruling P3a-8). Messages:
      - `"The design needs exactly one buyers box."`
      - `"<id>: duplicate box id."`
      - `"<id>: box ids use lowercase letters, digits and dashes (max 32)."`
      - `"Link <from> → <to>: unknown box."`
      - `"<from>: can't send <role> to <to> (<to kind>)."`
      - `"<id>: needs exactly one HTTP link."` (the buyers box)
      - `"<id>: needs at least one HTTP target."` (a load balancer)
      - `"The design has a cycle."`
      - `"<id>: more than 4 load balancers in a chain."`: `<id>` is the box buyers sends to; count the load balancers on the longest `http` path from it, as `validate.rs` does. Run this rule only when there is no cycle.
      - `"<id>: needs exactly one stock store link."`
      - `"<id>: has more than one payment provider."`
      - `"<id>: not reachable from buyers over HTTP."`
      - `"<id>: strategy <s> not supported by <kind>"` and `"<id>: isolation <x> not supported by <kind>"` (P2a's wording)
  - `format.ts`. Integer arithmetic only, no float artifacts:
    - `fmtCount(n)`: `en-US` grouping below 100,000, otherwise compact with one decimal (`1.2M`); negatives use `−`.
    - `fmtDuration(ns)`: under 1 ms `0.42ms` (2 decimals); under 1 s whole ms (`840ms`); otherwise one-decimal seconds (`2.1s`).
    - `fmtSeconds(ns, digits: 3 | 6)` truncates: `3.204s`, `2.401203s`.
  - `layout.ts`: `autoLayout(d: Design): Record<string, { x: number; y: number }>`:
    - A box with no incoming link is layer 0. Otherwise its layer is 1 + the max layer of its sources (longest path). Relax at most `boxes.length` times, so a cycle cannot loop forever.
    - `x = 40 + layer × 280`. Within a layer, order boxes by their position in `d.boxes`; `y = 40 + row × 200`.
  - `test/validation-vectors.json` (in the package, not in P2a's `testdata/flashsale/`): `{ "cases": [{ "name": string, "design": Design, "ok": boolean, "message"?: string }] }`. Build every case from `sampleParams().design`, and format the file with `biome check --write`:

    | name | ok | message |
    |---|---|---|
    | `sample` | true | — |
    | `lb-chain` (buyers → lb → lb2 → checkout) | true | — |
    | `no-buyers` (the buyers box and its link removed) | false | `exactly one buyers box` |
    | `two-buyers` | false | `exactly one buyers box` |
    | `buyers-two-http-links` (+ buyers → checkout) | false | `exactly one HTTP link` |
    | `lb-without-target` (lb → checkout removed) | false | `at least one HTTP target` |
    | `lb-chain-of-five` (buyers → lb → lb2 → lb3 → lb4 → lb5 → checkout) | false | `more than 4 load balancers` |
    | `checkout-without-stock-store` | false | `stock store` |
    | `buyers-to-postgres-http` | false | `can't send http` |
    | `duplicate-id` | false | `duplicate box id` |
    | `cycle-between-lbs` | false | `cycle` |
    | `unreachable-checkout` | false | `not reachable` |
    | `two-payment-links` | false | `more than one payment provider` |

- [ ] **Step 1: Write the failing tests**

```ts
// `sample` = sampleParams(); its box ids are buyers, lb, checkout, pg, pay.
test("validateParams accepts the sample params", () => expect(validateParams(sampleParams())).toBeNull());
test("validateParams rejects an unknown field on a box", () => {   // needs BoxSpec's unevaluatedProperties (P3a-7)
  const p = sampleParams(); (p.design.boxes[2] as Record<string, unknown>).bogus = 1;
  expect(validateParams(p)).not.toBeNull();
});
test("every engine box kind has catalogue metadata", () =>
  expect(new Set(boxKinds())).toEqual(new Set(Object.keys(CATALOGUE))));
test("format helpers", () => {
  expect([fmtCount(1233), fmtCount(-4), fmtCount(1_234_567)]).toEqual(["1,233", "−4", "1.2M"]);
  expect([fmtDuration(840e6), fmtDuration(2.1e9), fmtDuration(420_000)]).toEqual(["840ms", "2.1s", "0.42ms"]);
  expect([fmtSeconds(3_204_999_999, 3), fmtSeconds(2_401_203_000, 6)]).toEqual(["3.204s", "2.401203s"]);
});
test("each (from, to) kind pair has at most one role", …);
test("canConnect explains a disallowed link", () =>
  expect(canConnect(sample.design, "buyers", "pg")).toEqual({ ok: false,
    reason: "Buyers can't connect to Postgres. Buyers connects to: Load balancer, Checkout." }));
test("canConnect refuses a second HTTP link from buyers", () =>
  expect(canConnect(sample.design, "buyers", "checkout")).toEqual({ ok: false, reason: "buyers already has an HTTP link (lb)." }));
test("canConnect infers payment_provider and rejects a second stock store and a cycle", …);
test("validateDesign agrees with every vector", () => {
  for (const c of vectors.cases) {
    const issues = validateDesign(c.design);
    expect(issues.length === 0, c.name).toBe(c.ok);
    if (!c.ok) expect(issues.map((i) => i.message).join("\n"), c.name).toContain(c.message);
  }
});
test("autoLayout places boxes by longest path and is deterministic", () => {
  const l = autoLayout(sample.design);
  expect(l.buyers).toEqual({ x: 40, y: 40 });
  expect(l.checkout.x).toBe(40 + 2 * 280);
  expect(autoLayout(sample.design)).toEqual(l);
});
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm install && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement the package modules with the signatures above, then write and format the vectors file**

- [ ] **Step 4: Run the tests, typecheck and lint**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui`
Expected: all pass. If a verdict looks wrong, `sims/flashsale/model/src/validate.rs` decides; Task 4b checks every vector against the engine.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 3b: Presets, scenarios and new-box defaults (Gate B: after P2a Task 12)

**Files:**
- Create: `sims/flashsale/ui/src/presets.ts`
- Modify: `sims/flashsale/ui/src/index.ts`
- Test: `sims/flashsale/ui/test/presets.test.ts`

**Interfaces:**
- Consumes: `testdata/flashsale/presets/{01-naive-rmw,02-select-for-update,03-optimistic-retry,04-conditional-update}.json` and `testdata/flashsale/scenarios/alibaba-2012-mini.json`, imported as JSON (C9); `validateParams`, `boxKinds`, `fmtCount`.
- Produces (re-exported from `src/index.ts`):
  - Constants: `SIM_ID = "flashsale"`, `DEFAULT_SEED = "000000000000002a"`, `DEFAULT_DURATION_MS = 10_000`, `RUN_OPTIONS = { bucket_ms: 100, max_events: 50_000_000 }`.
  - `DEFAULT_SCENARIO: Scenario` (alibaba-2012-mini). `SCENARIOS: Record<string, Scenario> = { "alibaba-2012-mini": DEFAULT_SCENARIO }`: the ids a P4 deep link may carry in `&scenario=` (scenario file stems; the stories use only this one today).
  - `interface Preset { id: string; name: string; story: string; design: Design }`. `PRESETS` holds four entries, in this order. The ids are the content contract's, which P4's links and P2a's files use (rulings P2a-11, P3a-6):

    | id | name | story |
    |---|---|---|
    | `01-naive-rmw` | `naive-checkout` | "Checkout reads stock, subtracts one, and writes it back: the same mistake that oversold Alibaba's 2012 sale." |
    | `02-select-for-update` | `select-for-update` | "Checkout locks the stock row with SELECT … FOR UPDATE. Nothing oversells, but every buyer queues on one row lock." |
    | `03-optimistic-retry` | `optimistic-retries` | "Checkout writes only if the row version is unchanged and retries when it loses the race. Correct, until the retries pile up." |
    | `04-conditional-update` | `conditional-update` | "One atomic UPDATE … WHERE stock >= 1 takes a unit or reports sold out. The simplest correct baseline." |

  - `presetRequest(id: string, scenario: Scenario = DEFAULT_SCENARIO): RunRequest | undefined` builds `{ schema_version: 1, sim: SIM_ID, engine: "exact", seed: DEFAULT_SEED, duration_ms: DEFAULT_DURATION_MS, params: { design, scenario }, options: RUN_OPTIONS }`, deep-copied and byte-identical to the files.
  - `lede(s: Scenario, presetId?: string): string` returns `"<count> buyers race for <stock> units."` (counts via `fmtCount`), then the preset's story when there is one.
  - `boxDefaults(kind: BoxKind): Record<string, unknown>`: **not typed in by hand**. It is the config (minus `id`) of the first box of that kind in preset `04-conditional-update`, so no number is invented. `buyers` gets `{}`.
  - `newBox(kind, taken: ReadonlySet<string>): BoxSpec` uses id `${kind.replaceAll("_", "-")}-${n}` with the smallest free `n ≥ 1` and a deep copy of `boxDefaults(kind)`.

- [ ] **Step 1: Write the failing tests**

```ts
test("validateParams accepts every preset with the default scenario", () => {
  for (const p of PRESETS) expect(validateParams({ design: p.design, scenario: DEFAULT_SCENARIO }), p.id).toBeNull();
});
test("every box kind's defaults validate", () => {
  for (const k of boxKinds())
    expect(validateParams({ design: { boxes: [newBox(k, new Set())], links: [] }, scenario: DEFAULT_SCENARIO }), k).toBeNull();
});
test("newBox picks the smallest free id", () => {
  expect(newBox("postgres", new Set(["postgres-1"])).id).toBe("postgres-2");
  expect(newBox("load_balancer", new Set()).id).toBe("load-balancer-1");
});
test("presetRequest is byte-identical to the preset files", () => {
  for (const [id, file] of presetFiles)   // [id, parsed testdata JSON] for all four
    expect(canonical(presetRequest(id)?.params), id).toBe(canonical({ design: file, scenario: scenarioFile }));
});
test("lede counts buyers and stock, then tells the story", () =>
  expect(lede(DEFAULT_SCENARIO, "01-naive-rmw")).toMatch(/^2,000 buyers race for 500 units\. Checkout reads stock/));
```

(`canonical` is a three-line sorted-keys stringify local to the test; the package must not import from `apps/web`.)

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test`
Expected: FAIL (`presets.ts` not found).

- [ ] **Step 3: Implement `presets.ts` and re-export it**

- [ ] **Step 4: Run the tests, typecheck and lint**

Run: the same command, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui`. Expected: all pass.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 4: Metric selectors and run results (Gate A: after Task 3)

**Files:**
- Create: `sims/flashsale/ui/src/metrics.ts`, `src/results.ts`
- Modify: `sims/flashsale/ui/src/index.ts`
- Test: `sims/flashsale/ui/test/{metrics,results}.test.ts` (the engine contract test is Task 4b)

**Interfaces:**
- Consumes: `BucketSnapshot`, `RunSummary`, the C3/C5 types (`Check`, `CheckId`, `FlashSaleSummary`, `DomainEvent`, `DomainEventKind`), `SUMMARY_SCHEMA`, `ROLE_LABEL`, `STRATEGY_LABEL`, `fmtCount`, `fmtDuration`, `fmtSeconds`; `sampleParams()` in tests. No preset file, so this task runs before P2a Task 12.
- Produces:
  - `metrics.ts`. This is the **only** file that knows metric names (C7):
    - `metricId(name: string, labels?: Record<string, string>): string` mirrors `engine/core/src/metrics.rs`.
    - `TARGETS = { latencyP99Ms: 500, poolWaitP95Ms: 100 }` (the mockup's "target" footnotes).
    - `bucketAt(buckets: BucketSnapshot[], t_ns: number): number` returns the index of the last bucket with `start_ns <= t_ns`, or `-1`.
    - `type StatId = "orders" | "oversold" | "stock_left" | "p99" | "pool_wait" | "rejected"`.
    - `interface Stat { id: StatId; label: string; value: string; foot: string; status: "none" | "ok" | "warn" | "fail" }`.
    - `selectStats(buckets, i, ctx: { params: FlashSaleParams; summary: FlashSaleSummary | null }): Stat[]` returns six stats in mockup order. S = `scenario.skus[0].id`, B = the buyers box id, C = the checkout box ids. With `i = -1`, every value is `"—"` and every status is `none`. Counters and histograms appear in a bucket only when touched; gauges carry over (C7).

      | id | label | value | foot | status |
      |---|---|---|---|---|
      | orders | Orders | Σ₀..ᵢ counter `orders_confirmed_total{sku=S}` | `for <stock> units` | ok |
      | oversold | Oversold | gauge `oversold_units{sku=S}` at i (missing = 0) | `first at <fmtSeconds(firstViolationNs,3)>` or `none so far` | fail if > 0 |
      | stock_left | Stock left | gauge `stock_true{sku=S}` at i | `should never go below 0` | fail if < 0 |
      | p99 | p99 latency | `latency_ns{box=B}.p99_ns` at i (missing → `—`, status `none`) | `target 500ms` | warn if > 500 ms |
      | pool_wait | Pool wait p95 | max over C of `pool_wait_ns{box=c}.p95_ns` at i (none present → `—`, status `none`) | `target 100ms` | warn if > 100 ms |
      | rejected | Rejected | Σ₀..ᵢ counter `requests_total{box=B,outcome="sold_out"}` | `"sold out" responses` | ok |

    - `metricIdsFor(params): { counters: string[]; gauges: string[]; histograms: string[] }` lists every id the selectors read.
    - `type Tone = "default" | "warn" | "fail"`; `interface Line { text: string; tone: Tone }`.
    - `nodeLines(box: BoxSpec, ctx: { params: FlashSaleParams; bucket?: BucketSnapshot; hot: boolean; incomingRoles: Role[] }): Line[]`:
      - buyers: `"<count> · <arrival kind>"`; `"retry: none"` when `max_attempts <= 1`, else `"retry: <backoff kind with _→space> ×<max_attempts>"`.
      - load_balancer: the algorithm (`round robin` / `least-conn` / `power of two`); with a bucket, `"<fmtCount(rps)> req/s"`, where rps = Σ counters with prefix `requests_total{box="<id>",` (P2a emits only `outcome="forwarded"` for a load balancer) ÷ bucket seconds.
      - checkout: `"<replicas> × <threads_per_replica> threads"`, `"pool <pool_size> per replica"`; with a bucket and `queue_depth{box} > 0`, `"<n> queued"` (warn).
      - postgres: the role subtitle (`stock store` when `incomingRoles` has `stock_store`); with a bucket, `"connections <db_connections>/<max_connections>"` (warn when at max) and, when `lock_waits_total{box}` > 0, `"<n> lock waits"` (fail when `hot`); then the strategy label.
      - payment: `"fail <fail_prob×100, up to 2 decimals>% · timeout <timeout_ms>ms"`; `payment provider` when it has that incoming role.
  - `results.ts`. `eventView` is the **only** reader of `DomainEvent.kind` (C6):
    - Use the generated `Check`, `CheckId` and `FlashSaleSummary` from `@failcraft/schema-ts` (C5); define no local copies. `FlashSaleSummary` also carries `skus` and `latency`, which P3a does not read, and `Check.estimate` (from P2a Task 10) is ignored in the exact engine.
    - `parseSummary(v: unknown): FlashSaleSummary | null` validates `v` against `SUMMARY_SCHEMA` with `new Validator(SUMMARY_SCHEMA, "2020-12")` and returns null when it fails (ruling P3a-9). The output schema is lenient, so new optional fields still pass. No hand-written guard.
    - `CHECK_ORDER = ["oversold", "duplicate_orders", "per_user_limit", "fairness", "payment_order_match", "undersold"]`.
    - Copy maps:

      | id | `CHECK_LABEL` | `CHECK_WHY` | `CHECK_TAG` | `CHECK_FIRST` |
      |---|---|---|---|---|
      | oversold | Oversold | Why it oversold | OVERSOLD | first oversell |
      | undersold | Undersold (false sold-out) | Why it sold out early | FALSE SOLD-OUT | first false sold-out |
      | duplicate_orders | Duplicate orders | Why orders were duplicated | DUPLICATE | first duplicate |
      | per_user_limit | Per-user limit | Why the limit broke | OVER LIMIT | first limit breach |
      | payment_order_match | Payment ↔ order match | Why payments and orders disagree | MISMATCH | first mismatch |
      | fairness | Fairness | Why it was unfair | UNFAIR | first unfair win |

    - `checkValue(c)`: fairness as `"<round(value×100)>%"`, everything else as `fmtCount(value)`.
    - `witnessGroups(s, id): DomainEvent[][]` resolves ids, drops missing ones, and sorts groups by their last event's `t_ns`.
    - `interface Marker { t_ns: number; check: CheckId; group: number }`. `violationMarkers(s): Marker[]` returns one marker per group of each **failing** check, at the group's last event, sorted by time, then by `CHECK_ORDER`.
    - `firstViolationNs(s, id): number | null`.
    - `hotBoxes(s): Set<string>` collects the `box` of every event in failing groups.
    - `eventView(e): { op: string; sku?: string; detail: string }` is an exhaustive `switch` over `e.kind.type` (the generated `DomainEventKind` union, with a `never` default), so a new event type fails typecheck after `make schema` instead of rendering blank:

      | type | op | detail |
      |---|---|---|
      | read | READ | `stock = <value>` |
      | write | WRITE | `stock = <value>` |
      | lock_wait | LOCK WAIT | sku |
      | lock_acquire | LOCK | sku |
      | commit | COMMIT | — |
      | abort | ABORT | reason |
      | order_created | ORDER | `order #<order>` |
      | payment_captured | PAID | — |
      | payment_failed | PAY FAIL | — |
      | rejected | REJECT | reason with `_` → space |
      | restored | RESTORE | `stock = <value>` |
      | arrive | ARRIVE | — |

    - `interface EventRow { time: string; req: string; op: string; detail: string; note?: string; violation: boolean }`. `eventRows(group, check): EventRow[]`:
      - `time` = `fmtSeconds(t_ns, 6)`; `req` = `req#<attempt>`.
      - The last row has `violation: true` and appends `" · <CHECK_TAG>"` to its detail.
      - A READ with the same sku and value as an earlier READ in the group gets the note `"same value, <round(Δns/1000)>µs later"`.

- [ ] **Step 1: Write the failing tests** (hand-made buckets; the box ids and `params01` come from `sampleParams()`, which uses preset 01's ids)

```ts
test("metricId sorts labels and omits braces without labels", () => {
  expect(metricId("requests_total", { outcome: "sold_out", box: "buyers" })).toBe('requests_total{box="buyers",outcome="sold_out"}');
  expect(metricId("x")).toBe("x");
});
test("selectStats sums counters up to the playhead", () => {   // orders 200, 250, 54 per bucket
  expect(stat(selectStats(b, 1, ctx), "orders").value).toBe("450");
  expect(stat(selectStats(b, 2, ctx), "orders")).toMatchObject({ value: "504", foot: "for 500 units" });
});
test("selectStats reads gauges at the playhead and flags failures", () => {
  expect(stat(selectStats(b, 2, ctx), "oversold")).toMatchObject({ value: "4", status: "fail", foot: "first at 2.406s" });
  expect(stat(selectStats(b, 2, ctx), "stock_left")).toMatchObject({ value: "−4", status: "fail" });
});
test("p99 warns above the target and pool wait takes the worst checkout", () => {
  expect(stat(s, "p99")).toMatchObject({ value: "840ms", status: "warn", foot: "target 500ms" });
  expect(stat(s, "pool_wait")).toMatchObject({ value: "210ms", status: "warn" });   // checkouts at 120 and 210 ms
});
test("stats before the first bucket show a dash", () =>
  expect(selectStats([], -1, ctx).every((x) => x.value === "—" && x.status === "none")).toBe(true));
test("nodeLines shows live load and saturation", () => {
  expect(nodeLines(lb, { ...c, bucket: bWith('requests_total{box="lb",outcome="forwarded"}', 181) })).toContainEqual({ text: "1,810 req/s", tone: "default" });
  expect(nodeLines(pg, { ...c, bucket: saturated, hot: true })).toEqual(expect.arrayContaining([
    { text: "connections 100/100", tone: "warn" }, { text: "340 lock waits", tone: "fail" }]));
});
test("eventRows marks the violation and notes a repeated read", () => {  // the mockup's four events
  const rows = eventRows(group, "oversold");
  expect(rows[1].note).toBe("same value, 6µs later");
  expect(rows[3]).toMatchObject({ op: "WRITE", detail: "stock = 0 · OVERSOLD", violation: true });
});
test("violationMarkers covers only failing checks, in time order", …);
test("checkValue shows fairness as a percent", () => expect(checkValue(fair71)).toBe("71%"));
test("parseSummary rejects a wrong shape", () => expect(parseSummary({ checks: "x" })).toBeNull());
test("parseSummary accepts a valid summary, with or without PD3's estimate flag", () => {
  const s = summaryFixture();   // local helper: a failing oversold check, its four witness events, skus, latency
  expect(parseSummary(s)).toEqual(s);
  expect(parseSummary({ ...s, checks: [{ ...s.checks[0], estimate: false }] })).not.toBeNull();
});
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement `metrics.ts` and `results.ts` with the signatures above**

- [ ] **Step 4: Run the tests, typecheck and lint**

Run: the same command, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui`. Expected: all pass.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 4b: Engine contract tests (Gate C: after P2a Task 14)

These tests check code that already exists against the real engine, so they may pass on their first run. A failure means a rule or a name drifted (ruling P3a-2).

**Files:**
- Create: `sims/flashsale/ui/test/wasm.ts`, `sims/flashsale/ui/test/conformance.test.ts`, `sims/flashsale/ui/test/contract.test.ts`
- Modify: `sims/flashsale/ui/package.json` (dev dep `@failcraft/engine-wasm: workspace:*`)

**Interfaces:**
- Consumes: the wasm engine with `flashsale` registered (P2a Task 13), built by `make engine-assets`; Task 3's vectors and `validateDesign`; Task 3b's `presetRequest` and `DEFAULT_SCENARIO`; Task 4's `metricIdsFor`, `parseSummary`, `witnessGroups`.
- Produces: `test/wasm.ts`:
  - `loadEngine()` calls `initSync({ module })` once with the bytes of `packages/engine-wasm/pkg/failcraft_engine_wasm_bg.wasm` (the pattern in `packages/engine-wasm/test/determinism.test.ts`) and returns the module.
  - `runToEnd(engine, req): { buckets: BucketSnapshot[]; summary: RunSummary }` steps a `Runner` 100,000 events at a time until done, collects every `metrics` bucket, and frees the runner.

- [ ] **Step 1: Write the tests**

```ts
// conformance.test.ts: the Rust validator agrees with the TS mirror
test("engine accepts exactly the vectors marked ok", () => {
  const { Runner } = loadEngine();
  const base = presetRequest("01-naive-rmw") as RunRequest;
  for (const c of vectors.cases) {
    const build = () => new Runner(JSON.stringify({ ...base, params: { design: c.design, scenario: DEFAULT_SCENARIO } })).free();
    if (c.ok) expect(build, c.name).not.toThrow(); else expect(build, c.name).toThrow();
  }
});
// contract.test.ts: the real engine produces what the UI reads
test("preset 01 output matches every selector", () => {
  const { buckets, summary } = runToEnd(loadEngine(), presetRequest("01-naive-rmw") as RunRequest);
  const s = parseSummary(summary.sim_summary);   // the summary schema also covers every witness event's kind
  expect(s).not.toBeNull();
  const ids = metricIdsFor(params01);
  const seen = (kind: "gauges" | "histograms" | "counters") => new Set(buckets.flatMap((b) => Object.keys(b[kind])));
  for (const id of ids.gauges) expect(seen("gauges"), id).toContain(id);
  for (const id of ids.histograms) expect(seen("histograms"), id).toContain(id);
  for (const id of ids.counters.filter((x) => /orders_confirmed_total|outcome="sold_out"/.test(x)))
    expect(seen("counters"), id).toContain(id);
  expect(s?.checks.find((c) => c.id === "oversold")?.status).toBe("fail");
  expect(witnessGroups(s as FlashSaleSummary, "oversold").length).toBeGreaterThan(0);
});
```

- [ ] **Step 2: Build the engine and run the tests**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm install && PATH=/opt/homebrew/bin:$PATH make engine-assets && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test`
Expected: all pass. If a vector disagrees with the engine, the TS mirror is wrong: fix `validate.ts` or `roles.ts`, never the vector's verdict, and note the `validate.rs` rule you matched. If the contract test fails, reconcile the name in `metrics.ts` or `results.ts` (C5–C7), never in components.

- [ ] **Step 3: Typecheck and lint**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui`. Expected: exit 0.

- [ ] **Step 4: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 5: Workspace store and playback model (Gate B: after Tasks 3b and 4)

**Files:**
- Create: `apps/web/lib/workspace/store.ts`, `apps/web/lib/workspace/playback.ts`, `apps/web/lib/workspace/load.ts`, `apps/web/components/workspace/workspace-provider.tsx`, `apps/web/test/fixtures.ts`
- Modify: `apps/web/package.json` (deps `zustand@^5` and `@failcraft/sim-flashsale-ui: workspace:*`, via `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web add zustand@^5 @failcraft/sim-flashsale-ui@workspace:*`), `apps/web/next.config.mjs` (append `"@failcraft/sim-flashsale-ui"` to `transpilePackages`; `turbopack.root` is already the repo root)
- Test: `apps/web/test/store.test.ts`, `apps/web/test/playback.test.ts`

**Interfaces:**
- Consumes: Task 2 `WorkspaceDoc`, `toRunRequest`, `sameInputs`; Task 3 `canConnect`, `linkKey`, `autoLayout`, `validateDesign`; Task 3b `newBox`, `presetRequest`, `PRESETS`, `DEFAULT_SCENARIO`; Task 4 `parseSummary`, `witnessGroups`, `CHECK_ORDER`; `FlashSaleSummary` and `CheckId` from `@failcraft/schema-ts`.
- Produces:
  - `load.ts`: `docFromPreset(id: string, scenario: Scenario = DEFAULT_SCENARIO): WorkspaceDoc | undefined` = `{ v: 1, name, preset: id, request: presetRequest(id, scenario), layout: autoLayout(design) }`; `defaultDoc()` = preset `01-naive-rmw`; `params(doc): FlashSaleParams` (a typed view of `doc.request.params`).
  - `playback.ts`:
    - `SPEEDS = [0.25, 0.5, 1, 2, 4] as const`; `type Speed = (typeof SPEEDS)[number]`.
    - `frontierNs(buckets): number` (last `end_ns`, else 0).
    - `advance(t_ns, dtMs, speed, frontier): number` = `Math.min(frontier, t_ns + Math.round(dtMs * 1e6 * speed))`.
    - `usePlaybackClock(store)`: a `requestAnimationFrame` loop that calls `tick(dtMs)` while `playback.playing`, and cancels on pause or unmount.
  - `store.ts`. `createWorkspaceStore(doc: WorkspaceDoc): StoreApi<WorkspaceState>` uses `createStore` from `zustand/vanilla`. State and actions:
    - `doc`, `designId?: string`, `dirty: boolean`.
    - `selection: { kind: "box"; id: string } | { kind: "link"; key: string } | null`.
    - `focus: { check: CheckId; group: number } | null`.
    - `notice: { tone: "info" | "error"; text: string } | null`.
    - `run: { status: "idle" | "running" | "done" | "error" | "cancelled"; request?: RunRequest; runId?: string; buckets: BucketSnapshot[]; summary?: RunSummary; parsed: FlashSaleSummary | null; error?: string }`.
    - `playback: { t_ns: number; playing: boolean; speed: Speed }` (default speed 1).
    - Editing actions set `dirty = true`:
      - `addBox(kind, at): string` selects the new box and stores `at` in the layout.
      - `removeBox(id)` drops the box's links, its layout entry and the selection if it pointed there.
      - `connect(from, to): ConnectResult` stores `{ from, to, role }`. On failure it only sets `notice = { tone: "error", text: reason }`.
      - `removeLink(key)`.
      - `setRequestField(path: (string | number)[], value)` is an immutable set rooted at `doc.request`, e.g. `["params", "design", "boxes", 2, "strategy"]` or `["seed"]`.
      - `moveBox(id, pos)` and `autoLayout()` change `layout` only.
    - Other actions do not mark the doc dirty:
      - `loadDoc(doc, opts?: { designId?: string })` resets selection, focus, notice, run, playback and `dirty`.
      - `setDesignId`, `select`, `setFocus`, `setNotice`.
    - Run lifecycle:
      - `runStarted(req, runId)` clears buckets and summary and sets `t_ns = 0`.
      - `runBuckets(bs)` appends.
      - `runDone(summary, opts: { jumpToEnd: boolean })` sets `parsed` and focuses the first failing check (in `CHECK_ORDER`) that has a witness group. With `jumpToEnd` it sets `t_ns` to the frontier and stops playing.
      - `runFailed(message)`.
      - `runCancelled()` keeps buckets and pauses.
      - `loadRun(doc, summary, buckets, runId)` is a stored run: status `done`, `request = doc.request`, `t_ns` = frontier.
      - Every lifecycle action ignores a call whose `runId` is not the current one; `runStarted` sets it.
    - Playback: `play()`; `pause()`; `seek(t_ns)` clamps to [0, frontier]; `setSpeed(s)`; `tick(dtMs)` advances, and stops at the frontier once the run is no longer `running`.
    - Selectors:
      - `isStale(s)` = `s.run.request !== undefined && !sameInputs(s.run.request, toRunRequest(s.doc))`.
      - `designIssues(s): Issue[]` = `validateDesign(params(s.doc).design)`, memoised on `doc`.
  - `workspace-provider.tsx`:
    - `WorkspaceProvider({ store, children })`.
    - `useWorkspace<T>(selector: (s: WorkspaceState) => T): T` uses `useStore` with `useShallow` for object selectors.
    - `useWorkspaceStore(): StoreApi<WorkspaceState>`.
  - `test/fixtures.ts`, shared by every web test:
    - `presetDoc(id = "01-naive-rmw")`.
    - `boxId(doc, kind)`.
    - `withStore(ui: ReactNode, store = createWorkspaceStore(presetDoc())): ReactElement` wraps `ui` in `WorkspaceProvider` and a `WorkspaceTabsContext` with a spy `setTab`.

- [ ] **Step 1: Write the failing tests**

```ts
test("addBox selects the new box and marks the doc dirty", …);
test("removeBox drops links, layout and selection", () => {
  const s = createWorkspaceStore(presetDoc()); const pg = boxId(s.getState().doc, "postgres");
  s.getState().select({ kind: "box", id: pg }); s.getState().removeBox(pg);
  const { doc, selection } = s.getState();
  expect(params(doc).design.links.some((l) => l.to === pg || l.from === pg)).toBe(false);
  expect(doc.layout[pg]).toBeUndefined(); expect(selection).toBeNull();
  expect(designIssues(s.getState()).map((i) => i.message).join()).toContain("stock store");
});
test("connect stores the inferred role", …);   // checkout → new payment box: role payment_provider
test("connect failure sets an error notice and changes nothing", …);
test("setRequestField writes one field immutably", …);   // old doc unchanged; untouched subtrees keep identity
test("actions that do not edit engine inputs keep the run request identical", () => {
  const s = createWorkspaceStore(presetDoc()); const before = canonical(toRunRequest(s.getState().doc));
  const a = s.getState();
  a.select({ kind: "box", id: boxId(a.doc, "postgres") }); a.moveBox(boxId(a.doc, "postgres"), { x: 9, y: 9 });
  a.autoLayout(); a.setFocus(null); a.play(); a.seek(5); a.setSpeed(0.25); a.setNotice(null);
  expect(canonical(toRunRequest(s.getState().doc))).toBe(before);
});
test("results become stale after an engine input changes, not after a move", …);
test("loadDoc resets run, playback, selection and dirty", …);
test("runDone focuses the first failing check with witnesses", …);
test("lifecycle calls for a superseded runId are ignored", …);
// playback.test.ts
test("advance caps at the frontier and scales by speed", () => {
  expect(advance(0, 100, 0.25, 1e12)).toBe(25_000_000);
  expect(advance(900, 100, 4, 1_000)).toBe(1_000);
});
test("tick stops at the end of a finished run but keeps playing while computing", …);
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/store.test.ts test/playback.test.ts`
Expected: FAIL (modules not found).

- [ ] **Step 3: Implement `load.ts`, `playback.ts`, `store.ts`, `workspace-provider.tsx` and `test/fixtures.ts`**

- [ ] **Step 4: Run the tests, typecheck and lint**

Run: the same command, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web`. Expected: `Test Files  2 passed`; typecheck and lint exit 0.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 6: Run controller, title row and run controls (Gate B: after Task 5)

**Files:**
- Create: `apps/web/lib/workspace/run-controller.ts`, `apps/web/lib/use-media.ts`, `apps/web/components/workspace/title-row.tsx`, `apps/web/components/workspace/seed-control.tsx`, `apps/web/components/ui/popover.tsx` (`cd apps/web && PATH=/opt/homebrew/bin:$PATH pnpm dlx shadcn@latest add popover --yes`)
- Modify: `apps/web/components/workspace/workspace.tsx` (create the store from `defaultDoc()`, wrap in `WorkspaceProvider`, mount `TitleRow` above the panel, add the `⌘/Ctrl+Enter` handler, start `usePlaybackClock`)
- Test: `apps/web/test/run-controller.test.ts`, `apps/web/test/title-row.test.tsx`

**Interfaces:**
- Consumes: `EngineClient` (engine-client), `getEngineClient`, Task 5 store, `SIM_ID`, `lede`, `fmtCount`.
- Produces:
  - `use-media.ts`:
    - `useMediaQuery(q: string): boolean` uses `useSyncExternalStore` over `matchMedia`, and returns false during prerender.
    - `prefersReducedMotion(): boolean` is the non-hook form.
  - `run-controller.ts`:
    - `type EngineStatus = { ok: true; version: string } | { ok: false; reason: string } | { ok: "pending" }`.
    - `createRunController(store, deps: { client: () => EngineClient; schedule?: (f: () => void) => void; reducedMotion?: () => boolean; onDone?: (r: { runId: string; doc: WorkspaceDoc; summary: RunSummary; buckets: BucketSnapshot[] }) => void }): { run(): void; cancel(): void; checkEngine(): Promise<EngineStatus> }`. `schedule` defaults to `requestAnimationFrame`.
    - `run()`:
      - If `designIssues` is non-empty, set an error notice with the first message and stop. Ignore the call while a run is `running`.
      - `req = toRunRequest(doc)`; `runId = crypto.randomUUID()`; `runStarted`; `play()` unless reduced motion.
      - `client().run(req, …)` collects `metrics` buckets and flushes them with `runBuckets` **at most once per scheduled frame**.
      - On done: flush, `runDone(summary, { jumpToEnd: reducedMotion() })`, then `onDone`.
      - On rejection: if it is our own cancel, ignore it. Otherwise `runFailed(message)` and, when `errorBox` finds an id, `select` that box.
    - `cancel()` cancels the handle and calls `runCancelled()`.
    - `checkEngine()` calls `client().info()`:
      - `sims` includes `SIM_ID` → ok.
      - Otherwise `"This engine build (v<engine_version>) has no FlashSale simulation."`
      - A rejection, or a synchronous throw from `client()` (as in jsdom, where `Worker` is undefined) → `"Engine failed to start: <message>"`.
    - `errorBox(message, ids): string | undefined` returns the id whose `"<id>: "` prefixes the message (C8).
  - `TitleRow({ controller, onShare })` (mockup title row):
    - `h1` = `doc.name`; the lede = `lede(scenario, doc.preset)`.
    - Badges:
      - Engine: `Running · exact engine` (accent, pulsing dot, with `motion-safe:` animation) while running or playing; `Error · exact engine` (red) on error; otherwise `Exact engine`.
      - `SeedControl`.
      - `Profile: defaults`.
      - `<count> buyers · <stock> stock`.
    - Actions, left to right:
      - Share (outline) calls `onShare`.
      - Compare (outline) and Experiment (outline) call `setTab("compare")` and `setTab("experiments")`.
      - The primary button: **Pause** while playing; **Resume** when paused before the frontier and not stale; otherwise **Run**.
      - **Cancel run** (outline) only while the status is `running`.
    - Run is disabled while the engine is pending ("Starting engine…"), unavailable (the reason), or the design has issues (the first issue). The reason shows in `<p id="run-blocked">`, referenced by `aria-describedby`.
    - Banners above the work card: stale → `role="status"` "Results are from an earlier version of this design. Run again to update them."; error → `role="alert"` with the message, plus a **Show box** button when `errorBox` matched.
  - `SeedControl()`: a mono pill button `seed <16 hex>` that opens a popover. It holds the "Seed" input, **Randomize** (`crypto.getRandomValues`, 16 hex) and **Apply**. Apply calls `setRequestField(["seed"], v)`. A bad value shows "Seed must be 16 lowercase hex characters." and nothing is written.

- [ ] **Step 1: Write the failing tests** (a hand-built fake `EngineClient` whose `run` exposes `emit(batch)`, `finish(summary)` and `fail(message)`; a manual `schedule`)

```ts
test("run sends the document's request verbatim", () => {
  ctl.run(); expect(canonical(fake.lastRequest)).toBe(canonical(toRunRequest(store.getState().doc)));
});
test("updates are batched into one store write per frame", () => {
  fake.emit(metrics(1)); fake.emit(metrics(2)); fake.emit(metrics(3));
  expect(runBuckets).not.toHaveBeenCalled(); frame(); expect(runBuckets).toHaveBeenCalledTimes(1);
  expect(store.getState().run.buckets).toHaveLength(3);
});
test("cancel mid-run keeps received buckets and ignores the late result", () => {
  fake.emit(metrics(1)); frame(); ctl.cancel(); fake.finish(summary);
  expect(store.getState().run).toMatchObject({ status: "cancelled", buckets: [expect.anything()] });
});
test("engine errors select the named box", async () => {   // preset 01's checkout id and the real validate.rs text (C8)
  fake.fail("checkout: needs exactly one stock_store link"); await flush();
  expect(store.getState().selection).toEqual({ kind: "box", id: "checkout" });
});
test("a worker crash surfaces and the next run asks for a fresh client", …); // client() called twice; message starts "engine crashed"
test("reduced motion jumps to the end after a run", …);
test("design issues block the run with the first issue", …);
// title-row.test.tsx
test("an engine without flashsale disables Run with the reason", async () => {
  render(withStore(<TitleRow controller={ctlWith({ sims: ["toy.single-queue"] })} onShare={vi.fn()} />));
  expect(await screen.findByRole("button", { name: "Run" })).toBeDisabled();
  expect(screen.getByText(/has no FlashSale simulation/)).toBeVisible();
});
test("Run becomes Pause while playing and Cancel run shows while computing", …);
test("seed popover rejects a bad seed and writes nothing", …);
test("Ctrl+Enter starts a run", …);   // rendered inside <Workspace> with the fake controller injected
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/run-controller.test.ts test/title-row.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement the controller, hooks, `TitleRow` and `SeedControl`, then mount them in `Workspace`**

`Workspace` accepts an optional `controller` prop for tests; by default it builds one with `client: getEngineClient` (called lazily in effects, never during prerender). `checkEngine()` runs on mount, which loads the engine when the workspace opens (§8.4).

- [ ] **Step 4: Run the tests and confirm they pass**

Run: the same command, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build`.
Expected: all pass, and the build exits 0. This is the first build that imports `@failcraft/sim-flashsale-ui` and its JSON from `schema/` and `testdata/`; P4's `next.config.mjs` already sets `turbopack.root` to the repo root, so no config change is expected. Until Gate C the real engine has no `flashsale` sim, so in a browser Run shows "This engine build (v0.1.0) has no FlashSale simulation."; that is correct.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 7: Diagram canvas (Gate B: after Task 6)

Use the `building-components` skill (accessibility, data attributes for state) for the node, toolbar and menu.

**Files:**
- Create: `apps/web/components/workspace/canvas/flow-model.ts`, `canvas/canvas.tsx` (default export, lazy), `canvas/smart-box-node.tsx`, `canvas/add-box-menu.tsx`, `apps/web/components/ui/{dialog,command}.tsx` (`cd apps/web && PATH=/opt/homebrew/bin:$PATH pnpm dlx shadcn@latest add dialog command --yes`, which brings `cmdk`)
- Modify: `apps/web/package.json` (dep `@xyflow/react@^12`), `apps/web/app/globals.css` (token `--accent-ring: rgba(34,211,238,.12)` and `--color-accent-ring`; the `.fc-edge` and `.fc-edge.hot` stroke rules), `DESIGN.md` (add the `--accent-ring` row), `apps/web/components/workspace/workspace.tsx` (the work card)
- Test: `apps/web/test/flow-model.test.ts`, `apps/web/test/canvas.test.tsx`

**Interfaces:**
- Consumes: the store; `CATALOGUE`, `ROLE_LABEL`, `canConnect`, `linkKey`, `nodeLines`, `bucketAt`, `hotBoxes`; `useMediaQuery`.
- Produces:
  - `flow-model.ts`:
    - `type BoxNodeData = { box: BoxSpec; label: string; icon: string; lines: Line[]; hot: boolean }`.
    - `toNodes(s: { doc; bucket?: BucketSnapshot; hot: Set<string>; selection }): Node<BoxNodeData, "box">[]`: id = box id; position = `layout[id]`; `ariaLabel: "<label> <id>"`; `selected`.
    - `toEdges(design, hot, selection): Edge[]`:
      - `id = linkKey(l)`, `type: "smoothstep"`.
      - `className: "fc-edge" + (hot.has(l.to) ? " hot" : "")`.
      - `ariaLabel: "<from> to <to>, <role label> link"`.
      - `label` (role label) only on the selected edge.
    - `routeNodeChanges(store, changes: NodeChange[])`: `position` with a position → `moveBox`; `remove` → `removeBox`; `select` → `select`. (Named so it is not confused with React Flow's own `applyNodeChanges`; the store, not React Flow, owns nodes.)
    - `routeEdgeChanges(store, changes: EdgeChange[])`: `remove` → `removeLink`; `select` → `select({ kind: "link", key })`.
    - `connectEndNotice(design, from, to, isValid: boolean | null): string | null`: the `canConnect` reason when `isValid === false`, else null.
  - `SmartBoxNode` (memo). The mockup `.node`:
    - Box: 200px wide, min height 136px, `rounded-xl bg-bg-100 p-4 shadow-[var(--line)]`. Selected: `shadow-[0_0_0_1.5px_var(--accent),0_0_0_6px_var(--accent-ring)]`.
    - Title row: a 28px icon square with 7px radius; the label at 15/20, weight 500. A hot box gets a red-tinted icon and a `HOT` tag (mono, 12px, `bg-red-bg text-red`).
    - Lines: mono 13/20; tone `default` = `text-gray-900`, `warn` = `text-amber`, `fail` = `text-red`.
    - Handles: targets on the Left (`l`) and Top (`t`); sources on the Right (`r`) and Bottom (`b`). Hidden when read-only.
    - The node exposes `data-hot`, `data-selected` and `data-testid="node-<id>"`.
  - `Canvas` (default export):
    - Structure: `ReactFlowProvider` › toolbar (60px, hairline bottom) › `<ReactFlow nodeTypes={{ box }} nodesFocusable edgesFocusable deleteKeyCode={["Backspace", "Delete"]} fitView minZoom={0.25} maxZoom={2}>` with `<Background variant="dots" gap={24} size={1} color="var(--gray-300)" />` › a notice region `<p role="status" aria-live="polite">` (bottom-left overlay showing `notice.text`).
    - Handlers: `onNodesChange` → `routeNodeChanges`; `onEdgesChange` → `routeEdgeChanges`; `onConnect` → `connect`; `isValidConnection` → `canConnect(...).ok`; `onConnectEnd` → `connectEndNotice` → `setNotice({ tone: "error", text })`.
    - Toolbar, left to right:
      - **＋ Add smart box** (outline sm, `kbd` `⌘K`, or `Ctrl K` off macOS).
      - **Auto layout** (outline sm).
      - A spacer.
      - The legend: a red dot and "failing path".
      - The zoom group: buttons labelled "Zoom out", "Zoom in" and "Fit view" around the live `<zoom>%`, via `useReactFlow().zoomIn/zoomOut/fitView` and `useViewport()`.
    - Below 768px (`useMediaQuery("(min-width: 768px)")` is false): read-only. Nodes are not draggable or connectable, `deleteKeyCode={null}`, and the edit buttons are hidden. A note says "Editing needs a wider screen. You can still run and inspect."
  - `AddBoxMenu({ open, onOpenChange, onAdd(kind) })`:
    - A dialog with `CommandInput placeholder="Search smart boxes…"`, items grouped by `category`, from `boxKinds()`.
    - **Buyers** is disabled, described "Only one buyers box per design", when the design already has one.
    - A global `⌘K`/`Ctrl+K` listener (with `preventDefault`) opens it.
    - `onAdd` → `addBox(kind, screenToFlowPosition(canvas centre))`.
  - Work card in `Workspace`: `Card` with `mt-8 grid h-[680px] grid-cols-[1fr_384px] overflow-hidden`; below `lg` a single column (canvas 520px tall). The canvas column is `next/dynamic(() => import("./canvas/canvas"), { ssr: false, loading })`, where `loading` renders "Loading canvas…" with `aria-busy`. The right column is an `<aside aria-label="Inspector">` placeholder for Task 8.

- [ ] **Step 1: Write the failing tests**

```ts
test("toNodes maps boxes to positioned, labelled box nodes", () => {
  const n = toNodes({ doc, hot: new Set(), selection: null });
  expect(n.find((x) => x.id === pg)).toMatchObject({ type: "box", position: doc.layout[pg], ariaLabel: `Postgres ${pg}` });
});
test("toEdges marks links into hot boxes and names the role", () => {
  const e = toEdges(params(doc).design, new Set([pg]), null).find((x) => x.target === pg)!;
  expect(e.className).toContain("hot"); expect(e.ariaLabel).toBe(`${co} to ${pg}, stock store link`);
});
test("routeNodeChanges maps remove, position and select", …);   // remove → links gone; position → layout only
test("connectEndNotice explains an invalid drop and stays quiet otherwise", …);
// canvas.test.tsx (React Flow jsdom shims; container 800×600)
test("renders one node per box and one edge per link", async () => {
  render(withStore(<Canvas />));
  await waitFor(() => expect(document.querySelectorAll(".react-flow__edge")).toHaveLength(params(doc).design.links.length));
  expect(document.querySelectorAll(".react-flow__node")).toHaveLength(params(doc).design.boxes.length);
});
test("Add smart box adds the chosen kind and Ctrl+K opens the menu", async () => {
  await user.keyboard("{Control>}k{/Control}");
  await user.click(await screen.findByRole("option", { name: /Load balancer/ }));
  expect(screen.getByTestId("node-load-balancer-1")).toBeInTheDocument();
});
test("buyers is disabled in the menu when the design has one", …);
test("zoom controls have accessible names", …);
test("small screens get a read-only canvas", …);   // matchMedia(min-width: 768px) → false: no "Add smart box", note visible
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/flow-model.test.ts test/canvas.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `flow-model.ts`, `SmartBoxNode`, `AddBoxMenu` and `Canvas`, then mount the work card**

Import `@xyflow/react/dist/base.css` in `canvas.tsx`, so it lands in the lazy chunk. Style nodes with Tailwind and the tokens only.

- [ ] **Step 4: Run the tests and the budget gate**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e budget workspace`
Expected: tests pass; P4's budget spec keeps `/sim/flashsale/` under 300 KB. React Flow must be absent from the page's `<script>` set: it is reached only through the `next/dynamic` import, so it lives in a lazy chunk.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 8: Inspector and scenario panel from JSON Schema (Gate B: after Task 7)

Use the `building-components` skill (controlled inputs, labelled groups, error description) for every widget.

**Files:**
- Create: `sims/flashsale/ui/src/hints.ts`, `apps/web/lib/workspace/units.ts`, `apps/web/components/workspace/inspector/{inspector,schema-field,widgets,dist-field,connections}.tsx`, `apps/web/components/ui/switch.tsx` (`cd apps/web && PATH=/opt/homebrew/bin:$PATH pnpm dlx shadcn@latest add switch --yes`)
- Modify: `sims/flashsale/ui/src/index.ts`, `apps/web/components/workspace/workspace.tsx` (mount `Inspector` in the aside)
- Test: `sims/flashsale/ui/test/hints.test.ts`, `apps/web/test/units.test.ts`, `apps/web/test/inspector.test.tsx`

**Interfaces:**
- Consumes: `boxBranch`, `resolve`, `PARAMS_SCHEMA`, `supportedStrategies`, `supportedIsolations`, `STRATEGY_LABEL`, `CATALOGUE`, `canConnect`, `ROLE_LABEL`, `hotBoxes`; the store.
- Produces:
  - `hints.ts`:
    - `interface FieldHint { label: string; help?: string; widget?: "radio-cards" | "segmented" | "select"; unit?: "ms"; options?: Record<string, { label: string; help?: string }>; variantDefaults?: Record<string, Record<string, unknown>>; hidden?: boolean }`.
    - Hint key spaces: `BOX_HINTS: Record<BoxKind, Record<string, FieldHint>>` (keys are dotted paths inside the box config, e.g. `strategy`, `retry.backoff`); `SCENARIO_HINTS: Record<string, FieldHint>` (keys under `scenario`, e.g. `buyers.count`, `skus.0.stock`); `RUN_HINTS = { duration_ms: { label: "Run length", unit: "ms", help: "Virtual time the engine simulates." } }`.
    - Fields ending in `_ms` default to unit `ms`.
    - Copy:
      - **postgres:**
        - `strategy`: "Inventory strategy", help "How checkout takes one unit of stock.", radio-cards. Options use `STRATEGY_LABEL` with these help lines: naive_rmw "Fast, but oversells under contention"; select_for_update "Correct; buyers queue on one row lock"; optimistic "Correct; retries pile up under contention"; conditional_update "Correct; simplest atomic decrement". `variantDefaults.optimistic = { max_retries: 3 }`.
        - `isolation`: "Isolation level", segmented, labels "Read committed", "Repeatable", "Serializable".
        - `max_connections`: "max_connections", help "Connections above this fail with too_many_clients."
        - `cpu_cores` "CPU cores"; `stmt_time` "Statement time"; `commit_time` "Commit time".
      - **load_balancer:** `algorithm` "Algorithm", segmented: "Round robin", "Least-conn", "Power of two".
      - **checkout:**
        - `replicas` "Replicas"; `threads_per_replica` "Threads per replica"; `pool_size` "DB pool per replica"; `app_time` "App time".
        - `idempotency`: "Idempotency keys", help "Repeats with the same key get the first result."
        - `per_user_limit_check`: "Per-user limit check", segmented: "None", "Naive", "Unique constraint".
        - `db_timeout_ms` "DB timeout"; `retry` "Retries on DB errors".
        - `retry.max_attempts` "Max attempts"; `retry.backoff` "Backoff", select: "None", "Fixed", "Exponential", "Full jitter". `variantDefaults`: fixed `{ ms: 100 }`; exponential and full_jitter `{ base_ms: 50, cap_ms: 2000 }`.
      - **payment:** `latency` "Latency"; `fail_prob` "Failure probability", help "From 0 to 1."; `timeout_ms` "Timeout".
      - **scenario:**
        - `buyers.count` "Buyers".
        - `buyers.arrival`: "Arrival pattern", segmented: "Spike", "Uniform", "Waves". `variantDefaults`: spike `{ window_ms: 2000 }`, uniform `{ window_ms: 10000 }`, waves `{ count: 3, window_ms: 1000, gap_ms: 2000 }`.
        - `buyers.arrival.window_ms` "Window"; `buyers.arrival.count` "Waves"; `buyers.arrival.gap_ms` "Gap".
        - `buyers.double_click_prob` "Double-click probability"; `buyers.double_click_delay` "Double-click delay"; `buyers.think_time` "Think time".
        - `buyers.timeout_ms` "Client timeout", help "How long a buyer waits for a reply before giving up, then retrying if Client retries allow." (field added by P2a-1).
        - `buyers.retry` "Client retries", with nested keys as for checkout.
        - `skus.0.id` hidden; `skus.0.stock` "Stock"; `skus.0.per_user_limit` "Per-user limit"; `payment_window_ms` "Payment window".
  - `units.ts`:
    - `parseMsToNs(text): number | null` accepts `^\d+(\.\d{1,6})?$` and computes `whole × 1_000_000 + fraction padded to 6 digits` with integer arithmetic. It returns null above 2^53 − 1.
    - `formatNsAsMs(ns): string` returns the whole part, plus a trailing-zero-trimmed 6-digit fraction when non-zero.
    - `parseIntField(text, min, max)` and `parseNumberField(text, min?, max?)` return `{ value } | { error }`. Error copy: empty "Enter a value."; non-integer "Whole numbers only."; NaN "Enter a number."; low `Minimum is <min>.`; high `Maximum is <fmtCount(max)>.`
    - Bounds come from the schema `minimum`/`maximum`, else from `format`: `uint32` → 4,294,967,295; `uint64` → 2^53 − 1.
  - `SchemaField({ schema, value, path, hintKey, hints, onChange(path, value), disabled?, filterOptions?(hintKey, options): string[] })`. `path` is rooted at `doc.request`. Dispatch, first match wins:
    1. `{ $ref: "#/$defs/Dist" }` → `DistField`. Check this before resolving, because resolving drops the ref name.
    2. Resolve `$ref`.
    3. A string `enum` (`{ type: "string", enum }`, the generated form) → the hint widget: default segmented when there are ≤ 3 options, else radio-cards.
    4. A `oneOf` whose branches carry a `kind` const → a variant picker plus nested `SchemaField`s for the current variant's other properties. Picking variant `v` writes `{ kind: v, ...variantDefaults[v] }`.
    5. `boolean` → `SwitchField`.
    6. `integer`, or `["integer", "null"]` → `NumberField` (a nullable field adds a "No limit" checkbox that writes `null`).
    7. `number` → `NumberField` (decimal).
    8. `object` → `<fieldset>` with a legend and its properties in schema order.
    9. Anything else → a read-only "Unsupported field". The hints test guarantees P2a never reaches this.

    A current option missing from `filterOptions` still renders, with the error `"<option label> is not supported by <kind label>."`. It is never replaced.
  - `widgets.tsx`:
    - `RadioCards` and `Segmented` use Radix `RadioGroup` (from `radix-ui`) with the mockup's `.radio` and `.seg` styles.
    - `NativeSelect` is a 40px outline `<select>`.
    - `NumberField` keeps local text, commits only a valid parse, and wires `aria-invalid` and `aria-describedby` to the error. A unit suffix goes in mono.
    - `SwitchField` uses the shadcn switch styled as the mockup `.sw` (36×20, accent when on).
  - `DistField({ value, onChange, label, disabled })`:
    - A kind select: "Constant", "Uniform", "Exponential", "Log-normal".
    - ms fields through `units.ts`: constant "Value"; uniform "Min", "Max" (blocked with "Min must not exceed max."); exponential "Mean"; log_normal "Median" plus "Sigma" (≥ 0).
    - Switching the kind starts from the old value's representative r (constant `ns`, uniform `floor((min+max)/2)`, exponential `mean_ns`, log_normal `median_ns`): constant `{ ns: r }`, uniform `{ min_ns: r, max_ns: r }`, exponential `{ mean_ns: r }`, log_normal `{ median_ns: r, sigma: 0.5 }`.
  - `Connections({ boxId })`:
    - Lists outgoing (`→ <to> · <role>`) and incoming (`← <from> · <role>`) links. Each has a Remove button labelled `Remove link <from> to <to>`.
    - A "Connect to" select of the boxes where `canConnect(design, boxId, other).ok`, with option text `<other> (<role label>)`, plus **Add link**. With no candidates: "No valid targets."
    - This is the keyboard path for typed links.
  - `Inspector()`:
    - **Box mode** (a non-buyers box is selected):
      - Header: the label as an `h2` (20/26, weight 600) plus `HOT` when hot. Help: `<role subtitle or category> · smart box`, then the id in mono.
      - Sections (`px-6 py-5`, hairline dividers): one per radio, segmented, union or object field; one "Settings" section for the scalar and `Dist` fields, in schema order; Connections; then a **Delete box** button (outline).
    - **Link mode:** `h2` "Link", `<from> → <to>`, the role label, **Remove link**.
    - **Scenario mode** (no selection, or buyers selected): `h2` "Scenario", help "Demand and stock. Applies to every design." Sections: Buyers (the `buyers.*` fields), Stock (`skus.0.*`), Payment (`payment_window_ms`), Run (`duration_ms` from `RUN_HINTS`).
    - `filterOptions` limits `strategy` to `supportedStrategies(kind)` and `isolation` to `supportedIsolations(kind)`.
    - Every field is disabled when the canvas is read-only.

- [ ] **Step 1: Write the failing tests**

```ts
// hints.test.ts
test("every schema field of every box kind has a hint", …);   // walk boxBranch(kind).properties except kind
test("every scenario field has a hint", …);   // walk $defs.Scenario, BuyersSpec, Sku, RetryPolicy and the Arrival branches (catches buyers.timeout_ms)
test("every enum option and supported strategy has a label", …);
test("every variant with required fields has defaults that validate", …);
// units.test.ts
test("parseMsToNs converts exactly", () =>
  expect(["1.234567", "0.000001", "2100"].map(parseMsToNs)).toEqual([1_234_567, 1, 2_100_000_000]));
test("parseMsToNs rejects", () =>
  expect(["1.2345678", "-1", "1e3", "", " 1", "9007199254.740992"].map(parseMsToNs)).toEqual(Array(6).fill(null)));
test("formatNsAsMs round-trips", () => {
  for (const ns of [0, 1, 999_999, 1_234_567, 2_100_000_000]) expect(parseMsToNs(formatNsAsMs(ns))).toBe(ns);
});
test("parseIntField rejects decimals, negatives and values above u32", …);
// inspector.test.tsx (store from presetDoc(); select the postgres box)
test("postgres offers the supported strategies and a change writes only that field", async () => {
  const before = toRunRequest(store.getState().doc);
  await user.click(screen.getByRole("radio", { name: /Conditional UPDATE/ }));
  const after = toRunRequest(store.getState().doc);
  expect(pgBox(after).strategy).toEqual({ kind: "conditional_update" });
  expect(canonical(withStrategy(after, pgBox(before).strategy))).toBe(canonical(before));
});
test("optimistic reveals Max retries with its default", …);   // { kind: "optimistic", max_retries: 3 }
test("isolation is a labelled segmented radio group", () =>
  expect(screen.getByRole("radiogroup", { name: "Isolation level" })).toBeVisible());
test("NumberField rejects bad input and commits nothing", async () => {
  for (const [text, msg] of [["1.5", "Whole numbers only."], ["-1", "Minimum is"], ["4294967296", "Maximum is 4,294,967,295."]]) {
    await user.clear(replicas); await user.type(replicas, text);
    expect(screen.getByText(new RegExp(msg))).toBeVisible();
    expect(coBox(store).replicas).toBe(originalReplicas);
  }
});
test("Dist editor converts ms exactly", …);   // stmt_time constant "1.234567" → { kind: "constant", ns: 1_234_567 }
test("opening any inspector writes nothing", …);   // select each box, the link and the scenario; request unchanged
test("scenario panel edits buyers and clears the per-user limit", …);   // count 5000; "No limit" → per_user_limit null
test("Connections lists only valid targets and adds a typed link", …);
test("an unsupported current option is shown with an error, not replaced", …);   // filterOptions drops "optimistic" while selected
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run test/hints.test.ts && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/units.test.ts test/inspector.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `hints.ts`, `units.ts`, the widgets, `SchemaField`, `DistField`, `Connections` and `Inspector`; mount the inspector**

- [ ] **Step 4: Run the tests and confirm they pass**

Run: the same commands, then `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web sims/flashsale/ui`. Expected: all pass.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 9: Timeline, stat cards, checks and "Why it oversold" (Gate B: after Task 8)

Follow the `dataviz` stat-tile contract for the cards and the `building-components` skill for the slider, markers and lists.

**Files:**
- Create: `apps/web/components/workspace/results/{stat-cards,timeline,checks-panel,events-panel}.tsx`
- Modify: `apps/web/components/workspace/workspace.tsx` (below the work card: timeline, stat cards, then the lower grid `lg:grid-cols-[1.45fr_1fr] gap-4`), `apps/web/app/globals.css` (range track and thumb styles for `::-webkit-slider-thumb` and `::-moz-range-thumb`), `apps/web/test/fixtures.ts` (adds `fixtureRun`)
- Test: `apps/web/test/results.test.tsx`

**Interfaces:**
- Consumes: `selectStats`, `bucketAt`, `violationMarkers`, `witnessGroups`, `eventRows`, `checkValue`, `CHECK_ORDER`, `CHECK_LABEL`, `CHECK_WHY`, `CHECK_FIRST`, `fmtSeconds`, `SPEEDS`; the store.
- Produces:
  - `fixtureRun(doc): { buckets: BucketSnapshot[]; summary: RunSummary }`: 100 buckets of 100 ms over 10 s with preset-01 metric ids (C7: `orders_confirmed_total{sku="sku-0"}`, `oversold_units{sku="sku-0"}`, `stock_true{sku="sku-0"}`, `latency_ns{box="buyers"}`, `pool_wait_ns{box="checkout"}`, `requests_total{box="buyers",outcome="sold_out"}`). Its `sim_summary` passes `parseSummary` (the generated schema) and has a failing `oversold` (value 4, four witness groups; the first matches the mockup's events, ending at 2.406377 s), a passing `duplicate_orders` (0) and a warning `fairness` (0.71).
  - `StatCards()`: `<section aria-label="Run metrics">`, six cards (`grid-cols-6` at `xl`, 3 at `md`, 2 below). Each card follows the mockup `.stat`:
    - Label 14px `text-gray-900`; value 32/40 semibold `tabular-nums`; foot 13px.
    - `status: "fail"`: `shadow-[0_0_0_1px_var(--red-line)] bg-red-bg`, a red value, a lucide `OctagonX` icon and sr-only "failing".
    - `status: "warn"`: an amber value, `TriangleAlert` and sr-only "warning".
    - Test ids `stat-<id>` and `stat-<id>-value`. Values are read at `bucketAt(buckets, playback.t_ns)`. No `aria-live`: playback would flood screen readers.
  - `Timeline()` (mockup `.timeline` card):
    - **Restart playback** (icon button → `seek(0)`, `play()`); **Play**/**Pause** (icon button); `<select aria-label="Playback speed">` with options `0.25×` to `4×`.
    - The track: a native `<input type="range" aria-label="Playback position">`, `min=0`, `max = duration_ms × 1e6`, `step = bucket_ms × 1e6`, `value = t_ns`, `aria-valuetext = "<t, 3 decimals> s of <end> s"`. The played part is accent, the rest `--gray-300`, the thumb 16px `--gray-1000`. **Space** on the slider toggles playback.
    - One red marker button per `violationMarkers` entry: 3×16px painted, 24px hit area, `left = t / end`, `aria-label = "<CHECK_LABEL> violation at <fmtSeconds(t,3)>"`. Clicking one does `seek(t)`, `pause()` and `setFocus({ check, group })`. The first marker carries the text label `<fmtSeconds(t,3)> · <CHECK_FIRST>`.
    - The time readout: `<b>3.204s</b> / 10.000s`. The controls are disabled before any bucket exists.
  - `ChecksPanel()`:
    - Head: an `h2` "Correctness checks" and a pill "Exact counts".
    - Rows in `CHECK_ORDER` for each check present. Each row is a `<button aria-pressed>` holding a text badge `FAIL`/`PASS`/`WARN` (mono 12px; red, green or amber fill), the `CHECK_LABEL` and the `checkValue`. A check without witnesses gets `aria-disabled`. Clicking a row sets `setFocus({ check, group: 0 })`.
    - Footer: "Exact engine: every count is exact, not an estimate."
    - Before a run: "Run the design to check correctness."
  - `EventsPanel()`:
    - Title (an `h2`): `CHECK_WHY[focus.check]`, or "Causal events" with no focus. A mono pill holds the first event's sku, else its box.
    - Nav: "Violation g of n", with **Previous violation** and **Next violation** buttons.
    - A `<table>` with an sr-only caption and header (Time, Request, Operation, Detail). Rows use the mockup grid `110px 100px 80px 1fr`, 40px tall, mono 13px. The violation row has `bg-red-bg text-red` and its detail ends in the tag text.
    - Empty states: no run → "Run the design to see why checks fail."; nothing failing → "Every check passed. Nothing to explain."

- [ ] **Step 1: Write the failing tests** (store loaded with `presetDoc()` and `fixtureRun`)

```ts
test("stat cards follow the playhead", () => {
  act(() => store.getState().seek(3_200_000_000));
  expect(screen.getByTestId("stat-orders-value")).toHaveTextContent(expectedOrdersAt(32));
  expect(screen.getByTestId("stat-oversold")).toHaveTextContent("failing");
});
test("the slider exposes its position as text and steps one bucket", async () => {
  const s = screen.getByRole("slider", { name: "Playback position" });
  act(() => store.getState().seek(3_200_000_000));
  expect(s).toHaveAttribute("aria-valuetext", "3.200 s of 10.000 s");
  s.focus(); await user.keyboard("{ArrowRight}");
  expect(store.getState().playback.t_ns).toBe(3_300_000_000);
});
test("markers are labelled and focus their violation", async () => {
  await user.click(screen.getByRole("button", { name: "Oversold violation at 2.406s" }));
  expect(store.getState()).toMatchObject({ focus: { check: "oversold", group: 0 }, playback: { t_ns: 2_406_377_000, playing: false } });
  expect(screen.getByText("2.406s · first oversell")).toBeVisible();
});
test("checks list statuses as text", () => {
  expect(screen.getByRole("button", { name: /Oversold/ })).toHaveTextContent(/FAIL.*4/);
  expect(screen.getByRole("button", { name: /Fairness/ })).toHaveTextContent(/WARN.*71%/);
});
test("a failing check shows its witness events with the violation marked", () => {
  const rows = within(screen.getByRole("table")).getAllByRole("row").slice(1);
  expect(rows.map((r) => within(r).getAllByRole("cell")[2].textContent)).toEqual(["READ", "READ", "WRITE", "WRITE"]);
  expect(rows[3]).toHaveTextContent("OVERSOLD");
});
test("the violation navigator moves between groups", …);   // Next → "Violation 2 of 4" and the second group's rows
test("empty states before a run and when everything passes", …);
test("Space on the slider toggles playback", …);
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/results.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement the four components and mount them**

- [ ] **Step 4: Run the tests and confirm they pass**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test`. Expected: all pass.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 10: Persistence, breadcrumb and Runs tab (Gate B: after Task 9)

**Files:**
- Create: `apps/web/lib/workspace/storage.ts`, `apps/web/lib/workspace/autosave.ts`, `apps/web/components/workspace/breadcrumb.tsx`, `apps/web/components/workspace/runs-tab.tsx`, `apps/web/components/ui/dropdown-menu.tsx` (`cd apps/web && PATH=/opt/homebrew/bin:$PATH pnpm dlx shadcn@latest add dropdown-menu --yes`)
- Modify: `apps/web/package.json` (dep `dexie@^4`), `apps/web/components/workspace/workspace.tsx` (mount `Breadcrumb`, `useAutosave`, the Runs tab, and `onDone` → `saveRun`)
- Test: `apps/web/test/storage.test.ts`, `apps/web/test/autosave.test.ts`, `apps/web/test/runs-tab.test.tsx`, `apps/web/test/breadcrumb.test.tsx`

**Interfaces:**
- Consumes: `WorkspaceDoc`, `parseDoc`, `fragmentFor`, `FragmentState`, `SIM_ID`, `PRESETS`, `validateParams`; the store; `fmtCount`.
- Produces:
  - `storage.ts`. Dexie is loaded by `await import("dexie")` inside a memoised `db()`, so it never enters first-load JS:
    - Database `"failcraft"`, version 1: `designs: "id, [sim+updatedAt]"`, `runs: "id, [sim+createdAt]"`.
    - `interface DesignRecord { id: string; sim: string; name: string; doc: WorkspaceDoc; createdAt: number; updatedAt: number }`.
    - `interface RunRecord { id: string; sim: string; name: string; createdAt: number; doc: WorkspaceDoc; summary: RunSummary; buckets: BucketSnapshot[] }`.
    - `class StorageUnavailable extends Error`. Thrown when `indexedDB` is undefined or opening fails.
    - Functions: `saveDesign(r)`, `getDesign(id)`, `recentDesigns(sim, limit = 10)` (newest first), `saveRun(r)` (then prunes to the newest `MAX_RUNS = 50` per sim), `getRun(id)`, `listRuns(sim)` (newest first), `deleteRun(id)`.
  - `autosave.ts`: `useAutosave(store, opts: { delayMs?: number; onUnavailable(message: string): void })`, with a default delay of 500 ms.
    - Saves only while `dirty`, debounced.
    - The first save creates the record with `crypto.randomUUID()`, calls `setDesignId(id)` and `history.replaceState(null, "", fragmentFor({ kind: "design", id }))`. Later saves update the same id.
    - On the first failure it calls `onUnavailable` once and stops saving for the session.
    - The workspace turns that into `notice = { tone: "info", text: "Storage is unavailable, so designs and runs aren't saved: <message>" }`. `saveRun` failures go to the same callback.
  - `Breadcrumb({ onOpen(state: FragmentState) })`:
    - After mount it portals into `#topbar-slot` a `<nav aria-label="Breadcrumb">`: a gray slash, "Flash sale", a slash, then a dropdown trigger showing `doc.name` and a chevron.
    - Menu: group "Presets" (the four presets, with the current one checked); a separator; group "Your designs" (up to 10 `recentDesigns`, each with a relative time from `Intl.RelativeTimeFormat`, or a disabled "No saved designs yet").
    - Items call `onOpen({ kind: "preset" | "design", id })`. `Workspace` sets `location.hash` from it; Task 11 handles the `hashchange`.
  - `RunsTab({ onOpen(runId: string) })`:
    - A table of `listRuns(SIM_ID)` with columns Run (name and relative time), Seed (mono), Checks, Events (`fmtCount`), Result hash (full 16 chars, mono, `data-testid="run-hash"`), Engine.
    - Checks shows `<n> failing` with `OctagonX` in red, `All pass` with `CircleCheck` in green, or `—`.
    - Row actions: **Open**, and **Delete**, which asks `confirm("Delete this run?")` first.
    - Empty: "No runs yet. Run a design in the Workspace tab and it appears here." Unavailable: the storage message.
    - Open → `getRun(id)` → `parseDoc` → `loadRun`, `history.replaceState` to `#run=<id>`, then `setTab("workspace")`.

- [ ] **Step 1: Write the failing tests** (`fake-indexeddb` from the setup file; fake timers for autosave)

```ts
test("designs list newest first, at most ten", …);
test("saveRun keeps the newest fifty runs per sim", async () => {
  for (let i = 0; i < 52; i++) await saveRun(runRecord({ id: `r${i}`, createdAt: i }));
  const ids = (await listRuns(SIM_ID)).map((r) => r.id);
  expect(ids).toHaveLength(50); expect(ids).not.toContain("r0"); expect(ids).not.toContain("r1");
});
test("deleteRun removes one run", …);
test("storage unavailable rejects with StorageUnavailable", async () => {
  vi.stubGlobal("indexedDB", undefined); vi.resetModules();
  const s = await import("@/lib/workspace/storage");
  await expect(s.listRuns(SIM_ID)).rejects.toBeInstanceOf(s.StorageUnavailable);
});
test("autosave ignores an untouched preset", …);
test("the first edit creates a design and writes #design=<id>", …);
test("later edits update the same record", …);
test("a storage failure reports once and stops retrying", …);
test("runs tab shows text check status and the full hash, and Open calls back", …);
test("Delete asks for confirmation", …);
test("breadcrumb renders into the top bar slot and lists presets and recent designs", …);
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/storage.test.ts test/autosave.test.ts test/runs-tab.test.tsx test/breadcrumb.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement storage, autosave, `Breadcrumb` and `RunsTab`, then wire them into `Workspace`**

- [ ] **Step 4: Run the tests and the budget gate**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e budget workspace`
Expected: tests pass; P4's budget spec keeps the page under budget, with Dexie absent from its `<script>` set (it is reached only through `import("dexie")`).

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 11: Share dialog, fragment loading and the P4 deep links (Gate B: after Task 10)

**Files:**
- Create: `apps/web/components/workspace/share-dialog.tsx`
- Modify: `apps/web/lib/workspace/load.ts` (fragment loading), `apps/web/components/workspace/workspace.tsx` (initial load, `hashchange`, notices, Share wiring, auto-run), and P4's `apps/web/lib/site.ts` (`WORKSPACE_PATH = "/sim/flashsale/"`; drop the "P3 sets this" comment), `apps/web/lib/seo.ts` (`sitemapPaths` adds `"/sim/flashsale/"`) and `apps/web/test/seo.test.ts` (its expected list gains `"/sim/flashsale/"`, sorted)
- Test: `apps/web/test/load.test.ts`, `apps/web/test/share-dialog.test.tsx`

`WORKSPACE_PATH` and the sitemap entry change together and only here (ruling P3a-5): once the constant is set, P4's story and preset pages link to the workspace, and P4's crawl spec requires every linked page to be in the sitemap.

**Interfaces:**
- Consumes: Task 2 codec and `parseFragment`; Task 10 storage; `validateParams`, `validateDesign`, `autoLayout`, `SCENARIOS`; `ENGINE_VERSION`; the controller; P4's `workspaceHref` and `readContent("stories")` (tests only).
- Produces:
  - `load.ts`:
    - `interface LoadResult { doc: WorkspaceDoc; designId?: string; run?: { runId: string; summary: RunSummary; buckets: BucketSnapshot[] }; autoRun: boolean; notice?: { tone: "info" | "error"; text: string } }`.
    - `loadFromFragment(state: FragmentState, deps = { getDesign, getRun, recentDesigns }): Promise<LoadResult>`. Each fallback opens `defaultDoc()`.

      | State | Success | Failure → notice (`error`) |
      |---|---|---|
      | `share` | `decodeShare(payload, validateParams)` → the doc verbatim; `autoRun` when `validateDesign` finds no issue. If `engine_version ≠ ENGINE_VERSION`, an `info` notice: "This link was made with engine `<v>`. This site runs `<ENGINE_VERSION>`, so results are recomputed with it and may differ." | malformed "This share link is damaged or incomplete."; too_large "This share link is too large to open."; unsupported_version "This share link was made by a newer version of Failcraft."; invalid "This share link doesn't contain a valid FlashSale design: `<message>`" |
      | `run` | `getRun` → `parseDoc` → doc + run | "That saved run no longer exists in this browser." |
      | `design` | `getDesign` → `parseDoc` → doc + `designId` | "That saved design no longer exists in this browser." |
      | `preset` | `docFromPreset(id, SCENARIOS[scenario])`; without `scenario`, the default scenario | Unknown preset: `Unknown preset "<id>".` (default doc). Unknown scenario: the preset with the default scenario, plus `Unknown scenario "<scenario>". Showing the default scenario.` |
      | `none` | the newest design (`recentDesigns(SIM_ID, 1)`), else the default | storage errors fall back silently |

      A stored doc that fails `parseDoc` falls back with "A saved design could not be opened because its format changed."
    - `withLayout(doc): WorkspaceDoc` adds `autoLayout` positions only for boxes missing from `layout`. It never touches `request`.
  - `ShareDialog({ open, onOpenChange, maxLength = MAX_SHARE_URL })`:
    - On open it encodes `{ v: 1, engine_version: ENGINE_VERSION, doc }` into `shareUrl(location.origin + location.pathname, …)`.
    - Within the limit: a read-only input labelled "Share link" (selects all on focus) and **Copy link** (`navigator.clipboard.writeText`). The button reads "Copied" through a polite live region; on failure, "Press Ctrl+C to copy" with the input selected.
    - Over the limit: "This design is too large for a link (`<n>` characters; the limit is 8,192). Exporting a file arrives in a later release."
    - Note: "The link holds the design, scenario, seed and engine version. Results are recomputed when it opens."
  - `Workspace` wiring:
    - On mount and on every `hashchange`: `loadFromFragment(parseFragment(location.hash))`, then `loadDoc(withLayout(doc), { designId })` or `loadRun(...)`, then `setNotice`.
    - When `autoRun` is set, `controller.run()` runs once `checkEngine()` is ok (§8.5 "Results are recomputed on open"). Presets do not auto-run (§6.2: Run gives results).

- [ ] **Step 1: Write the failing tests**

```ts
test("a valid share link loads verbatim and auto-runs", async () => {
  const doc = presetDoc(); const payload = await encodeShare({ v: 1, engine_version: ENGINE_VERSION, doc });
  const r = await loadFromFragment({ kind: "share", payload });
  expect(canonical(r.doc)).toBe(canonical(doc)); expect(r.autoRun).toBe(true); expect(r.notice).toBeUndefined();
});
test("an engine mismatch adds an info notice", …);
test.each([
  ["malformed", "damaged or incomplete"], ["too_large", "too large to open"],
  ["unsupported_version", "newer version"], ["invalid", "valid FlashSale design"],
])("share error %s falls back to the default preset", async (code, text) => {
  const r = await loadFromFragment({ kind: "share", payload: await payloadFor(code) });
  expect(r.doc.preset).toBe("01-naive-rmw"); expect(r.autoRun).toBe(false);
  expect(r.notice).toEqual({ tone: "error", text: expect.stringContaining(text) });
});
test("missing designs and runs fall back with a message", …);
test("a bare URL opens the newest design", …);
test("withLayout fills only missing positions", …);
// P4_PRESETS = `PRESETS` from "@/lib/content/presets" (P4's display list); readContent from "@/lib/content/read"
test("every P4 deep link opens its preset without a notice", async () => {   // P4-17; pins P4's preset ids to P3a's PRESETS
  const scenarios = [null, ...new Set(readContent("stories").map((e) => (e.frontmatter as { scenario: string | null }).scenario).filter(Boolean))];
  for (const p of P4_PRESETS.filter((x) => x.available)) for (const sc of scenarios) {
    const href = workspaceHref(p.id, sc, "/sim/flashsale/") as string;
    const r = await loadFromFragment(parseFragment(new URL(href, "https://x").hash));
    expect(r.notice, href).toBeUndefined(); expect(r.doc.preset, href).toBe(p.id);
  }
});
test("an unknown scenario opens the preset with the default scenario and says so", async () => {
  const r = await loadFromFragment({ kind: "preset", id: "01-naive-rmw", scenario: "nope" });
  expect(r.doc.preset).toBe("01-naive-rmw");
  expect(r.notice).toEqual({ tone: "error", text: expect.stringContaining('Unknown scenario "nope"') });
});
test("the share dialog's link decodes to the current document", async () => {
  render(withStore(<ShareDialog open onOpenChange={vi.fn()} />));
  const url = (await screen.findByLabelText("Share link") as HTMLInputElement).value;
  const p = await decodeShare(new URL(url).hash.slice(3), validateParams);
  expect(canonical(p.doc)).toBe(canonical(store.getState().doc));
});
test("a design over the limit shows the limit message", …);   // maxLength={10}
test("Copy link copies the URL and confirms", …);              // stubbed navigator.clipboard
```

- [ ] **Step 2: Run the tests and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/load.test.ts test/share-dialog.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `loadFromFragment`, `withLayout` and `ShareDialog`; wire loading, notices and auto-run into `Workspace`**

Show `notice` above the work card: `role="alert"` for `error`, `role="status"` for `info`, each with a **Dismiss** button.

- [ ] **Step 4: Run the tests, then the specs the new links affect**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e crawl stories scenarios seo workspace`
Expected: all pass. The crawl now reaches `/sim/flashsale/` from the story and preset pages and finds it in the sitemap; the stories spec no longer expects "Workspace coming soon".

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 12: End-to-end workspace suite (Gate C: after P2a Task 14 and Task 11)

**Files:**
- Create: `apps/web/e2e/helpers.ts` (exports `naive` and `runAndWait`, as below)
- Modify: `apps/web/e2e/workspace.spec.ts`

**Interfaces:**
- Consumes: the static export with the real engine (`flashsale` registered by P2a Task 13), preset `01-naive-rmw`, the accessible names from Tasks 6–11, and P4's `stories()` helper (`e2e/content.ts`).

- [ ] **Step 1: Write the e2e tests.** Each runs on chromium, firefox and webkit against `out/`.

```ts
// helpers.ts
export const naive = "/sim/flashsale/#preset=01-naive-rmw";
export const runAndWait = async (page: Page) => {
  await page.getByRole("button", { name: "Run" }).click();
  await expect(page.getByRole("button", { name: /Oversold/ })).toContainText(/FAIL|PASS/, { timeout: 30_000 });
};
// workspace.spec.ts
test("naive preset oversells and explains why", async ({ page }) => {
  await page.goto(naive); await runAndWait(page);
  await expect(page.getByRole("button", { name: /Oversold/ })).toContainText("FAIL");
  await expect(page.getByRole("heading", { name: "Why it oversold" })).toBeVisible();
  await expect(page.getByRole("table")).toContainText("OVERSOLD");
  await expect(page.getByRole("button", { name: /Oversold violation at/ }).first()).toBeVisible();
});
test("conditional UPDATE stops the oversell", async ({ page }) => {
  await page.goto(naive);
  await page.locator(".react-flow__node").filter({ hasText: "Postgres" }).click();
  await page.getByRole("radio", { name: /Conditional UPDATE/ }).click();
  await runAndWait(page);
  await expect(page.getByRole("button", { name: /Oversold/ })).toContainText("PASS");
});
test("share link reproduces the same result hash", async ({ page }) => {
  await page.goto(naive); await runAndWait(page);
  await page.getByRole("button", { name: "Share" }).click();
  const link = await page.getByLabel("Share link").inputValue();
  await page.goto(link);   // auto-runs
  await page.getByRole("tab", { name: "Runs" }).click();
  const hashes = page.getByTestId("run-hash");
  await expect(hashes).toHaveCount(2, { timeout: 30_000 });
  expect(await hashes.nth(0).textContent()).toBe(await hashes.nth(1).textContent());
});
test("damaged share link shows a message and opens the default preset", async ({ page }) => {
  await page.goto("/sim/flashsale/#d=AAAA");
  await expect(page.getByRole("alert")).toContainText("damaged or incomplete");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
});
test("keyboard only: add a box, connect it, delete it and run", async ({ page }) => {
  await page.goto(naive);
  await page.keyboard.press("ControlOrMeta+k");
  await page.keyboard.type("Load balancer"); await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { name: "Load balancer" })).toBeVisible();   // inspector shows the new box
  await page.getByLabel("Connect to").selectOption({ label: `${co} (HTTP)` });
  await page.getByRole("button", { name: "Add link" }).press("Enter");
  await expect(page.getByRole("button", { name: `Remove link ${lbNew} to ${co}` })).toBeVisible();
  await page.getByRole("button", { name: "Delete box" }).press("Enter");
  await expect(page.getByTestId(`node-${lbNew}`)).toHaveCount(0);
  await page.keyboard.press("ControlOrMeta+Enter");
  await expect(page.getByRole("button", { name: /Oversold/ })).toContainText("FAIL", { timeout: 30_000 });
});
test("invalid design blocks Run with the reason", …);   // delete the buyers box → Run disabled, "exactly one buyers box"
test("edits survive a reload", async ({ page }) => {
  await page.goto(naive);
  await page.locator(".react-flow__pane").click();   // clear selection → scenario panel
  await page.getByLabel("Buyers", { exact: true }).fill("5000");
  await expect(page).toHaveURL(/#design=/, { timeout: 5_000 });
  await page.reload();
  await expect(page.getByLabel("Buyers", { exact: true })).toHaveValue("5000");
});
test("runs tab lists runs and reopens one", …);   // run → Runs tab row → Open → Workspace tab with FAIL shown, URL #run=
test("a story's Open in workspace link opens its preset and scenario", async ({ page }) => {   // P4-17 end to end
  const s = stories().find((x) => x.scenario && x.presets.includes("01-naive-rmw"));
  if (!s) throw new Error("no story links preset 01 with a scenario");
  await page.goto(`/stories/${s.slug}/`);
  await page.getByRole("main").getByRole("link", { name: "Open in workspace" }).click();
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("naive-checkout");
  await expect(page.getByRole("alert")).toHaveCount(0);
});
```

`co` is preset 01's checkout id (`checkout`) and `lbNew` the id `newBox` assigns (`load-balancer-1`; preset 01 calls its load balancer `lb`). Read both from the preset file at the top of the spec.

- [ ] **Step 2: Run e2e**

Run: `PATH=/opt/homebrew/bin:$PATH make e2e`
Expected: P4's budget spec passes; every spec passes on chromium, firefox and webkit, including P1's determinism spec (now with the FlashSale goldens) and P4's shell, stories, crawl, a11y and budget specs. If one fails, debug with `superpowers:systematic-debugging`. Never weaken an assertion to get green.

- [ ] **Step 3: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 13: Accessibility audit, visual regression and docs (Gate C: after Task 12)

**Files:**
- Create: `apps/web/e2e/visual.spec.ts`
- Modify: P4's `apps/web/e2e/a11y.spec.ts` (a workspace block; ruling P3a-4), `apps/web/e2e/workspace.spec.ts` (reduced motion and focus ring, so they run on all three browsers), `Makefile` (targets `visual`, `visual-update`), `DESIGN.md` (section "Workspace components"), `CONTRIBUTING.md` (repo map row for `sims/flashsale/ui/`; the new targets; P4's budget spec now covers the workspace), plus any component files the audit fixes. `@axe-core/playwright` is already a dev dependency (P4).

**Interfaces:**
- Produces:
  - `make visual`: `$(MAKE) engine-assets && pnpm --filter @failcraft/web build && FAILCRAFT_VISUAL=1 pnpm --filter @failcraft/web exec playwright test e2e/visual.spec.ts --project=chromium`.
  - `make visual-update`: the same with `--update-snapshots`. Baselines are per platform (Playwright's default suffix), so `make ci` does not run them.
  - The `DESIGN.md` "Workspace components" section, one line each: smart-box node, inspector radio cards and segmented control, number field with unit, timeline (native range plus markers), stat card states, check badge, event row.

- [ ] **Step 1: Write the a11y and visual specs**

```ts
// a11y.spec.ts (P4's file: append below its page loop; the file already skips non-chromium and imports AxeBuilder)
for (const when of ["before a run", "after a run"])
  test(`workspace has no WCAG A/AA violations ${when}`, async ({ page }) => {
    await page.goto("/sim/flashsale/#preset=01-naive-rmw");
    if (when === "after a run") await runAndWait(page);
    const { violations } = await new AxeBuilder({ page })
      .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
      .exclude(".react-flow__attribution")
      .analyze();
    expect(violations.map((v) => `${v.id}: ${v.nodes.length}`)).toEqual([]);   // P4's bar: none of any impact
    await expect(page.getByRole("heading", { level: 1 })).toHaveCount(1);
  });
// workspace.spec.ts (appended: these two run on chromium, firefox and webkit)
test("reduced motion lands a run on its final state", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/sim/flashsale/#preset=01-naive-rmw"); await runAndWait(page);
  await expect(page.getByText("10.000s / 10.000s")).toBeVisible();
  await expect(page.getByRole("button", { name: "Play" })).toBeVisible();
});
test("canvas nodes show a visible accent focus ring", async ({ page }) => {
  await page.goto("/sim/flashsale/#preset=01-naive-rmw");
  const node = page.locator(".react-flow__node").first(); await node.focus();
  expect(await node.evaluate((el) => getComputedStyle(el).outlineColor)).toBe("rgb(34, 211, 238)");
});
// visual.spec.ts
test("workspace matches the approved look", async ({ page, browserName }) => {
  test.skip(!process.env.FAILCRAFT_VISUAL || browserName !== "chromium", "run with make visual");
  await page.setViewportSize({ width: 1440, height: 1900 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto("/sim/flashsale/#preset=01-naive-rmw"); await runAndWait(page);
  await page.getByRole("button", { name: /Oversold violation at/ }).first().click();
  await expect(page).toHaveScreenshot("workspace-naive.png", { fullPage: true, maxDiffPixelRatio: 0.01, animations: "disabled" });
});
```

All three specs import `runAndWait` from `e2e/helpers.ts` (Task 12).

- [ ] **Step 2: Run them and fix what fails**

Run: `PATH=/opt/homebrew/bin:$PATH make e2e`
Expected: the axe block passes (chromium, like the rest of P4's a11y spec); the reduced-motion and focus-ring tests pass on all three browsers. Fix components for any violation; do not add exclusions beyond the attribution link.

- [ ] **Step 3: Review the UI with the `web-design-guidelines` skill**

Run the skill on `apps/web/components/workspace/**` and `apps/web/app/sim/**`. Fix every finding about focus, labels, keyboard, motion, contrast or colour-only status. List any finding you deliberately leave, with a reason, in the report.

- [ ] **Step 4: Create the visual baseline and compare it with the approved mockup**

Run: `PATH=/opt/homebrew/bin:$PATH make visual-update && PATH=/opt/homebrew/bin:$PATH make visual`
Expected: the baseline is written under `apps/web/e2e/visual.spec.ts-snapshots/`, and the second run passes. Open the PNG next to `docs/mockups/workspace-v2.html` at 1440px. Anything that differs other than data values, the absent request tokens (P3b), the PgBouncer and pod details (P2b/P2d) and the profile badge text must be fixed, or listed in the report.

- [ ] **Step 5: Update `DESIGN.md` and `CONTRIBUTING.md`, then run the full gate**

Run: `PATH=/opt/homebrew/bin:$PATH make ci` (never beside P6a Tasks 2–4, 15 or 17; see Concurrency)
Expected: exit 0 (fmt, clippy, schema-check, Rust and JS tests including Task 4b's two FlashSale contract tests, root typecheck and lint, e2e on three browsers with P4's budget spec). If P6a Task 17 has landed, `make ci` also runs `go-lint` and `go-test`; report any failure there rather than fixing Go code.

- [ ] **Step 6: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**
