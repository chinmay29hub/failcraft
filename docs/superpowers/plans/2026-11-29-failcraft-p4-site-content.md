# Failcraft P4: Site and Content — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Turn the P1 web shell into the public site. It gets a landing page, a scenario library, a pre-rendered page for every real-incident story, and `/docs` with a generated reference page for every smart box. SEO, accessibility, link-integrity and bundle gates keep the site deployable.

**Architecture:**

- Fumadocs runs inside the existing Next.js static export. `fumadocs-mdx` compiles three collections:
  - site docs, authored here in `apps/web/content/docs/`;
  - stories, read-only from `sims/flashsale/content/stories/`;
  - box docs, read-only from `sims/flashsale/content/boxes/`.
- One set of Zod schemas validates frontmatter and body sections. `next build` and Vitest both use them, so content that breaks the contract fails both and names the file.
- Stories, the library and the landing page are plain App Router pages built from the design system. `/docs` uses Fumadocs UI (`DocsLayout`), themed onto Failcraft tokens, with a static search index.
- Everything is emitted at build time: HTML, `search.json`, `sitemap.xml` and Open Graph PNGs. The last three come from static GET route handlers. `robots.txt` is a plain public file.

**Tech stack:**

| Area | Tools |
|---|---|
| Site | Next.js 16.4 (static export) · React 19.3 · Tailwind CSS 4.3 · shadcn/ui (Radix) · `geist` |
| Content | fumadocs-mdx 15.6.4 · fumadocs-core 16.19.7 · fumadocs-ui 16.19.7 · zod 4.6 · yaml 2.9 |
| Images | `next/og` `ImageResponse`, with Geist TTFs from the `geist` package |
| Tests | Vitest 5.1 · Playwright 1.65 (chromium, firefox, webkit) · @axe-core/playwright 4.14 · Lighthouse 13.6 (one-off run via `npx`) |

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md). This plan covers §1–4, §6.4, §7.2, §7.6, §8.6 and §11.

**Also read:**

- the roadmap, [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md);
- [`DESIGN.md`](../../../DESIGN.md) and the approved mockup, [`docs/mockups/workspace-v2.html`](../../mockups/workspace-v2.html);
- the content contracts in `sims/flashsale/content/stories/README.md` and `sims/flashsale/content/boxes/README.md`.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Commands:**
  - Run from the repo root, and prefix every JS command with `PATH=/opt/homebrew/bin:$PATH` (Node 26, pnpm 11.22.0).
  - In steps, `… <script>` is short for `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web <script>`, for example `… build` or `… e2e docs`. Playwright reads the words after `e2e` as file filters; `… e2e -- docs` works too.
  - `… lint` is short for `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web biome.json`. It is scoped to P4's files because the root `pnpm lint` also checks P2a's files, which are mid-edit while P4 runs.
  - Biome enforces 100 columns, and the code blocks in this plan are not pre-formatted. Before every `… lint`, run `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <the files you changed>`.
  - An RTK hook can condense or rewrite plain `pnpm` output. If a result is empty, garbled or contradicts the exit code, re-run the command as `rtk bypass <cmd>`.
- **Static site (§5, §8.6):**
  - Keep `output: "export"`, `trailingSlash: true` and `images.unoptimized`.
  - No server actions, ISR, middleware or request-time code.
  - A route handler is allowed only as a GET with `export const dynamic = "force-static"`; `next build` writes it to a file (`search.json`, `og.png`, `sitemap.xml`). This narrows P1's "no route handlers" rule to "no request-time handlers" (Ruling P4-1); Task 8 updates `CONTRIBUTING.md`.
- **Content is read-only:**
  - Consume `sims/flashsale/content/{stories,boxes}/*.mdx` as they are. Never edit, rename or add content files. There are two exceptions: Task 1 Step 5 rewords seven reader-facing sentences in six story bodies (Rulings P4-7 and P4-8; the frontmatter is untouched), and Task 3's temporary check file, which is deleted in the same step.
  - If real content breaks the contract or does not compile as MDX, stop and report the file and the message. Do not loosen a rule beyond this plan.
  - Frontmatter is delimited by whole lines: the first line is `---` and the closing `---` is a line of its own. A source URL such as the Alibaba one contains `---` mid-line, so never split on the substring. `lib/content/read.ts` (Task 1) is the only frontmatter parser outside fumadocs-mdx.
  - Preset display data lives in `apps/web/lib/content/presets.ts` until P3a creates `sims/flashsale/ui` (Ruling P4-5). Presets 01–04 are available and 05–10 are "Coming soon". P4 never reads P2a's files.
- **Brand and facts (§4, §7.6):**
  - No company logos, images or trade dress anywhere, Open Graph images included.
  - Story pages show only what the story file says. Site copy about Failcraft comes from the spec.
  - Every story carries its own not-affiliated note (enforced by the schema), and the site footer carries a global one.
- **Honesty (§4):**
  - No modelled number is ever shown as a benchmark.
  - Unbuilt features are labelled: "Workspace coming soon" (P3), "In development" (real mode) and "Coming soon" (presets 05–10).
- **Look (DESIGN.md):**
  - Use tokens only; the default Tailwind palette is reset. No new colour without a token.
  - One accent button per view.
  - Borders are drawn as `box-shadow: 0 0 0 1px`.
  - Text is 12px or larger, and status colours always come with text.
  - Build new components with the installed `building-components` skill. Task 8 audits with `web-design-guidelines` (§8.6).
- **Mobile (§6.4):** the landing page, library, stories and docs read well at 375px: 16px gutters and no horizontal scroll.
- **Budget (§8.4):** initial JS is at most 300 KB gzipped on every page type.
- **URLs:**
  - Site: `https://failcraft.vercel.app` (spec header).
  - Repo: `https://github.com/failcraft/failcraft`. This is the placeholder from the P1 shell (Ruling P4-2); the owner will name the real repository later.
  - Both are constants in `lib/site.ts`. They are also written out literally in `public/robots.txt` and in the clone command on `/docs/run-locally/`; change all three places together.
  - Every internal link ends with `/` unless it names a file.
- **Licences:** new dependencies are only the ones in Tech stack (MIT, ISC, MPL-2.0).
- **Scope fence:**
  - Do not edit the `app/lab/` pages, `lib/engine*.ts`, `public/engine/**`, `e2e/determinism.spec.ts` or the engine packages. The one addition under `app/lab/` is the new `layout.tsx` in Task 7, which sets `noindex` and touches no page (Ruling P4-13).
  - The P1 fix wave is finished. `apps/web` now holds: `app/layout.tsx` (skip link, `TopBar`, `<main id="main">`), `app/globals.css` (tokens plus the `--color-*: initial` palette reset inside `@theme inline`), `components/top-bar.tsx` (a static header with a `breadcrumb` prop and a local `links` array), `next.config.ts`, `playwright.config.ts` (`npx serve out -l 4173`, three browsers) and `e2e/shell.spec.ts` (one landing test). Read the current file before editing it, and keep any change you did not make.
- **Concurrency (P2a runs in parallel):**
  - P2a owns `schema/`, `engine/`, `sims/flashsale/model`, `testdata/flashsale`, `Cargo.toml` and `Cargo.lock`. No P4 task writes there. P4 only reads `2026-11-29-failcraft-design.md`, `docs/` and `sims/flashsale/content/`, and only from tests and e2e.
  - P4 never runs `cargo`, `make wasm`, `make engine-assets`, `make test`, `make e2e` or `make ci`: each builds or tests the Rust lane. P4's gates are the scoped `… test`, `… typecheck`, `… build`, `… e2e <specs>` and `… lint`. The controller runs the full `make ci` after P2a lands.
  - `… e2e` needs `public/engine/` and `lib/engine-version.generated.ts`, which already exist. If P2a changes the engine version or `testdata/goldens` while P4 runs and `determinism.spec.ts` fails for that reason, report it: do not fix it and do not skip it.
  - Shared root files are `pnpm-lock.yaml`, `biome.json`, `DESIGN.md` and `CONTRIBUTING.md`. Change the lockfile only through `pnpm add` or `pnpm install`, and never run two pnpm commands at once. For the other three, re-read the file right before editing and make a minimal `Edit`; never rewrite it.
  - If `pnpm install` stops on `ERR_PNPM_IGNORED_BUILDS` for a package fumadocs pulls in, add that package to `allowBuilds` in `pnpm-workspace.yaml` as `false` and keep `esbuild: false`. Report the package.
  - Builds and e2e share `apps/web/.next` and `apps/web/out`: no two tasks may build or run e2e at the same time.
- **Browsers:** e2e tests run on chromium, firefox and webkit against `apps/web/out`, served by `serve` (the existing Playwright config).

## Review Focus

1. **Content that breaks the contract** must fail both `pnpm test` and `next build`, naming the file. Breaking cases:
   - the slug differs from the file name;
   - an unknown preset id;
   - a missing H2 section or a missing not-affiliated note;
   - `verified: true` without a primary source;
   - a source URL that is not http(s);
   - a repo-relative source path that does not exist.

   Tests: Task 1 (schema and real-file tests) and Task 3 (negative build check).
2. **Sparse stories:** `year: null`, `sources: []` and `presets: []` all occur in the shipped content. Such stories must render without "null" or "undefined" in the header, without a workspace call-to-action when there are no presets, and with all their sections. Test: Task 3.
3. **An unknown or hostile `?tag=`** on `/scenarios/` must show an escaped empty state with a way back. It must never crash or inject markup. Test: Task 4.
4. **Links to unbuilt features** (the workspace, real mode, presets 05–10) must never 404 or pretend to work. Tests: Tasks 3, 4 and 6, plus the crawl in Task 8.
5. **Phone width (375px):** landing, library, story and docs pages have no horizontal scroll, and the top-bar links stay reachable through a menu. Test: Task 6.

A sixth case: repo-relative box sources (`docs/research/…`) must link to the file on GitHub, not to a missing site path. Tests: Task 5 and the crawl in Task 8.

Two more cases:

- **Reader-facing prose never names frontmatter fields** (`year`, `verified`, …). Task 1 rewords the affected story bodies, and a test keeps it that way.
- **The dev pages stay out of search results:** `/lab/toy/` and `/lab/run/` are unlinked, `noindex` and not in the sitemap (P1 Ruling R24). Tests: Task 7 (`noindex`) and Task 8 (the sitemap equals the crawled pages).

## Controller rulings applied

- **P4-1** static build-time GET route handlers are allowed: Global Constraints, Tasks 5 and 7.
- **P4-2** the repo URL stays the placeholder: Global Constraints, `lib/site.ts`.
- **P4-3** `WORKSPACE_PATH = null` shows "Workspace coming soon"; P3a sets it and accepts `#preset=&scenario=`: Tasks 1, 3, 4.
- **P4-4** the plan follows the content READMEs (nullable `year`, `sources: []` only when unverified, box `available_from`, repo-relative box sources): Task 1 rules.
- **P4-5** preset metadata lives in `apps/web` until P3a creates `sims/flashsale/ui`: Task 1.
- **P4-6** the 48/56 hero, sticky TopBar, mobile menu and footer are recorded in `DESIGN.md`: Tasks 2 and 6.
- **P4-7** the story bodies that say "`year` is null" are reworded: Task 1 Step 5 (Ruling P4-8 adds the three "`verified` is false" sentences).

---

## File map

```text
biome.json  DESIGN.md  CONTRIBUTING.md                        # modified
apps/web/
  package.json  tsconfig.json  .gitignore                     # modified
  next.config.mjs                                             # replaces next.config.ts (deleted)
  vitest.config.ts  source.config.ts                          # new
  content/docs/{meta.json,index.mdx,concepts.mdx,run-locally.mdx}
  lib/site.ts  lib/source.ts  lib/seo.ts  lib/og.tsx
  lib/content/{schema.ts,presets.ts,read.ts,stories.ts,boxes.ts}
  app/layout.tsx  app/globals.css  app/page.tsx  app/not-found.tsx  app/icon.svg  app/sitemap.ts
  app/og.png/route.tsx  app/search.json/route.ts
  app/lab/layout.tsx                                          # new: noindex only, no page edited
  app/scenarios/page.tsx
  app/stories/[slug]/page.tsx  app/stories/[slug]/og.png/route.tsx
  app/docs/layout.tsx  app/docs/[[...slug]]/page.tsx  app/docs/boxes/page.tsx  app/docs/boxes/[kind]/page.tsx
  components/{top-bar,site-nav,site-footer,story-card,story-library,open-in-workspace,docs-container}.tsx
  public/robots.txt
  test/{content-schema,content-files,presets,stories,boxes,seo}.test.ts
  e2e/content.ts
  e2e/{shell,docs,stories,scenarios,nav,seo,crawl,a11y,budget}.spec.ts
sims/flashsale/content/stories/{amazon-lightning-deals,liveness-probes-are-dangerous,nike-snkrs-draw,
  shopify-bfcm-overprovisioning,ticketmaster-eras-2022,zalando-black-friday-replicas}.mdx
                                                              # Task 1 Step 5 only: reword prose
```

Execution order: 1 → 2 → 3 → (4 ∥ 5) → 6 → 7 → 8. Every other pair shares files or consumes the previous task's interfaces.

- Tasks 4 and 5 touch disjoint files, so two implementers may work on them at once:
  - Task 4: `story-card`, `story-library`, `app/scenarios`, `lib/content/stories.ts`, `test/stories.test.ts`, `e2e/scenarios.spec.ts`.
  - Task 5: `lib/content/boxes.ts`, `app/docs/boxes`, `app/search.json`, `lib/source.ts`, `app/docs/layout.tsx`, `content/docs`, `e2e/docs.spec.ts`, `test/boxes.test.ts`.
  - They share `apps/web/.next` and `apps/web/out`, so their `build` and `e2e` steps must not overlap. When in doubt, run them one after the other.
- Task 6 needs Task 5's docs pages (the 375px checks load `/docs/concepts/` and a box page) and Task 4's `story-card` and `lib/content/stories.ts`.

## What P3a builds on

P3a (the workspace) runs after P4 and starts from these P4 changes in `apps/web`:

- `lib/site.ts`: `WORKSPACE_PATH` (null now; P3a sets it, planned `/sim/flashsale/`, and that route must accept `#preset=<id>&scenario=<id>`), `NAV_LINKS`, `REPO_URL`, `repoFileUrl`.
- `lib/content/presets.ts`: `PRESETS`, `PresetId`, `workspaceHref`.
- `components/open-in-workspace.tsx`: the one component that links stories and presets into the workspace.
- `components/top-bar.tsx` (sticky, `z-40`, 64px, `breadcrumb` prop kept, `DesktopNav` and `MobileNav`), `components/site-nav.tsx`, `components/site-footer.tsx` and `app/layout.tsx` (`dark` class, `SiteFooter` after `<main id="main">`). The footer renders on every route, including a full-height workspace; P3a decides whether to opt out.
- `app/globals.css`: the Fumadocs preset import, `--fd-banner-height: 64px` and the `--color-fd-*` block. Keep the `--color-*: initial` reset above them.
- `package.json` (`test` becomes `vitest run`) and `vitest.config.ts` (node environment, includes only `test/**/*.test.ts`, so P3a must extend it for `.test.tsx` and jsdom). `next.config.mjs` replaces `next.config.ts`.
- `e2e/stories.spec.ts` reads `WORKSPACE_PATH`, so it follows P3a's change. `e2e/a11y.spec.ts` and `e2e/budget.spec.ts` hold page lists (300 KB gzip budget): P3a adds its workspace route to them instead of creating a second copy.

---

### Task 1: Content contract: schemas, presets and validation tests

**Files:**
- Create: `apps/web/vitest.config.ts`, `apps/web/lib/site.ts`, `apps/web/lib/content/presets.ts`, `apps/web/lib/content/schema.ts`, `apps/web/lib/content/read.ts`
- Test: `apps/web/test/content-schema.test.ts`, `apps/web/test/content-files.test.ts`, `apps/web/test/presets.test.ts`
- Modify: `apps/web/package.json`:
  - dependency `zod` `^4.6.7`;
  - devDependencies `vitest` `^5.1.2` and `yaml` `^2.9.1`;
  - script `"test": "vitest run"` (it replaces today's `echo "no unit tests yet"`).
- Modify, in Step 5 only (Rulings P4-7 and P4-8): the prose of `amazon-lightning-deals.mdx`, `liveness-probes-are-dangerous.mdx`, `nike-snkrs-draw.mdx`, `shopify-bfcm-overprovisioning.mdx`, `ticketmaster-eras-2022.mdx` and `zalando-black-friday-replicas.mdx` in `sims/flashsale/content/stories/`.

**Interfaces:**
- Produces:
  - `lib/site.ts`:
    - `SITE_URL = "https://failcraft.vercel.app"`;
    - `REPO_URL = "https://github.com/failcraft/failcraft"`;
    - `WORKSPACE_PATH: string | null = null` (Ruling P4-3), with the comment "P3 sets this to its workspace route (planned `/sim/flashsale/`); the route must accept `#preset=<id>&scenario=<id>`";
    - `repoFileUrl(path: string): string`, returning `` `${REPO_URL}/blob/main/${path}` ``.
  - `lib/content/presets.ts` (Ruling P4-5: it moves to `sims/flashsale/ui` once P3a creates that package):
    - `interface Preset { id: string; title: string; teaches: string; available: boolean }`;
    - `PRESETS`, in the order of the table below;
    - `type PresetId` and `PRESET_IDS: [PresetId, ...PresetId[]]`;
    - `presetById(id: PresetId): Preset`;
    - `workspaceHref(id: PresetId, scenario: string | null, workspacePath: string | null = WORKSPACE_PATH): string | null`. It returns null when `workspacePath` is null or the preset is unavailable. Otherwise it returns `workspacePath` plus `#preset=<id>`, and `&scenario=<id>` when a scenario is given, built with `URLSearchParams`.
  - `lib/content/schema.ts`:
    - `STORY_SECTIONS` and `BOX_SECTIONS` (the H2 lists below);
    - `BOX_CATEGORIES = ["traffic", "edge", "kubernetes", "services", "data"]` and `type BoxCategory`;
    - `interface ContentFile { path: string; source: string }`, the same shape as fumadocs-mdx's schema context;
    - `storySchema(file: ContentFile)` and `boxSchema(file: ContentFile)`, both Zod 4 schemas;
    - `type StoryFrontmatter` and `type BoxFrontmatter`;
    - `isRepoPath(url: string): boolean`.
  - `lib/content/read.ts` (Node only; tests and `e2e/` import it, `app/` never does):
    - `type ContentKind = "stories" | "boxes"`;
    - `interface ContentEntry { name: string; path: string; source: string; frontmatter: unknown }`, where `name` is the file name without `.mdx`;
    - `REPO_ROOT = join(__dirname, "../../../..")`. `__dirname` works under Vitest and under Playwright's CommonJS transform, where `import.meta.url` does not. If either runner lacks it, use `join(process.cwd(), "../..")`: both start in `apps/web`;
    - `readContent(kind: ContentKind): ContentEntry[]`: every `*.mdx` in `sims/flashsale/content/<kind>/`, sorted by file name;
    - `frontmatterOf(source: string): unknown`: the lines between the opening `---` line and the next line that is exactly `---`, parsed with `parse` from `yaml`. It throws when there is no frontmatter.
  - Use relative imports only inside `lib/`. Task 2's `source.config.ts` is bundled by fumadocs-mdx without the `@/` alias. Nothing in `lib/content/` may import `lib/source.ts` or `collections/*`, so Vitest never needs the generated `.source/` folder.

`PRESETS` copies spec §7.2 word for word:

| id | title | teaches | available |
|---|---|---|---|
| `01-naive-rmw` | Naive read-modify-write | Lost updates → oversell | true |
| `02-select-for-update` | `SELECT … FOR UPDATE` | Correct, but throughput collapses as concurrency rises; connection pool exhaustion | true |
| `03-optimistic-retry` | Optimistic version column + retries | Retry storms; jitter policies | true |
| `04-conditional-update` | Conditional atomic `UPDATE … WHERE stock >= q` | Simplest correct baseline. READ COMMITTED vs REPEATABLE READ (40001) on Postgres; MySQL differs | true |
| `05-group-commit` | Hot-row group commit / single coalescing writer | Batching N decrements into one | false |
| `06-row-per-unit` | Row per unit + `SKIP LOCKED` + TTL reservations | No single hot lock, ACID, no dual write | false |
| `07-bucketed` | Bucketed / sharded stock | Parallelism; uneven drain → false "sold out" | false |
| `08-redis-queue` | Redis/Valkey Lua reservation + async order queue + outbox + reconciler | Very fast; dual-write drift; failover loses confirmed writes | false |
| `09-waiting-room` | Edge admission / waiting room in front of #6 or #8 | Fairness modes; Shopify's random-polling unfairness vs the fair timestamp queue | false |
| `10-lottery` | Lottery / draw + invite tokens + bot filter | Decouples demand from inventory | false |

Both frontmatter objects are strict: unknown keys fail. "Kebab" means `^[a-z0-9]+(-[a-z0-9]+)*$`.

**Story rules:**

| Field | Rule |
|---|---|
| `slug` | kebab; equals the file name without `.mdx` |
| `title`, `company` | non-empty string |
| `year` | integer from 1970 to 2100, or `null` |
| `summary` | non-empty, at most 200 characters |
| `presets` | array of `PRESET_IDS`; may be empty |
| `scenario` | kebab id or `null` |
| `tags` | array of kebab strings; may be empty |
| `sources` | strict `{ title: non-empty, url: http(s) URL, kind: "primary" \| "secondary" }[]`; may be empty, but only when `verified` is false (the `verified` rule enforces it; `flipkart-xiaomi-2014` and `nike-snkrs-draw` ship that way) |
| `verified` | boolean; `true` needs at least one source with `kind: "primary"` |
| body | H2s `What happened`, `Why it broke`, `How they fixed it`, `Reproduce it in Failcraft`, `Sources`, all present and in this order; contains `Failcraft is not affiliated with` |

**Box rules:**

| Field | Rule |
|---|---|
| `kind` | `^[a-z0-9]+([_-][a-z0-9]+)*$`; equals the file name |
| `title`, `real_default` | non-empty string |
| `category` | one of `BOX_CATEGORIES` |
| `summary` | non-empty, at most 200 characters |
| `real_alternatives` | array of non-empty strings; may be empty |
| `model_only` | boolean |
| `available_from` | optional: `P2a`, `P2b`, `P2c` or `P2d` |
| `sources` | at least one strict `{ title: non-empty, url, kind?: "primary" \| "secondary" }`. `url` is an http(s) URL or passes `isRepoPath`: matches `^[A-Za-z0-9_][A-Za-z0-9._/-]*$` and has no `..` segment |
| body | H2s `What it models`, `Settings`, `Failure modes`, `Real mode`, `Sources`, in this order; `Sources` is the last H2, because Task 5 appends the source list under it |

- [ ] **Step 1: Write the failing tests.**

`test/content-schema.test.ts`:

```ts
import { describe, expect, it } from "vitest";
import { boxSchema, storySchema } from "@/lib/content/schema";

const h2 = (names: string[]) => names.map((n) => `## ${n}\n\nText.\n`).join("\n");
const STORY_H2 = ["What happened", "Why it broke", "How they fixed it", "Reproduce it in Failcraft", "Sources"];
const BOX_H2 = ["What it models", "Settings", "Failure modes", "Real mode", "Sources"];
const NOTE = "\n> Failcraft is not affiliated with Acme.\n";
const storyFile = (body = h2(STORY_H2) + NOTE) => ({ path: "/r/stories/acme-2020.mdx", source: `---\n---\n${body}` });
const boxFile = (body = h2(BOX_H2)) => ({ path: "/r/boxes/postgres.mdx", source: `---\n---\n${body}` });
const story = {
  slug: "acme-2020", title: "Acme, 2020: a test", company: "Acme", year: 2020, summary: "One sentence.",
  presets: ["01-naive-rmw"], scenario: null, tags: ["oversell"], verified: true,
  sources: [{ title: "Post", url: "https://example.com/post", kind: "primary" }],
};
const box = {
  kind: "postgres", title: "Postgres", category: "data", summary: "Stock store.", real_default: "PostgreSQL 18/19",
  real_alternatives: ["Patroni"], model_only: false, available_from: "P2a",
  sources: [{ title: "Spec", url: "2026-11-29-failcraft-design.md" }, { title: "Docs", url: "https://www.postgresql.org/docs/" }],
};
type Result = { error?: { issues: { path: PropertyKey[]; message: string }[] } };
const issues = (r: Result) => r.error?.issues.map((i) => `${i.path.join(".")}: ${i.message}`) ?? [];

describe("storySchema", () => {
  it("accepts a valid story", () => expect(issues(storySchema(storyFile()).safeParse(story))).toEqual([]));
  it("accepts year null, no presets and no sources when unverified", () =>
    expect(issues(storySchema(storyFile()).safeParse({ ...story, year: null, presets: [], sources: [], verified: false }))).toEqual([]));
  it.each([
    ["a slug that differs from the file name", { slug: "other" }, "slug"],
    ["an unknown preset", { presets: ["11-magic"] }, "presets"],
    ["a year as a string", { year: "2020" }, "year"],
    ["a javascript: source url", { sources: [{ ...story.sources[0], url: "javascript:alert(1)" }] }, "sources"],
    ["verified without a primary source", { sources: [{ ...story.sources[0], kind: "secondary" }] }, "verified"],
    ["a summary over 200 characters", { summary: "x".repeat(201) }, "summary"],
  ])("rejects %s", (_, patch, path) =>
    expect(issues(storySchema(storyFile()).safeParse({ ...story, ...patch })).some((m) => m.startsWith(path))).toBe(true));
  it("rejects a misspelt key", () =>
    expect(issues(storySchema(storyFile()).safeParse({ ...story, presest: [] })).join()).toContain("presest"));
  it("rejects a missing section", () =>
    expect(issues(storySchema(storyFile(h2(STORY_H2.filter((n) => n !== "Why it broke")) + NOTE)).safeParse(story)).join()).toContain("Why it broke"));
  it("rejects sections out of order", () =>
    expect(issues(storySchema(storyFile(h2([...STORY_H2].reverse()) + NOTE)).safeParse(story)).join()).toContain("order"));
  it("rejects a body without the not-affiliated note", () =>
    expect(issues(storySchema(storyFile(h2(STORY_H2))).safeParse(story)).join()).toContain("not affiliated"));
});

describe("boxSchema", () => {
  it("accepts a valid box with a repo-relative source", () => expect(issues(boxSchema(boxFile()).safeParse(box))).toEqual([]));
  it.each([
    ["a kind that differs from the file name", { kind: "mysql" }, "kind"],
    ["an unknown category", { category: "network" }, "category"],
    ["a parent-directory source path", { sources: [{ title: "x", url: "docs/../../etc/passwd" }] }, "sources"],
    ["an unknown phase", { available_from: "P9" }, "available_from"],
    ["no sources", { sources: [] }, "sources"],
  ])("rejects %s", (_, patch, path) =>
    expect(issues(boxSchema(boxFile()).safeParse({ ...box, ...patch })).some((m) => m.startsWith(path))).toBe(true));
  it("rejects a missing section", () =>
    expect(issues(boxSchema(boxFile(h2(BOX_H2.slice(0, 4)))).safeParse(box)).join()).toContain("Sources"));
  it("rejects a Sources section that is not last", () =>
    expect(issues(boxSchema(boxFile(h2(BOX_H2) + "## Extra\n\nText.\n")).safeParse(box)).join()).toContain("last"));
});
```

`test/content-files.test.ts` reads the real content through `readContent` and `REPO_ROOT` from `lib/content/read.ts`. Tests:

- `it("every story meets the contract")`: collect `` `${name}: ${issue}` `` for every failing `storySchema({ path, source }).safeParse(frontmatter)`, then `expect(failures).toEqual([])`.
- `it("every box meets the contract")`: the same with `boxSchema`.
- `it("every repo-relative box source exists")`: for every box source where `isRepoPath(url)` is true, `existsSync(join(REPO_ROOT, url))` must hold. `expect(missing).toEqual([])`.
- `it("there is content to build")`: both lists are non-empty.
- `it("frontmatterOf splits on whole lines")`: `frontmatterOf("---\nurl: https://x.test/a---b\n---\nBody\n\n---\n\nText\n")` equals `{ url: "https://x.test/a---b" }`. A `---` inside a value or a rule in the body must not end the frontmatter.
- `it("story prose does not name frontmatter fields")` (Rulings P4-7 and P4-8): for every story, the text after the closing `---` line must not match ``/`(?:slug|year|summary|presets|scenario|tags|sources|verified)`/``. Collect the offending file names and `expect(offenders).toEqual([])`. Readers see the prose, not the frontmatter, so it says "this page carries no date", never "`year` is null". This test is expected to fail until Step 5.

`test/presets.test.ts`:

```ts
expect(PRESETS.map((p) => p.id)).toEqual(["01-naive-rmw", "02-select-for-update", "03-optimistic-retry", "04-conditional-update",
  "05-group-commit", "06-row-per-unit", "07-bucketed", "08-redis-queue", "09-waiting-room", "10-lottery"]);
expect(PRESETS.filter((p) => p.available).map((p) => p.id)).toEqual(PRESET_IDS.slice(0, 4));
expect(workspaceHref("01-naive-rmw", null, null)).toBeNull();
expect(workspaceHref("01-naive-rmw", null, "/sim/flashsale/")).toBe("/sim/flashsale/#preset=01-naive-rmw");
expect(workspaceHref("01-naive-rmw", "alibaba-2012-mini", "/sim/flashsale/")).toBe("/sim/flashsale/#preset=01-naive-rmw&scenario=alibaba-2012-mini");
expect(workspaceHref("05-group-commit", null, "/sim/flashsale/")).toBeNull();
expect(presetById("07-bucketed").title).toBe("Bucketed / sharded stock");
```

- [ ] **Step 2:** Add the `package.json` entries listed under Files, then run `PATH=/opt/homebrew/bin:$PATH pnpm install && … test`. Expected: FAIL; `@/lib/content/schema` cannot be resolved.
- [ ] **Step 3: Implement.**
  - `vitest.config.ts`: alias `@` to the app root (`fileURLToPath(new URL(".", import.meta.url))`). Set `test.include: ["test/**/*.test.ts"]` so the Playwright specs in `e2e/` are never collected.
  - `site.ts`, `presets.ts`, `read.ts` and `schema.ts` as specified.
  - Section check: collect the headings with `/^## (.+?)\s*$/gm`. Every required title must appear exactly, in order; extra H2s are allowed. Report each problem as a Zod issue on path `["body"]` that names the section, for example "missing section: Why it broke" or "sections out of order: …". For boxes, `Sources` must also be the last H2 ("Sources must be the last H2").
  - The not-affiliated issue reads `body must contain "Failcraft is not affiliated with …"`, which the schema test matches on "not affiliated".
  - Add the slug/kind, `verified` and body checks with `superRefine`, on paths `slug`, `kind`, `verified` and `body`.
- [ ] **Step 4:** Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck`. Expected: everything passes except `story prose does not name frontmatter fields`, which names the six story files. If any other real-file test fails, stop and report it (content is read-only apart from Step 5).
- [ ] **Step 5: Reword the reader-facing jargon (Rulings P4-7 and P4-8).** In each file, replace the quoted text and change nothing else, the frontmatter included:
  - `amazon-lightning-deals.mdx`: "for it (`year` is null)." becomes "for it, so this page carries no date."; and "That is why `verified` is false." becomes "That is why the page is marked as having unverified claims.";
  - `liveness-probes-are-dangerous.mdx`: "for the post, so `year` is null." becomes "for the post, so this page carries no date.";
  - `nike-snkrs-draw.mdx`: "so `year` is null and the page does not tie" becomes "so this page carries no date and does not tie";
  - `zalando-black-friday-replicas.mdx`: "for either incident, so `year` is null." becomes "for either incident, so this page carries no date.";
  - `shopify-bfcm-overprovisioning.mdx`: "and `verified` is false." becomes "and the page is marked as having unverified claims.";
  - `ticketmaster-eras-2022.mdx`: "That is why `verified` is false." becomes "That is why the page is marked as having unverified claims.".

  Then run ``grep -n '`year`\|`verified`' sims/flashsale/content/stories/*.mdx`` (expected: no output) and `… test` (expected: PASS, including the prose test).
- [ ] **Step 6:** Run `… test`, `… typecheck` and `… lint` (format the new files first, see Commands). Expected: exit 0.
- [ ] **Step 7:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: Fumadocs inside the static export (collections, theme, docs shell)

**Files:**
- Modify: `apps/web/package.json`:
  - dependencies `fumadocs-core` `16.19.7` and `fumadocs-ui` `16.19.7`, both exact because the UI pins the core version as a peer;
  - dependency `fumadocs-mdx` `~15.6.4`;
  - devDependency `@types/mdx` `^2.0.14`;
  - script `"postinstall": "fumadocs-mdx"`, which generates `.source/` for typecheck and Vitest.
- Replace: `apps/web/next.config.ts` with `apps/web/next.config.mjs`, because fumadocs-mdx is ESM-only. Delete `next.config.ts` once the `.mjs` file exists.
- Modify:
  - `apps/web/tsconfig.json`: add `"collections/*": ["./.source/*"]` to `paths`;
  - `apps/web/.gitignore`: add `.source`;
  - root `biome.json`: add `"!**/.source"`;
  - `apps/web/app/globals.css`;
  - `apps/web/app/layout.tsx`: add `dark` to the `<html>` class list (`className={`dark ${GeistSans.variable} ${GeistMono.variable}`}`), so Fumadocs' dark-only CSS (Shiki colours) applies;
  - `apps/web/components/top-bar.tsx`: the `<header>` (today `flex h-16 items-center gap-3 bg-bg-100 px-6`) gets `sticky top-0 z-40`;
  - `DESIGN.md`: add the Docs paragraph below.
- Create: `apps/web/source.config.ts`, `apps/web/lib/source.ts`, `apps/web/components/docs-container.tsx`, `apps/web/app/docs/layout.tsx`, `apps/web/app/docs/[[...slug]]/page.tsx`, `apps/web/content/docs/index.mdx`
- Test: `apps/web/e2e/docs.spec.ts`

**Interfaces:**
- Consumes: `storySchema` and `boxSchema` (Task 1).
- Produces:
  - `source.config.ts`:
    - `docs = defineDocs({ dir: "content/docs" })`;
    - `stories = defineCollections({ type: "doc", dir: "../../sims/flashsale/content/stories", files: ["*.mdx"], schema: (ctx) => storySchema(ctx) })`;
    - `boxes`: the same, with the `boxes` directory and `boxSchema`.
    - `files: ["*.mdx"]` keeps each folder's `README.md` out.
  - `next.config.mjs`:
    - keeps today's options: `output: "export"`, `images: { unoptimized: true }`, `trailingSlash: true`, `transpilePackages: ["@failcraft/engine-client"]`;
    - adds `turbopack: { root }`, where `root` is the monorepo root from `fileURLToPath(new URL("../..", import.meta.url))`; the content lives outside the app;
    - is wrapped in `createMDX()` from `fumadocs-mdx/next`.
  - `lib/source.ts` (server only):
    - `docsSource = loader({ baseUrl: "/docs", source: docs.toFumadocsSource(), url: (slugs) => "/docs/" + slugs.map((s) => s + "/").join("") })`; the `url` function keeps the trailing slash;
    - `docsTree(): PageTree.Root`, which returns `docsSource.getPageTree()` for now (Task 5 extends it).
  - `app/docs/layout.tsx`:
    - `RootProvider` from `fumadocs-ui/provider/next`, with `theme={{ enabled: false }}` and `search={{ enabled: false }}` (Task 5 turns search on);
    - inside it, `DocsLayout` with `tree={docsTree()}`, `nav={{ title: "Docs", url: "/docs/" }}` and `themeSwitch={{ enabled: false }}`.
    - The provider lives here, not in the root layout, so its ⌘K hotkey never reaches the P3 workspace (the mockup uses ⌘K for "Add smart box").
  - `app/docs/[[...slug]]/page.tsx`:
    - renders a `docsSource` page with `DocsPage` (passing `toc` and `slots={{ container: DocsContainer }}`), `DocsTitle`, `DocsDescription` and `DocsBody`, and `defaultMdxComponents` from `fumadocs-ui/mdx`;
    - `generateStaticParams = () => docsSource.generateParams()`;
    - an unknown slug calls `notFound()`.
  - `components/docs-container.tsx` (`"use client"`), the one-`main` fix (Ruling P4-9):
    - `DocsPage`'s default container renders a `<main>`, and the root layout already wraps every page in `<main id="main">`. Two `main` landmarks are invalid HTML and make `getByRole("main")` fail in strict mode on every docs page;
    - `DocsContainer` is a copy of the installed container (`node_modules/fumadocs-ui/dist/layouts/docs/page/slots/container.js`: same wrapper classes, `data-*` attributes, `id="nd-page"` and `useDocsPage().full`) with the outer `<main>` replaced by a `<div>`. It imports `useDocsPage` from `fumadocs-ui/layouts/docs/page` and `cn` from `@/lib/utils`. After a Fumadocs upgrade, diff it against the installed container.
  - `content/docs/index.mdx`: frontmatter `title: Failcraft docs` and `description: How Failcraft works, every smart box, and running designs on your own machine.`, plus one paragraph. Task 5 completes it.
  - `globals.css`:
    - After `@import "tw-animate-css";`, add `@import "fumadocs-ui/css/preset.css";`. Import no Fumadocs colour preset: `neutral.css` and the others ship light/dark palettes (`preset.css` itself is colour-free).
    - In `:root`, add `--fd-banner-height: 64px;`. This is the TopBar height; Fumadocs offsets its sticky sidebar and TOC by it.
    - After the existing `@theme inline` block (which resets the palette), add the block below. `static` makes Tailwind emit the variables, because Fumadocs' own CSS reads them with `var()`. Keep the order: `--color-*: initial` clears every colour defined before it, so the `--color-fd-*` block must stay after it.

```css
@theme static {
  --color-fd-background: var(--page);
  --color-fd-foreground: var(--gray-1000);
  --color-fd-muted: var(--gray-100);
  --color-fd-muted-foreground: var(--gray-900);
  --color-fd-popover: var(--bg-100);
  --color-fd-popover-foreground: var(--gray-1000);
  --color-fd-card: var(--bg-100);
  --color-fd-card-foreground: var(--gray-1000);
  --color-fd-border: var(--gray-400);
  --color-fd-primary: var(--accent);
  --color-fd-primary-foreground: var(--accent-fg);
  --color-fd-secondary: var(--gray-100);
  --color-fd-secondary-foreground: var(--gray-1000);
  --color-fd-accent: var(--gray-100);
  --color-fd-accent-foreground: var(--gray-1000);
  --color-fd-ring: var(--accent);
  --color-fd-overlay: color-mix(in srgb, var(--page) 60%, transparent);
  --color-fd-info: var(--gray-900);
  --color-fd-idea: var(--gray-900);
  --color-fd-success: var(--green);
  --color-fd-warning: var(--amber);
  --color-fd-error: var(--red);
  --color-fd-diff-add: var(--green-bg);
  --color-fd-diff-add-symbol: var(--green);
  --color-fd-diff-remove: var(--red-bg);
  --color-fd-diff-remove-symbol: var(--red);
}
```

  - `DESIGN.md`, new paragraph after Components: "**Docs (Fumadocs UI).** `/docs` uses Fumadocs' `DocsLayout`. Its colours are the `--color-fd-*` variables in `globals.css`, mapped onto the tokens above. Primary maps to the accent, so the active sidebar item is cyan. Never import a Fumadocs colour preset. The `dark` class on `<html>` is there only so Fumadocs' Shiki colours apply; the site stays dark-only. `--fd-banner-height: 64px` keeps the sidebar and TOC under the sticky TopBar."

- [ ] **Step 1: Write the failing test** `e2e/docs.spec.ts`:

```ts
import { expect, test } from "@playwright/test";

test("docs render inside the Failcraft theme", async ({ page }) => {
  await page.goto("/docs/");
  await expect(page.getByRole("heading", { level: 1, name: "Failcraft docs" })).toBeVisible();
  await expect(page.locator("main")).toHaveCount(1);
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgb(0, 0, 0)");
  await expect(page.locator('#nd-sidebar [data-active="true"]').first()).toHaveCSS("color", "rgb(34, 211, 238)");
  await expect(page.getByRole("banner")).toHaveCSS("position", "sticky");
  expect(await page.locator("#nd-sidebar").evaluate((el) => el.getBoundingClientRect().top)).toBeGreaterThanOrEqual(64);
});
```

- [ ] **Step 2:** Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e -- docs`. Expected: FAIL, because `/docs/` is a 404.
- [ ] **Step 3:** Add the dependencies:
  - `… add --save-exact fumadocs-core@16.19.7 fumadocs-ui@16.19.7`;
  - `… add fumadocs-mdx@~15.6.4`;
  - `… add -D @types/mdx@^2.0.14`.

  Then implement the files above. If `pnpm install` stops on `ERR_PNPM_IGNORED_BUILDS`, follow the Concurrency rule.
- [ ] **Step 4: Verify.**
  - Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build`. Expected: exit 0, and `apps/web/out/docs/index.html` exists.
  - Run `… e2e -- docs shell`. Expected: PASS on chromium, firefox and webkit. The landing page still has a black background and Geist.
  - Run `… typecheck` and `… lint`. Expected: exit 0.
  - If Turbopack cannot resolve the `../../sims/...` imports, check `turbopack.root` before changing anything else.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Story pages

**Files:**
- Create: `apps/web/lib/content/stories.ts`, `apps/web/lib/seo.ts`, `apps/web/components/open-in-workspace.tsx`, `apps/web/app/stories/[slug]/page.tsx`, `apps/web/e2e/content.ts`
- Modify: `apps/web/lib/source.ts`
- Test: `apps/web/test/stories.test.ts`, `apps/web/e2e/stories.spec.ts`

**Interfaces:**
- Consumes: `presetById`, `workspaceHref` and `readContent` (Task 1); the `stories` collection and `lib/source.ts` (Task 2).
- Produces:
  - `lib/content/stories.ts`: `compareStories(a, b: Pick<StoryFrontmatter, "year" | "title">): number`. It sorts by year descending with `null` last, then by title (`localeCompare(…, "en")`).
  - `lib/source.ts`: `allStories` (the collection sorted with `compareStories`) and `getStory(slug: string)`.
  - `lib/seo.ts`: `pageMetadata({ title, description, path }: { title: string; description: string; path: string }): Metadata`. It returns:
    - `title` and `description`;
    - `alternates.canonical = path`;
    - `openGraph: { title, description, url: path, siteName: "Failcraft", type: "website" }`;
    - `twitter: { card: "summary_large_image", title, description }`.

    Task 7 adds `image`.
  - `components/open-in-workspace.tsx`: `OpenInWorkspace({ href, variant = "default" }: { href: string | null; variant?: "default" | "outline" })`. With an `href`, it renders `Button asChild` around a `Link` reading "Open in workspace". With `null`, it renders a 28px pill with the `--line` border reading "Workspace coming soon". The fallback is text, never a disabled button.
  - `e2e/content.ts`: `stories(): StoryFrontmatter[]` and `boxes(): BoxFrontmatter[]`. Each is `readContent(kind).map((e) => e.frontmatter as StoryFrontmatter)` (or `BoxFrontmatter`), using Task 1's reader, which already sorts by file name. The cast is safe because Task 1's tests keep every file valid. Import the types with `import type` from `../lib/content/schema`.
  - `/stories/<slug>/`: one centred 720px column with gutters `px-4 sm:px-8`. From top to bottom:
    1. A back link to `/scenarios/`: an `aria-hidden` arrow icon and the text "Scenario library".
    2. A header block with `data-testid="story-header"`:
       - an eyebrow in mono 13px `gray-900`, reading `company · year`, or just `company` when `year` is null;
       - the `<h1>`, set to `title` (32/40);
       - the lede, set to `summary` (16/24, `gray-900`);
       - a badge row with one mono pill per preset id, each linking to `/scenarios/#preset-<id>`, and an amber `Badge` "Some claims unverified" when `verified` is false. Verified stories get no badge.
    3. Only when `presets` is non-empty: `OpenInWorkspace`, with `href = workspaceHref(<first preset where presetById(id).available>, scenario)`. The `href` is null when no preset is available.
    4. The MDX body, in a `prose` container (Fumadocs typography), with no component overrides.
    5. A "Tags" list linking each tag to `/scenarios/?tag=<tag>`.
  - `generateStaticParams` comes from `allStories`. `generateMetadata` returns `pageMetadata({ title, description: summary, path: "/stories/<slug>/" })`.

- [ ] **Step 1: Write the failing tests.**

`test/stories.test.ts`:

```ts
const s = (title: string, year: number | null) => ({ title, year });
expect([s("Alibaba", 2012), s("Nike", null), s("Uber", 2026), s("Amazon", null), s("GitHub", 2026)].sort(compareStories).map((x) => x.title))
  .toEqual(["GitHub", "Uber", "Alibaba", "Amazon", "Nike"]);
```

`e2e/stories.spec.ts`:

```ts
import { expect, test } from "@playwright/test";
import { WORKSPACE_PATH } from "../lib/site";
import { stories } from "./content";

const H2 = ["What happened", "Why it broke", "How they fixed it", "Reproduce it in Failcraft", "Sources"];

for (const s of stories()) {
  test(`story ${s.slug} renders`, async ({ page }) => {
    await page.goto(`/stories/${s.slug}/`);
    const main = page.getByRole("main");
    await expect(main.getByRole("heading", { level: 1 })).toHaveText(s.title);
    for (const name of H2) await expect(main.getByRole("heading", { level: 2, name })).toBeVisible();
    await expect(main.getByText("Failcraft is not affiliated with")).toBeVisible();
    await expect(main.getByText("Some claims unverified")).toHaveCount(s.verified ? 0 : 1);
    await expect(main.getByText("Workspace coming soon")).toHaveCount(WORKSPACE_PATH === null && s.presets.length ? 1 : 0);
    expect(await page.getByTestId("story-header").innerText()).not.toMatch(/\b(null|undefined|NaN)\b/);
    await expect(main.getByRole("link", { name: "Scenario library" })).toHaveAttribute("href", "/scenarios/");
    for (const tag of s.tags)
      await expect(main.getByRole("link", { name: tag, exact: true })).toHaveAttribute("href", `/scenarios/?tag=${tag}`);
  });
}
```

- [ ] **Step 2:** Run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test`, then build and `e2e -- stories`. Expected: FAIL (no `compareStories`; `/stories/...` is a 404).
- [ ] **Step 3:** Implement the files above.
- [ ] **Step 4: Negative build check.** This proves `next build` enforces the contract.
  - Copy the first story file to `sims/flashsale/content/stories/zz-contract-check.mdx`, changing only its `slug:` line to `slug: wrong-slug`.
  - Run the build. Expected: non-zero exit, with output containing `invalid frontmatter`, `zz-contract-check.mdx` and `slug`.
  - Delete the file with `rm` straight after that build, then run the build again. Expected: exit 0. The file exists only for as long as one build; nothing else reads `stories/` while it does.
  - The report must confirm that the file no longer exists.
- [ ] **Step 5:** Run `… test`, `… build`, `… e2e -- stories docs shell`, `… typecheck` and `… lint`. Expected: all PASS on the three browsers.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Scenario library

**Files:**
- Create: `apps/web/components/story-card.tsx`, `apps/web/components/story-library.tsx`, `apps/web/app/scenarios/page.tsx`
- Modify: `apps/web/lib/content/stories.ts`
- Test: `apps/web/test/stories.test.ts`, `apps/web/e2e/scenarios.spec.ts`

**Interfaces:**
- Consumes: `PRESETS`, `PRESET_IDS` and `workspaceHref` (Task 1); `allStories` and `OpenInWorkspace` (Task 3).
- Produces, in `lib/content/stories.ts`:
  - `type StoryCard = Pick<StoryFrontmatter, "slug" | "title" | "company" | "year" | "summary" | "presets" | "tags" | "verified">`;
  - `toStoryCard(story: StoryFrontmatter): StoryCard`, which picks exactly those fields, so client props never carry MDX;
  - `tagCounts(stories: Pick<StoryCard, "tags">[]): { tag: string; count: number }[]`, sorted by count descending, then tag ascending;
  - `filterByTag<T extends Pick<StoryCard, "tags">>(items: T[], tag: string | null): T[]`, where `null` returns everything;
  - `storiesByPreset<T extends Pick<StoryCard, "presets">>(stories: T[]): Map<PresetId, T[]>`, with every preset id present as a key.
- Produces, components:
  - `components/story-card.tsx`: `StoryCardView({ story }: { story: StoryCard })`. It has no hooks, so server and client code can both use it.
    - It is a `Card` rendered as `<article data-testid="story-card">`.
    - The title is an `<h3>` holding a `Link` to `/stories/<slug>/`. A stretched `after:absolute after:inset-0` makes the whole card clickable, with no nested interactive elements.
    - It shows the eyebrow `company · year`, the summary clamped to 3 lines, mono preset-id chips (plain text) and the amber "Some claims unverified" badge.
  - `components/story-library.tsx` (`"use client"`):
    - `StoryLibraryView({ cards, tags, activeTag }: { cards: StoryCard[]; tags: { tag: string; count: number }[]; activeTag: string | null })` has no hooks.
    - `StoryLibrary({ cards, tags })` reads `useSearchParams().get("tag")` and renders the view.
    - Filters are links, not buttons, inside `<nav aria-label="Story tags">`: "All" links to `/scenarios/`, and each tag links to `/scenarios/?tag=<tag>`. A tag link's text is the tag, a space, then its count in a `<span>` (`flash-sale 5`). All use `scroll={false}`. The active link gets `aria-current="page"` and the selected style from the mockup (`.radio.on`: accent-bg fill, accent-line outline).
    - Above the grid, `<p aria-live="polite">` reads "Showing {n} of {total} stories".
    - When no card matches, it shows "No stories tagged “{tag}”." and a "Show all stories" link to `/scenarios/`.
- `/scenarios/`:
  - `<h1>` "Scenario library"; lede "Real incidents, retold from public sources, and the design presets that reproduce them."
  - `<h2>` "Stories", then `<Suspense fallback={<StoryLibraryView cards={cards} tags={tags} activeTag={null} />}><StoryLibrary cards={cards} tags={tags} /></Suspense>`. The fallback puts every card into the static HTML.
  - `<h2 id="presets">` "Design presets"; lede "Starting designs, worst to best. Each one teaches a specific failure or fix."
  - Ten preset cards, each with `id="preset-<id>"`. A card shows:
    - the mono number (`01`) and the id;
    - the title and "Teaches: …";
    - links to the stories that reproduce the preset, from `storiesByPreset`;
    - a default `Badge` "Coming soon" when the preset is unavailable; otherwise `OpenInWorkspace variant="outline" href={workspaceHref(id, null)}`.

    Outline keeps the page to one accent button per view.

- [ ] **Step 1: Write the failing tests.** Unit tests, added to `test/stories.test.ts`:
  - `tagCounts` on a three-story fixture returns `[{ tag: "a", count: 2 }, { tag: "b", count: 1 }, { tag: "c", count: 1 }]`.
  - `filterByTag(cards, null)` returns all cards; `filterByTag(cards, "nope")` returns `[]`.
  - `storiesByPreset` has 10 keys. A story with `presets: ["01-naive-rmw", "05-group-commit"]` appears under both, and `"10-lottery"` maps to `[]`.

`e2e/scenarios.spec.ts`:

```ts
import { expect, test } from "@playwright/test";
import { stories } from "./content";

const all = stories();
const counts = new Map<string, number>();
for (const s of all) for (const t of s.tags) counts.set(t, (counts.get(t) ?? 0) + 1);
const [topTag, topCount] = [...counts].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]))[0];
const tagLink = (page: import("@playwright/test").Page, t: string) =>
  page.getByRole("navigation", { name: "Story tags" }).getByRole("link", { name: new RegExp(`^${t}\\s*\\d+$`) });
const soon = (page: import("@playwright/test").Page, id: string) =>
  page.locator(`#preset-${id}`).getByText("Coming soon", { exact: true });

test("library lists every story and all ten presets", async ({ page }) => {
  await page.goto("/scenarios/");
  await expect(page.getByRole("heading", { level: 1, name: "Scenario library" })).toBeVisible();
  await expect(page.getByTestId("story-card")).toHaveCount(all.length);
  await expect(page.locator('[id^="preset-"]')).toHaveCount(10);
  for (const id of ["05-group-commit", "06-row-per-unit", "07-bucketed", "08-redis-queue", "09-waiting-room", "10-lottery"])
    await expect(soon(page, id)).toHaveCount(1);
  for (const id of ["01-naive-rmw", "02-select-for-update", "03-optimistic-retry", "04-conditional-update"])
    await expect(soon(page, id)).toHaveCount(0);
});

test("a tag filters the stories and deep-links", async ({ page }) => {
  await page.goto("/scenarios/");
  await tagLink(page, topTag).click();
  await expect(page).toHaveURL(new RegExp(`/scenarios/\\?tag=${topTag}$`));
  await expect(page.getByTestId("story-card")).toHaveCount(topCount);
  await expect(tagLink(page, topTag)).toHaveAttribute("aria-current", "page");
  await page.goto(`/scenarios/?tag=${topTag}`);
  await expect(page.getByTestId("story-card")).toHaveCount(topCount);
});

test("an unknown or hostile tag shows an empty state", async ({ page }) => {
  let dialogs = 0;
  page.on("dialog", (d) => { dialogs++; void d.dismiss(); });
  await page.goto(`/scenarios/?tag=${encodeURIComponent("<img src=x onerror=alert(1)>")}`);
  await expect(page.getByTestId("story-card")).toHaveCount(0);
  await expect(page.getByText("No stories tagged")).toBeVisible();
  await expect(page.locator('img[src="x"]')).toHaveCount(0);
  await page.getByRole("link", { name: "Show all stories" }).click();
  await expect(page.getByTestId("story-card")).toHaveCount(all.length);
  expect(dialogs).toBe(0);
});
```

- [ ] **Step 2:** Run `… test`, then build and `e2e -- scenarios`. Expected: FAIL.
- [ ] **Step 3:** Implement the files above.
- [ ] **Step 4:** Run `… test`, `… build`, `… e2e -- scenarios stories`, `… typecheck` and `… lint`. Expected: PASS on the three browsers.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Docs content, box reference and search

**Files:**
- Create: `apps/web/lib/content/boxes.ts`, `apps/web/app/docs/boxes/page.tsx`, `apps/web/app/docs/boxes/[kind]/page.tsx`, `apps/web/app/search.json/route.ts`, `apps/web/content/docs/meta.json`, `apps/web/content/docs/concepts.mdx`, `apps/web/content/docs/run-locally.mdx`
- Modify: `apps/web/lib/source.ts`, `apps/web/app/docs/layout.tsx`, `apps/web/content/docs/index.mdx`
- Test: `apps/web/test/boxes.test.ts`, `apps/web/e2e/docs.spec.ts`

**Interfaces:**
- Consumes: `BOX_CATEGORIES`, `isRepoPath`, `repoFileUrl` and `REPO_URL` (Task 1); `docsSource` (Task 2); `allStories` and `pageMetadata` (Task 3).
- Produces:
  - `lib/content/boxes.ts`:
    - `CATEGORY_LABELS: Record<BoxCategory, string>` = Traffic, Edge, Kubernetes, Services, Data (the spec §7.3 headings).
    - `groupBoxes<T extends Pick<BoxFrontmatter, "category" | "title">>(boxes: T[]): { category: BoxCategory; label: string; boxes: T[] }[]`. Groups follow `BOX_CATEGORIES` order, boxes within a group are sorted by title, and empty groups are left out.
    - `boxFolder(boxes: Pick<BoxFrontmatter, "kind" | "title" | "category">[]): PageTree.Folder`, which returns `{ type: "folder", name: "Box reference", index: { type: "page", name: "Overview", url: "/docs/boxes/" }, children }`. `children` holds one folder per group (`name` is the label), and each folder holds `{ type: "page", name: title, url: "/docs/boxes/<kind>/" }` items.
  - `lib/source.ts`:
    - `allBoxes`, sorted by title;
    - `getBox(kind: string)`;
    - `docsTree()`, which now returns `docsSource.getPageTree()` with two children appended: `boxFolder(allBoxes)` and `{ type: "page", name: "Contributing", url: repoFileUrl("CONTRIBUTING.md"), external: true }`.
  - `app/docs/layout.tsx`: replace `search={{ enabled: false }}` with `search={{ options: { type: "static", api: "/search.json" } }}`.
  - `app/search.json/route.ts`:
    - exports `dynamic = "force-static"` and `revalidate = false`;
    - `GET` is the `staticGET` of `createSearchAPI("advanced", { indexes })` from `fumadocs-core/search/server`;
    - `indexes` are the docs pages, `allBoxes` and `allStories`, each mapped to `{ id: url, url, title, description, structuredData }`. Box URLs are `/docs/boxes/<kind>/` with `summary` as the description; story URLs are `/stories/<slug>/`.
  - `/docs/boxes/<kind>/`, inside `DocsPage` with `toc={box.toc}`:
    - `DocsTitle` is `title`; `DocsDescription` is `summary`;
    - a meta row holds a `Badge` with the category label, a `Badge` "Model only" when `model_only`, mono text "Real mode: {real_default}", and "Alternatives: a, b" when `real_alternatives` is non-empty;
    - `DocsBody` renders the MDX body with `defaultMdxComponents`;
    - straight after the body, so it sits under the body's `## Sources` heading (the box bodies say "See the frontmatter list"), comes a `<ul>`. Each source is a link with its title as text and `href = isRepoPath(url) ? repoFileUrl(url) : url`, followed by "(primary)" or "(secondary)" when `kind` is set.
  - `/docs/boxes/`, inside `DocsPage` with `tableOfContent={{ enabled: false }}`:
    - `DocsTitle` "Box reference"; description "Every smart box in FlashSale Lab: what it models, its settings, how it fails and what runs in real mode.";
    - per group from `groupBoxes`: an `<h2>` with the label, then a grid of cards. Each card has the title as a link, the summary, the mono real default and the "Model only" badge.
  - Both box pages export `generateMetadata`, returning `pageMetadata({ title, description, path })`.
  - Site docs. Facts come only from the cited spec sections; links keep trailing slashes.
    - `meta.json`: `{ "title": "Docs", "pages": ["index", "concepts", "run-locally"] }`.
    - `index.mdx`: H2 "Start here", with links to `/docs/concepts/`, `/docs/boxes/`, `/scenarios/` and `/docs/run-locally/`, one line each.
    - `concepts.mdx` (title "Concepts"). Its H2s:
      - "Core concepts": the §6.1 table;
      - "Where numbers come from": exact (modelled), estimated (flow) and measured (real), from §4;
      - "Correctness checks": the §7.5 table;
      - "Determinism": the §5 rule;
      - "Design presets": one paragraph and a link to `/scenarios/#presets`.
    - `run-locally.mdx` (title "Run locally"; description "Real mode runs a design on real software on your machine. It is in development.").
      - `<Callout title="In development">`: the `failcraft` CLI is not released yet.
      - H2s:
        - "What real mode will do": §6.3 steps, condensed, with no command syntax (§8.7 says names may change);
        - "Targets": Docker, own local instances through connection strings, and local Kubernetes (kind or an existing local cluster);
        - "Safety": local targets only, never production or UAT, confirmations before creating anything, cleanup with purge, and no telemetry (§4, §5, §10);
        - "Run the site from source": `git clone https://github.com/failcraft/failcraft`, `make setup`, `make engine-assets`, `pnpm --filter @failcraft/web dev`, and a link to `CONTRIBUTING.md`.

- [ ] **Step 1: Write the failing tests.** Unit tests in `test/boxes.test.ts`, using a fixture of four boxes (a `data` box "Postgres", a `data` box "MySQL", an `edge` box "CDN" and a `traffic` box "Buyers"):
  - `groupBoxes(...).map((g) => g.label)` equals `["Traffic", "Edge", "Data"]`.
  - The Data group's titles equal `["MySQL", "Postgres"]`.
  - `boxFolder(...)` has `index.url === "/docs/boxes/"`, and every item URL matches `/^\/docs\/boxes\/[a-z0-9_-]+\/$/`.

Add to `e2e/docs.spec.ts`:

```ts
import { REPO_URL } from "../lib/site";
import { boxes } from "./content";

const BOX_H2 = ["What it models", "Settings", "Failure modes", "Real mode", "Sources"];
const LABELS = { traffic: "Traffic", edge: "Edge", kubernetes: "Kubernetes", services: "Services", data: "Data" } as const;

test("sidebar lists the docs sections", async ({ page }) => {
  await page.goto("/docs/");
  for (const name of ["Concepts", "Run locally", "Box reference", "Contributing"])
    await expect(page.locator("#nd-sidebar").getByText(name, { exact: true })).toBeVisible();
});

test("box reference groups every box by category", async ({ page }) => {
  await page.goto("/docs/boxes/");
  const present = (Object.keys(LABELS) as (keyof typeof LABELS)[]).filter((c) => boxes().some((b) => b.category === c));
  await expect(page.getByRole("main").getByRole("heading", { level: 2 })).toHaveText(present.map((c) => LABELS[c]));
  for (const b of boxes())
    await expect(page.getByRole("main").getByRole("link", { name: b.title, exact: true }).first()).toHaveAttribute("href", `/docs/boxes/${b.kind}/`);
});

for (const b of boxes()) {
  test(`box ${b.kind} renders with its sources`, async ({ page }) => {
    await page.goto(`/docs/boxes/${b.kind}/`);
    const main = page.getByRole("main");
    await expect(main.getByRole("heading", { level: 1 })).toHaveText(b.title);
    for (const name of BOX_H2) await expect(main.getByRole("heading", { level: 2, name })).toBeVisible();
    for (const s of b.sources)
      await expect(main.getByRole("link", { name: s.title, exact: true }).first())
        .toHaveAttribute("href", /^https?:\/\//.test(s.url) ? s.url : `${REPO_URL}/blob/main/${s.url}`);
  });
}

test("search finds a box through the static index", async ({ page }) => {
  const b = boxes()[0];
  await page.goto("/docs/");
  await page.keyboard.press("ControlOrMeta+K");
  await page.getByRole("dialog").locator("input").fill(b.title);
  await page.getByRole("dialog").getByText(b.title, { exact: true }).first().click();
  await expect(page).toHaveURL(new RegExp(`/docs/boxes/${b.kind}/$`));
});

test("run locally is labelled as in development", async ({ page }) => {
  await page.goto("/docs/run-locally/");
  await expect(page.getByRole("heading", { level: 1, name: "Run locally" })).toBeVisible();
  await expect(page.getByRole("main").getByText("In development").first()).toBeVisible();
});
```

- [ ] **Step 2:** Run `… test`, then build and `e2e -- docs`. Expected: FAIL.
- [ ] **Step 3:** Implement the files above.
- [ ] **Step 4:** Run `… test`, `… build` and `ls apps/web/out/search.json`. Then run `… e2e -- docs`, `… typecheck` and `… lint`. Expected: PASS on the three browsers, and `search.json` is a file. If Next writes it anywhere other than `out/search.json`, rename the route folder until it lands there; the e2e search test is the judge.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Landing page, navigation, footer and 404

**Files:**
- Replace: `apps/web/app/page.tsx`
- Create: `apps/web/components/site-nav.tsx`, `apps/web/components/site-footer.tsx`, `apps/web/app/not-found.tsx`
- Modify:
  - `apps/web/components/top-bar.tsx`, `apps/web/app/layout.tsx` (renders `SiteFooter` after `<main>`), `apps/web/lib/site.ts` and `apps/web/lib/content/stories.ts`;
  - `DESIGN.md`;
  - `apps/web/e2e/shell.spec.ts`: replace its one landing test (the file holds nothing else).
- Test: `apps/web/test/stories.test.ts`, `apps/web/e2e/shell.spec.ts`, `apps/web/e2e/nav.spec.ts`

**Interfaces:**
- Consumes: `REPO_URL` (Task 1); `allStories` (Task 3); `StoryCardView` and `StoryCard` (Task 4).
- Produces:
  - `lib/site.ts`: `NAV_LINKS: { href: string; label: string; external?: boolean }[]`:
    - Scenarios → `/scenarios/`;
    - Docs → `/docs/`;
    - Changelog → `` `${REPO_URL}/releases` `` (external; spec §6.4 lists Changelog);
    - GitHub → `REPO_URL` (external).

    "Run locally" stays a separate outline button linking to `/docs/run-locally/`.
  - `featuredStories<T extends Pick<StoryCard, "presets" | "verified" | "year" | "title">>(stories: T[], n = 3): T[]`. It keeps verified stories that have at least one preset, sorts them by their lowest preset position in `PRESET_IDS` and then by `compareStories`, and takes `n`.
  - `components/site-nav.tsx` (`"use client"`):
    - `DesktopNav()` renders `<nav aria-label="Primary">`, visible from `md` up. Both nav components mark the current section with `aria-current="page"`: Scenarios is current on `/scenarios/` and `/stories/*`, Docs on `/docs/*`.
    - `MobileNav()` is visible below `md`: a Radix `Popover` (from the installed `radix-ui`) whose trigger is a 40×40 icon button with `aria-label="Menu"`. Its content lists `NAV_LINKS` plus "Run locally", closes when a link is clicked, and closes on Escape.
  - TopBar:
    - `sticky top-0 z-40`, with gutters `px-4 sm:px-6`;
    - the brand link and breadcrumb slot unchanged;
    - `DesktopNav`, then the "Run locally" outline button (from `md` up), then `MobileNav`.
  - `components/site-footer.tsx`: a `<footer>` holding:
    - the mark, "Failcraft" and "Apache-2.0";
    - `<nav aria-label="Footer">` with Scenarios, Docs, Changelog and GitHub;
    - the note "Failcraft is not affiliated with the companies named in its stories. Stories summarise public sources."
  - Landing copy, exact. Containers are `max-w-[1440px] px-4 sm:px-8`. The hero `<h1>` is 48/56 (-2.88px) from `md` up and 32/40 below.

| Section | Content |
|---|---|
| Hero | default `Badge` "Open source · Apache-2.0"; `<h1>` "Break systems on purpose."; lede "Failcraft is a set of interactive simulations for experienced engineers. Rebuild a real incident from smart boxes, run it in your browser, and see exactly where correctness breaks."; accent button "Browse scenarios" → `/scenarios/`; outline button "Read the docs" → `/docs/` |
| `<h2>` "What Failcraft is" | "Each simulation recreates a real situation where systems break under pressure. The first, FlashSale Lab, puts 2,000 buyers against 500 headphones in the same second." Then a `<dl>`: **Runs in your browser** "A deterministic Rust engine compiled to WebAssembly. Nothing to install, no accounts." · **Checks correctness** "Every run counts oversold units, duplicate orders, payment mismatches and fairness, not just latency." · **Grounded in real incidents** "Each preset ties to a documented incident, retold from public sources." · **Same seed, same result** "The same design, scenario and seed give identical results in every browser." |
| `<h2>` "How it works" | Three cards. Each has a mono step number in a `<p>` (01, 02, 03), then an `<h3>`. **Simulate** "Start from a design preset or build your own from smart boxes: components that understand the domain, like a stock store that knows it holds stock." · **Break** "Add buyers, inject faults and swap strategies. See where it oversells, double-charges or stalls, and why." · **Prove**, with a default `Badge` "In development": "Run the same design on real Postgres, Valkey and Kafka on your machine with the failcraft CLI, then compare it with the model." |
| `<h2>` "Real incidents, reproducible" | `StoryCardView` for each of `featuredStories(allStories)`, then a link "Browse all {n} stories" → `/scenarios/` |
| CTA card | `<h2>` "Run it on your machine"; "Real mode runs a design on Docker, your own local databases or a local Kubernetes cluster. It never touches remote systems."; outline button "Run locally" → `/docs/run-locally/` |

  - `not-found.tsx`:
    - `<h1>` "Page not found", and the text "This page doesn't exist, or it has moved.";
    - an accent button "Browse scenarios" → `/scenarios/` and an outline button "Read the docs" → `/docs/`;
    - `export const metadata = { title: "Page not found", robots: { index: false } }`.
  - `DESIGN.md`:
    - add the typography row `48 / 56 (-2.88px)`: landing hero title only, weight 600, 32/40 below 768px;
    - replace the TopBar bullet with: "64px, sticky (`z-40`), mark + Failcraft, breadcrumb slot, Scenarios / Docs / Changelog / GitHub links from `md` up and a Run locally outline button; below `md` the links move into a Menu popover";
    - add a Footer bullet: "site-wide; nav links, licence, and the not-affiliated note".

    These additions (the 48/56 hero, the sticky TopBar, the mobile menu and the footer) are accepted by Ruling P4-6.

- [ ] **Step 1: Write the failing tests.** Unit test, added to `test/stories.test.ts`: given four stories (one unverified with presets, one verified with `presets: []`, and verified ones on `09-waiting-room` and on `01-naive-rmw`), `featuredStories(list, 2)` returns the `01` story and then the `09` story.

Rewrite the landing test in `e2e/shell.spec.ts`:

```ts
import { stories } from "./content";

test("landing renders the design system", async ({ page }) => {
  await page.goto("/");
  const main = page.getByRole("main");
  await expect(page.getByRole("heading", { level: 1, name: "Break systems on purpose." })).toBeVisible();
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgb(0, 0, 0)");
  expect(await page.evaluate(() => getComputedStyle(document.body).fontFamily)).toContain("Geist");
  const cta = main.getByRole("link", { name: "Browse scenarios" });
  expect(await cta.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe("rgb(34, 211, 238)");
  for (const step of ["Simulate", "Break", "Prove"]) await expect(main.getByRole("heading", { level: 3, name: step })).toBeVisible();
  const eligible = stories().filter((s) => s.verified && s.presets.length > 0).length;
  await expect(main.getByTestId("story-card")).toHaveCount(Math.min(3, eligible));
  await expect(main.getByRole("link", { name: "Run locally" })).toHaveAttribute("href", "/docs/run-locally/");
});
```

`e2e/nav.spec.ts`:

```ts
import { expect, test } from "@playwright/test";
import { REPO_URL } from "../lib/site";
import { boxes, stories } from "./content";

test("top bar links reach real pages", async ({ page }) => {
  for (const [name, h1] of [["Scenarios", "Scenario library"], ["Docs", "Failcraft docs"]]) {
    await page.goto("/");
    await page.getByRole("navigation", { name: "Primary" }).getByRole("link", { name }).click();
    await expect(page.getByRole("heading", { level: 1, name: h1 })).toBeVisible();
  }
  const nav = page.getByRole("navigation", { name: "Primary" });
  await expect(nav.getByRole("link", { name: "GitHub" })).toHaveAttribute("href", REPO_URL);
  await expect(nav.getByRole("link", { name: "Changelog" })).toHaveAttribute("href", `${REPO_URL}/releases`);
  await page.getByRole("banner").getByRole("link", { name: "Run locally" }).click();
  await expect(page.getByRole("heading", { level: 1, name: "Run locally" })).toBeVisible();
});

test("the current section is marked", async ({ page }) => {
  await page.goto(`/stories/${stories()[0].slug}/`);
  await expect(page.getByRole("navigation", { name: "Primary" }).getByRole("link", { name: "Scenarios" })).toHaveAttribute("aria-current", "page");
});

test("unknown paths get the 404 page", async ({ page }) => {
  const res = await page.goto("/no-such-page/");
  expect(res?.status()).toBe(404);
  await expect(page.getByRole("heading", { level: 1, name: "Page not found" })).toBeVisible();
});

test.describe("phone width", () => {
  test.use({ viewport: { width: 375, height: 812 } });
  test("the menu holds the links and closes after navigating", async ({ page }) => {
    await page.goto("/");
    await expect(page.getByRole("navigation", { name: "Primary" })).toBeHidden();
    await page.getByRole("button", { name: "Menu" }).click();
    await page.getByRole("dialog").getByRole("link", { name: "Docs" }).click();
    await expect(page).toHaveURL(/\/docs\/$/);
    await expect(page.getByRole("dialog")).toHaveCount(0);
  });
  for (const path of ["/", "/scenarios/", `/stories/${stories()[0].slug}/`, "/docs/concepts/", `/docs/boxes/${boxes()[0].kind}/`]) {
    test(`no horizontal scroll on ${path}`, async ({ page }) => {
      await page.goto(path);
      expect(await page.evaluate(() => document.documentElement.scrollWidth)).toBeLessThanOrEqual(375);
    });
  }
});
```

- [ ] **Step 2:** Run `… test`, then build and `e2e -- shell nav`. Expected: FAIL.
- [ ] **Step 3:** Implement the files above. The P1 landing's "Open the lab" button is dropped on purpose: `/lab/toy/` and `/lab/run/` stay reachable by URL for `determinism.spec.ts` but are no longer linked (Task 7 marks them `noindex`). If a docs table overflows at 375px, wrap it in an `overflow-x-auto` container rather than shrinking the text.
- [ ] **Step 4:** Run `… test`, `… build`, `… e2e`, `… typecheck` and `… lint`. Expected: all specs PASS on the three browsers, including P1's `determinism.spec.ts` (see Concurrency if P2a breaks it).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: SEO: metadata, Open Graph images, sitemap, robots, icon

**Files:**
- Create: `apps/web/lib/og.tsx`, `apps/web/app/og.png/route.tsx`, `apps/web/app/stories/[slug]/og.png/route.tsx`, `apps/web/app/sitemap.ts`, `apps/web/public/robots.txt`, `apps/web/app/icon.svg`, `apps/web/app/lab/layout.tsx`
- Modify: `apps/web/lib/seo.ts`, `apps/web/app/layout.tsx`, `apps/web/app/page.tsx`, `apps/web/app/scenarios/page.tsx`, `apps/web/app/stories/[slug]/page.tsx`, `apps/web/app/docs/[[...slug]]/page.tsx`
- Test: `apps/web/test/seo.test.ts`, `apps/web/e2e/seo.spec.ts`

**Interfaces:**
- Consumes: `SITE_URL` (Task 1); `docsSource` (Task 2); `allStories` and `pageMetadata` (Task 3); `allBoxes` (Task 5).
- Produces:
  - `pageMetadata({ title, description, path, image = "/og.png" })` additionally sets `openGraph.images: [{ url: image, width: 1200, height: 630, alt: title }]` and `twitter.images: [image]`. Every page sets its image explicitly, because a page-level `openGraph` replaces the parent's.
  - `sitemapPaths({ stories, boxes, docs }: { stories: { slug: string }[]; boxes: { kind: string }[]; docs: string[] }): string[]` returns `/`, `/scenarios/`, every docs URL, `/docs/boxes/`, `/docs/boxes/<kind>/` and `/stories/<slug>/`, deduplicated and sorted.
  - `lib/og.tsx`: `renderOgImage({ eyebrow, title }: { eyebrow: string; title: string }): Promise<ImageResponse>`.
    - Canvas: 1200×630 on `#000`.
    - Top left: the cyan mark (24px rounded square with an inner cut, scaled ×2) and "Failcraft".
    - The eyebrow in Geist Mono, `#a1a1a1`.
    - The title in Geist SemiBold 64px, `#ededed`, at most 3 lines.
    - At the bottom, `failcraft.vercel.app` in mono, `#8f8f8f`.
    - Fonts are read with `readFile(join(process.cwd(), "node_modules/geist/dist/fonts/geist-sans/Geist-SemiBold.ttf"))` and `…/geist-mono/GeistMono-Regular.ttf`. Text only: no logos.
  - `app/og.png/route.tsx`: `dynamic = "force-static"`; eyebrow "Interactive system simulations"; title "Break systems on purpose."
  - `app/stories/[slug]/og.png/route.tsx`: `dynamic = "force-static"`, plus its own `generateStaticParams` from `allStories`. The eyebrow is `Story · {company} · {year}`, dropping the year when it is null; the title is the story title.
  - `app/sitemap.ts`: `dynamic = "force-static"`; maps `sitemapPaths(...)` to `{ url: SITE_URL + path }`.
  - `public/robots.txt`, exactly three lines:

```text
User-agent: *
Allow: /
Sitemap: https://failcraft.vercel.app/sitemap.xml
```

  - `app/icon.svg`: a 24×24 viewBox with a `#22d3ee` rect (`rx` 7) and a `#0a0a0a` inner rect inset by 7 (`rx` 3): the TopBar mark.
  - `app/lab/layout.tsx` (new; the only file added under `app/lab/`; P1 Ruling R24, Ruling P4-13): `export const metadata: Metadata = { robots: { index: false, follow: false } }` and a layout that returns `children`. It makes `/lab/toy/` and `/lab/run/` `noindex` without touching their pages. They stay unlinked and out of the sitemap.
  - Root `metadata`:
    - `metadataBase: new URL(SITE_URL)`;
    - `title: { default: "Failcraft: break systems on purpose", template: "%s · Failcraft" }`;
    - `description`: the landing lede;
    - `openGraph: { siteName: "Failcraft", type: "website", url: "/", images: [{ url: "/og.png", width: 1200, height: 630 }] }`.
  - Page metadata:
    - the landing page sets only `alternates.canonical: "/"`;
    - the library uses `pageMetadata({ title: "Scenario library", description: <its lede>, path: "/scenarios/" })`;
    - story pages pass `image: "/stories/<slug>/og.png"`;
    - docs pages use the frontmatter title and description, with `path: page.url`.

- [ ] **Step 1: Write the failing tests.**

`test/seo.test.ts`:

```ts
const m = pageMetadata({ title: "Concepts", description: "D", path: "/docs/concepts/" });
expect(m.alternates?.canonical).toBe("/docs/concepts/");
expect(m.openGraph?.images).toEqual([{ url: "/og.png", width: 1200, height: 630, alt: "Concepts" }]);
expect(pageMetadata({ title: "T", description: "D", path: "/stories/x/", image: "/stories/x/og.png" }).twitter?.images).toEqual(["/stories/x/og.png"]);
const paths = sitemapPaths({ stories: [{ slug: "b" }, { slug: "a" }], boxes: [{ kind: "postgres" }], docs: ["/docs/", "/docs/concepts/"] });
expect(paths).toEqual(["/", "/docs/", "/docs/boxes/", "/docs/boxes/postgres/", "/docs/concepts/", "/scenarios/", "/stories/a/", "/stories/b/"]);
```

`e2e/seo.spec.ts`:

```ts
import { expect, test } from "@playwright/test";
import { SITE_URL } from "../lib/site";
import { boxes, stories } from "./content";

const s = stories()[0];
const b = boxes()[0];
const cases: [string, RegExp, string][] = [
  ["/", /^Failcraft: break systems on purpose$/, "/og.png"],
  ["/scenarios/", /^Scenario library · Failcraft$/, "/og.png"],
  [`/stories/${s.slug}/`, /· Failcraft$/, `/stories/${s.slug}/og.png`],
  ["/docs/concepts/", /^Concepts · Failcraft$/, "/og.png"],
  [`/docs/boxes/${b.kind}/`, /· Failcraft$/, "/og.png"],
];

for (const [path, title, image] of cases) {
  test(`metadata on ${path}`, async ({ page }) => {
    await page.goto(path);
    await expect(page).toHaveTitle(title);
    await expect(page.locator('meta[name="description"]')).toHaveAttribute("content", /\S/);
    await expect(page.locator('link[rel="canonical"]')).toHaveAttribute("href", `${SITE_URL}${path}`);
    await expect(page.locator('meta[property="og:image"]').first()).toHaveAttribute("content", `${SITE_URL}${image}`);
  });
}

test("static SEO files are served", async ({ request }) => {
  expect(await (await request.get("/sitemap.xml")).text()).toContain(`<loc>${SITE_URL}/stories/${s.slug}/</loc>`);
  expect(await (await request.get("/robots.txt")).text()).toContain(`Sitemap: ${SITE_URL}/sitemap.xml`);
  for (const png of ["/og.png", `/stories/${s.slug}/og.png`]) {
    const res = await request.get(png);
    expect(res.status()).toBe(200);
    expect(res.headers()["content-type"]).toContain("image/png");
  }
  expect((await request.get("/icon.svg")).ok()).toBe(true);
});

test("the 404 page is not indexed", async ({ page }) => {
  await page.goto("/no-such-page/");
  await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /noindex/);
});

test("the dev lab pages are not indexed", async ({ page }) => {
  for (const path of ["/lab/toy/", "/lab/run/"]) {
    await page.goto(path);
    await expect(page.locator('meta[name="robots"]')).toHaveAttribute("content", /noindex/);
  }
});
```

- [ ] **Step 2:** Run `… test`, then build and `e2e -- seo`. Expected: FAIL.
- [ ] **Step 3:** Implement the files above.
- [ ] **Step 4: Verify.**
  - Run `… build`, then `ls apps/web/out/og.png apps/web/out/sitemap.xml apps/web/out/stories/*/og.png | head`. Expected: the files exist under exactly those names. If Next writes `og.png/index.html` or drops the extension, rename the route folders until the files land at these paths; the content-type assertion is the judge.
  - Run `… test`, `… e2e -- seo`, `… typecheck` and `… lint`. Expected: PASS.
  - Open `out/og.png` and one story's `og.png` and check them against the image spec above.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: Site-wide gates: link crawl, accessibility, JS budget, audits

**Files:**
- Create: `apps/web/e2e/crawl.spec.ts`, `apps/web/e2e/a11y.spec.ts`, `apps/web/e2e/budget.spec.ts`
- Modify:
  - `apps/web/package.json`: devDependency `@axe-core/playwright` `^4.14.1`;
  - `CONTRIBUTING.md`;
  - any files the audits below require fixing.

**Interfaces:**
- Consumes: `SITE_URL` (Task 1); `stories()` and `boxes()` (Task 3); every route from Tasks 2–7.
- Produces:
  - `CONTRIBUTING.md`:
    - Replace the "Static site" bullet with: "**Static site:** Next.js `output: 'export'`. No server actions, ISR, middleware or request-time route handlers. A route handler is allowed only as a static GET (`export const dynamic = "force-static"`), which `next build` writes to a file (search index, sitemap, Open Graph images)."
    - Add the repo-map rows `apps/web/content/docs/` (site docs, MDX) and `sims/flashsale/content/` (stories and box reference pages; see the READMEs there).
    - Add one paragraph: "`make test` and the site build both reject content that breaks the frontmatter or section contract, naming the file."

- [ ] **Step 1: Write the failing tests.**

`e2e/crawl.spec.ts` runs on chromium only, because it reads static HTML once:

```ts
import { expect, test } from "@playwright/test";

test.skip(({ browserName }) => browserName !== "chromium", "static HTML is crawled once");

test("every internal link resolves and the sitemap lists exactly the linked pages", async ({ request, baseURL }) => {
  const origin = new URL(baseURL!).origin;
  const isFile = (p: string) => /\.[a-z0-9]+$/i.test(p);
  const seen = new Set<string>();
  const queue = ["/"];
  const problems: string[] = [];
  const images = new Set<string>();
  while (queue.length) {
    const path = queue.shift()!;
    if (seen.has(path)) continue;
    seen.add(path);
    const res = await request.get(path, { maxRedirects: 0 });
    if (res.status() !== 200) { problems.push(`${path} -> ${res.status()}`); continue; }
    const html = await res.text();
    for (const [, raw] of html.matchAll(/<a\b[^>]*?\shref="([^"]+)"/g)) {
      const url = new URL(raw.replaceAll("&amp;", "&"), origin + path);
      if (url.origin !== origin) {
        if (!["https:", "mailto:"].includes(url.protocol)) problems.push(`${path}: unsafe link ${raw}`);
        continue;
      }
      if (!url.pathname.endsWith("/") && !isFile(url.pathname)) problems.push(`${path}: ${raw} lacks a trailing slash`);
      queue.push(url.pathname);
    }
    for (const [, src] of html.matchAll(/<meta property="og:image" content="([^"]+)"/g)) images.add(new URL(src).pathname);
  }
  for (const img of images) {
    const r = await request.get(img);
    if (r.status() !== 200 || !r.headers()["content-type"]?.startsWith("image/png")) problems.push(`og:image ${img}`);
  }
  const sitemap = await (await request.get("/sitemap.xml")).text();
  const listed = [...sitemap.matchAll(/<loc>([^<]+)<\/loc>/g)].map(([, u]) => new URL(u).pathname).sort();
  expect(problems).toEqual([]);
  expect([...seen].filter((p) => !isFile(p)).sort()).toEqual(listed);
});
```

`e2e/a11y.spec.ts`, chromium only:
- For each of `/`, `/scenarios/`, the first story, `/docs/`, `/docs/boxes/`, the first box and `/no-such-page/`:
  - `new AxeBuilder({ page }).withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa"]).analyze()` must give `violations.map((v) => \`${v.id}: ${v.nodes.length}\`)` equal to `[]`;
  - `page.getByRole("heading", { level: 1 })` must have count 1.
- `test("the first Tab reaches the skip link")`: `page.keyboard.press("Tab")` on `/`, then `page.getByRole("link", { name: "Skip to content" })` is focused (`toBeFocused`).
- `test("the menu works from the keyboard")`: at a 375px viewport, focus "Menu" and press Enter, and the dialog is visible; press Escape, and the dialog count is 0 and "Menu" is focused again.
- If a violation comes from Fumadocs markup you cannot change through props, `exclude()` that selector with a comment naming the upstream component. Never exclude Failcraft markup.

`e2e/budget.spec.ts`, chromium only (§8.4):
- `BUDGET = 300 * 1024`.
- For each of `/`, `/scenarios/`, the first story, `/docs/`, `/docs/boxes/` and the first box:
  - read `apps/web/out/<path>index.html`;
  - collect the unique `<script ... src="...">` URLs;
  - sum `gzipSync(readFileSync(join(out, pathname))).length`;
  - `expect(total, srcList).toBeLessThanOrEqual(BUDGET)`.

- [ ] **Step 2:** Add the devDependency, build, and run `… e2e -- crawl a11y budget`. These gates check pages that already exist, so they may pass at once. Expected: every failure is a real defect. Record each one and fix it in Step 3; never weaken the test.
- [ ] **Step 3: Fix and audit.**
  - Fix every crawl, axe and budget failure at its source.
  - If a docs page exceeds the budget, find the largest client chunk (`ls -S apps/web/out/_next/static/chunks | head`). Fix it with dynamic imports or by dropping the offending Fumadocs feature. Never raise `BUDGET`.
  - Run the installed **web-design-guidelines** skill on `apps/web/app` and `apps/web/components`, and fix what it reports for P4 files. List anything deliberately left, with the reason.
  - Take screenshots of `/`, `/scenarios/`, one story, `/docs/` and one box page at 1280×800 and 375×812 into the scratchpad. Compare them with `DESIGN.md` and the mockup: tokens, 12px card radius, `--line` borders, type scale, one accent button per view.
- [ ] **Step 4: Lighthouse, a one-off run that is not a CI gate.**
  - Serve the export: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec serve out -l 4173 &` (the `serve` that is already installed).
  - For `/`, the first story and the first box page, run `PATH=/opt/homebrew/bin:$PATH npx -y lighthouse@13.6.0 http://localhost:4173<path> --preset=desktop --only-categories=performance,accessibility,best-practices,seo --quiet --chrome-flags="--headless=new" --output=json --output-path=<scratchpad>/lh-<n>.json`.
  - If Chrome is not found, set `CHROME_PATH` from `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec node -e "console.log(require('@playwright/test').chromium.executablePath())"`.
  - Expected: performance ≥ 90, accessibility ≥ 95, best practices ≥ 95, SEO ≥ 90. Locally, the canonical points to the production domain, which Lighthouse flags as off-domain.
  - Record the scores in the report, then stop the server.
- [ ] **Step 5:** Update `CONTRIBUTING.md` as specified (re-read it first: P2a may have edited the repo map). Then run, in order, `… test`, `… typecheck`, `… lint`, `… build` and `… e2e`. Expected: every command exits 0 and every spec passes on chromium, firefox and webkit. Do not run `make ci` here: it also builds and tests the Rust lane, which P2a is editing. Report that the controller runs `make ci` after P2a lands, and report any `determinism.spec.ts` failure with its cause.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Self-review notes

- **Spec coverage:**
  - §1–4 (positioning, honesty, no branding):
    - landing copy (Task 6);
    - "coming soon" and "in development" labels (Tasks 3–6);
    - the enforced not-affiliated note and the footer note (Tasks 1, 6);
    - text-only Open Graph images (Task 7).
  - §6.4:
    - top bar with Scenarios, Docs, Changelog, GitHub and Run locally (Task 6);
    - scenario library (Task 4);
    - `/stories/<slug>` with what happened, sources, preset and "Open in workspace" (Task 3);
    - docs with concepts, a page per box, real-mode guide and contributing (Tasks 2, 5);
    - mobile reading (Tasks 6, 8).
  - §7.2 presets (Tasks 1, 4).
  - §7.6 library contents and story rules (Tasks 1, 3, 4).
  - §8.6:
    - static export, Fumadocs and pre-rendered SEO pages (Tasks 2, 7);
    - shadcn, Tailwind and Geist through tokens (all UI tasks);
    - accessibility audit (Task 8).
  - §8.4 bundle budget (Task 8).
  - §9 TypeScript checks: Vitest, Playwright and accessibility (Tasks 1–8).
  - §11 docs at `/docs` (Tasks 2, 5).
- **Deferred:**
  - visual-regression screenshots (§9) → P11; Task 8 only does a manual comparison;
  - docs versioned with releases (§11) → P11;
  - a Changelog page: links to GitHub releases until release-please exists;
  - "how to add a simulation" (§6.4) → `CONTRIBUTING.md`, once the simulation contract settles;
  - CSP and analytics (§10, §8.6) → P11;
  - `/embed` → P10;
  - preset display data moves to `sims/flashsale/ui` when P3 creates it.
- **Types:** `StoryFrontmatter`, `BoxFrontmatter`, `PresetId`, `StoryCard`, `workspaceHref`, `presetById`, `allStories`, `allBoxes`, `docsTree`, `pageMetadata`, `sitemapPaths`, `groupBoxes`, `boxFolder`, `repoFileUrl`, `isRepoPath`, `SITE_URL`, `REPO_URL`, `WORKSPACE_PATH` and `NAV_LINKS` are used with the same names and shapes in every task that consumes them. The e2e helpers `stories()` and `boxes()` return the schema types.
