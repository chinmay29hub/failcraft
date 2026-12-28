# apps/web/app

Next.js App Router routes. Everything is statically exported, so pages are server components that prerender, and interactive parts are client components in `../components/`.

## Routes

- `page.tsx` - home page; deep links into the workspace (`#preset=...`; opening a link never runs it).
- `layout.tsx`, `globals.css`, `not-found.tsx`, `icon.svg` - root shell, global styles, 404, favicon.
- `scenarios/` - scenario library; each card opens the workspace on a preset or scenario.
- `sim/flashsale/` - the workspace (design canvas, runs, compare, experiments, report).
- `embed/` - minimal player for embedding a run in a post.
- `docs/` - docs (`[[...slug]]`) and box reference pages (`boxes/`, `boxes/[kind]`), backed by fumadocs.
- `stories/[slug]/` - one page per real-incident story, plus its `og.png` route.
- `lab/toy`, `lab/real`, `lab/run` - developer labs: M/M/1 toy sim, real-mode (local stack) view, and a page that runs a `RunRequest` from the URL fragment (used by the cross-browser determinism e2e).
- `sitemap.ts`, `search.json/route.ts`, `og.png/route.tsx` - SEO and search index, generated at build time.
- `manifest.ts` (web manifest), `llms.txt/` (LLM index), `icon-192.png/`, `icon-512.png/`, `apple-touch-icon.png/` (PNG icons via `lib/icon.tsx`) - static SEO and PWA routes.
- Each route folder has its own README.

## Gotchas

- Only `page`, `layout`, `route` and metadata files belong here; shared code goes in `components/` or `lib/`.
- `lab/` pages are not part of the public nav.
- Page metadata comes from `../lib/seo.ts`; keep titles and descriptions unique per route (`e2e/seo.spec.ts` checks).
- Route handlers must stay static-exportable (no request-time data).
