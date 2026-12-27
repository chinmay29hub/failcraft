# apps/web/components

React components for the site. Domain logic lives in `../lib/` and `@failcraft/sim-flashsale-ui`; components render and wire it.

## Top-level files

- `site-nav.tsx`, `site-footer.tsx`, `top-bar.tsx` - site chrome and workspace top bar.
- `json-ld.tsx` - JSON-LD structured data for SEO.
- `story-card.tsx`, `story-library.tsx` - story listing on the home page.
- `open-in-workspace.tsx` - link that builds a workspace deep link.
- `docs-container.tsx`, `stat.tsx` - small shared layout pieces.

## Subfolders

- `ui/` - primitives (button, card, dialog, tabs, ...).
- `charts/` - chart components (`frame`, line, bar, heatmap).
- `workspace/` - the editor (canvas, inspector, results, runs, compare, experiments, report).
- `docs/` - components used inside MDX (`xval-table`).
- `embed/` - the embed player.
- `real/` - real-mode prediction table.

## Conventions

- Files with state, effects or browser APIs start with `"use client"`.
- Tailwind v4 classes; merge with `cn()` from `../lib/utils.ts`.
- Unit tests live in `../test/` (one file per component), not next to the component.
