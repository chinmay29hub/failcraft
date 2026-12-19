# Failcraft UI design system

Source of truth: the approved mockup [`docs/mockups/workspace-v2.html`](docs/mockups/workspace-v2.html). Tokens live in `apps/web/app/globals.css` and are exposed to Tailwind v4 through `@theme inline`. Component reference: `https://vercel.com/geist/<page>.md` (append `.md` to any Geist docs page). The look is Geist-inspired, not a copy: never use Vercel logos or trade dress.

Dark only for now (`color-scheme: dark`). The brand mark is an original cyan rounded square with an inner cut (`components/top-bar.tsx`).

## Tokens

| Token                                                       | Value                                                     | Use                                                   |
| ----------------------------------------------------------- | --------------------------------------------------------- | ----------------------------------------------------- |
| `--page`                                                    | `#000`                                                    | page background                                       |
| `--bg-100`                                                  | `#0a0a0a`                                                 | surfaces: cards, top bar, tabs                        |
| `--gray-100` / `200` / `300` / `400`                        | `#1a1a1a` / `#1f1f1f` / `#292929` / `#2e2e2e`             | hover fill / subtle fill / dot grid / hairline border |
| `--gray-500` / `600` / `700`                                | `#454545` / `#5e5e5e` / `#8f8f8f`                         | edges, control outlines, icons                        |
| `--gray-900`                                                | `#a1a1a1`                                                 | secondary text                                        |
| `--gray-1000`                                               | `#ededed`                                                 | primary text                                          |
| `--accent`                                                  | `#22d3ee`                                                 | primary action, selection, live                       |
| `--accent-hover`                                            | `#67e8f9`                                                 | primary hover                                         |
| `--accent-fg`                                               | `#001014`                                                 | text on accent                                        |
| `--accent-bg` / `--accent-line`                             | `rgba(34,211,238,.08)` / `rgba(34,211,238,.45)`           | selected / live fill and outline                      |
| `--accent-ring`                                             | `rgba(34,211,238,.12)`                                    | halo around a selected canvas box                     |
| `--red` `#ff6166`, `--green` `#62c073`, `--amber` `#f2a40d` |                                                           | fail, pass, warn                                      |
| `--red-bg` `--green-bg` `--amber-bg`                        | the colour at 10% alpha                                   | status fills                                          |
| `--red-line`                                                | `rgba(255,97,102,.45)`                                    | failing outline                                       |
| `--line`                                                    | `0 0 0 1px var(--gray-400)`                               | the 1px border (a `box-shadow`, not `border`)         |
| `--series-1` … `--series-4`                                 | `#22d3ee` / `#a78bfa` / `#c026d3` / `#60a5fa`             | Chart series 1–4 (Compare), with dash patterns        |
| `--seq-1` … `--seq-7`                                       | `#0e3d7e #1757ac #2370cd #338ced #6aabf1 #9dc8f7 #cce3fd` | Heatmap sequential ramp, low to high (SVG charts)     |
| `--seq-ink-lo` / `--seq-ink-hi`                             | `#ededed` / `#0a0a0a`                                     | Cell text on seq steps 1–3 / 4–7                      |

Tailwind utilities follow the token names: `bg-bg-100`, `text-gray-900`, `bg-accent`, `text-red`, `shadow-[var(--line)]`.

Tailwind's default palette is reset (`--color-*: initial` at the top of `@theme inline`), so only these tokens exist as colour utilities: classes like `bg-white` or `text-red-500` generate nothing. Add a token here before using a new colour.

## Typography

Geist Sans for text, Geist Mono for numbers, IDs, metrics and code (`font-mono`, `tabular-nums` for changing numbers). Loaded with the `geist` package through `next/font`.

| Size / line       | Use                                                    |
| ----------------- | ------------------------------------------------------ |
| 14 / 20           | base UI text, buttons, tabs                            |
| 16 / 24           | lede, brand wordmark                                   |
| 20 / 26 (-0.4px)  | section and card titles, weight 600                    |
| 24 / 32           | sub-page headings                                      |
| 32 / 40 (-1.28px) | page title, weight 600                                 |
| 48 / 56 (-2.88px) | landing hero title only, weight 600, 32/40 below 768px |

Minimum text size is 12px (mono tags). 13px is allowed for helper text and pills.

## Spacing and radii

Spacing is a 4px grid (4, 8, 12, 16, 24, 32, 40). Radii: **6px** for controls (buttons, inputs, zoom groups), **12px** for cards and nodes; 8px for list rows and pills inside cards, `999px` for pills.

## Components (`apps/web/components/ui`, shadcn/ui on Tailwind v4)

- **Button**: 40px tall (`sm` 32px), 6px radius, weight 500. `default` is the accent fill; `outline` is `bg-100` with the `--line` border; `ghost` is text only. One accent button per view. Render a link as a button with `asChild`.
- **Badge**: 28px pill, 13px text, `--line` border. Variants `accent`, `red`, `green`, `amber` for live, fail, pass and warn.
- **Card**: `--bg-100`, 12px radius, `box-shadow: 0 0 0 1px var(--gray-400)`.
- **Tabs**: 48px bar on `--bg-100`, hairline bottom border, active tab has a 2px `--gray-1000` underline.
- **TopBar**: 64px, sticky (`z-40`), mark + Failcraft, breadcrumb slot, Scenarios / Docs / Changelog / GitHub links from `md` up and a Run locally outline button; below `md` the links move into a Menu popover.
- **Footer**: site-wide; nav links, licence, and the not-affiliated note.

**Docs (Fumadocs UI).** `/docs` uses Fumadocs' `DocsLayout`. Its colours are the `--color-fd-*` variables in `globals.css`, mapped onto the tokens above. Primary maps to the accent, so the active sidebar item is cyan. Never import a Fumadocs colour preset. The `dark` class on `<html>` is there only so Fumadocs' Shiki colours apply; the site stays dark-only. `--fd-banner-height: 64px` keeps the sidebar and TOC under the sticky TopBar.

## Workspace components (`apps/web/components/workspace`)

- **Smart-box node**: 200px wide, 136px min height, 12px radius, `--line` border. Icon tile, label, 13px mono live lines (`tabular-nums`; `warn` amber, `fail` red); a failing box also gets a red tile and a `HOT` tag. Selected: 1.5px accent ring plus a 6px `--accent-ring` halo. Keyboard focus shows the 2px accent outline.
- **Inspector radio cards and segmented control**: radio cards are 12px-padded rows (title, 13px help) with an accent-bg checked state; the segmented control is joined 36px buttons whose focus ring sits inside (`outline-offset: -2px`). Both are Radix radio groups, named by a label id.
- **Number field with unit**: right-aligned 36px mono input with a 24px unit slot (`ms`, `s`). It keeps what you typed, commits only a valid parse, and shows the error in red text below. Nullable fields add a "No limit" checkbox.
- **Timeline (native range plus markers)**: a native range input (24px target) over a 4px accent track, with 24px marker buttons for violations. Markers closer than 24px are thinned so targets never overlap; the first one carries a red time-and-label callout.
- **Stat card states**: label, 32/40 value, 13px footnote. `fail` tints the card red and adds an icon and screen-reader text; `warn` colours the value amber with an icon and screen-reader text. Values follow the playhead and are not a live region.
- **Check badge**: a mono `PASS`, `FAIL` or `WARN` tag on a tinted background, always before the check name and its value.
- **Estimated numbers** use an `≈` prefix and screen-reader text that says "estimated". Use a neutral grey `Estimated` badge and show the 90% interval beneath each estimated check value. Amber signals a warning.
- **Request token**: a 3px dot (PixiJS, screen space, so it stays 3px at every zoom) on a layer above the canvas that takes no pointer events and is `aria-hidden`. Moving and ok are `--accent`, rejected is `--gray-900`, failed is `--red`; a finished dot lingers below its box. The toolbar legend next to "failing path" reads `requests`, or `1 dot = N requests` when a dot stands for more than one. Not mounted under reduced motion or without WebGL; the checks and events carry the same facts in text.
- **Compare chart**: a uPlot line chart per series, 220px tall, 2px lines, no points, cursors synced across charts, axes `--gray-900` and grid `--gray-300`. Run A–D use `--series-1…4` with dashes solid, `6 4`, `2 3`, `8 3 2 3`, so a run is never told apart by colour alone; the legend repeats the swatch with the run's label, name, origin and seed, and the final-values table is the text equivalent.
- **SVG charts** (`apps/web/components/charts`, used by Experiments and Report): `LineChart`, `BarChart` and `Heatmap` draw into a fixed 640-wide `viewBox` at `width="100%"`, with colour only through `var()` in SVG attributes (no `@theme` entries). Axes and tick labels are `--gray-900` (12px Geist Mono, `tabular-nums`), gridlines `--gray-300` at 1px, lines 2px, bars 4px rounded at the free end with a 2px gap. A single series uses `--series-1`, the same colour as Compare's run A; multi-series charts follow Compare's `--series-1…4` with dashes. The heatmap uses `--seq-1…7` (`seqStep` over the data's min and max), prints values when there are 10 columns or fewer (`--seq-ink-hi` on steps 4–7, `--seq-ink-lo` below), shows a missing cell as `--gray-200` with "—", and carries a seven-swatch legend labelled with the min and max. Missing values are a gap in a line, "—" on a bar's baseline, and "— no result" in the tooltip. Every chart is `role="img"` with a name; the screen shows a table view as its text equivalent. No status colours in charts.
- **Event row**: 40px grid row (time, request, operation, detail); a violating row is red on `--red-bg` and carries the "← note" in grey. Rows sit in a real table with a visually hidden header.

## Experiments

- Parameter cards use a labelled select to pick a field. Numeric fields use labelled `From`, `To` and `Steps` inputs. Enumerated fields use a group of labelled checkboxes.
- Metric chips are toggle buttons with `aria-pressed`, a visible focus ring and a filled selected state. The **Points** table is the accessible view of the charts. It carries every metric, the point status and the result hash, with a keyboard-accessible way to open each successful point in the workspace.

## Report and print

- The run report orders its sections as Run, Scenario, Design, Metrics, Charts, Checks, Causal events, Sources and Reproduce. Named tables carry the facts, and **Chart data as a table** exposes the plotted values. The design diagram is an SVG that stays sharp in a PDF. Source and reproduction links are underlined.
- The `@media print` block switches to light surface, text, status and chart tokens. It hides `[data-site-chrome]`, workspace tabs and screen-only report controls. Report tables, chart cards and the design diagram use `break-inside-avoid` to stay together when they fit on a page.

## Embed

- `body:has(#embed-root) [data-site-chrome]` hides the site chrome so the player fills its iframe. The share dialog builds snippets from the canonical site origin (`https://failcraft.vercel.app`) and `/embed/`, with the design in the URL fragment for browser replay.
- P11 security headers must leave `/embed/` frameable from other origins.
- The static build applies Content Security Policy before scripts load. It hashes the inline scripts emitted by the build and blocks inline scripts inserted at runtime.

## Colour semantics

- Accent cyan means "you can act here" or "live": primary buttons, selection, running state.
- Red is failure only, green is pass only, amber is warning only. Do not use them as decoration.
- Grey carries everything else; hierarchy comes from `gray-900` vs `gray-1000`, not from extra hues.

## Do / don't

- Do draw 1px borders with `box-shadow: 0 0 0 1px`, so layout does not shift.
- Do keep focus rings visible (`:focus-visible` uses a 2px accent outline).
- Do pair every status colour with text or an icon (`FAILING`, `OK`), never colour alone.
- Do keep text at 12px or larger.
- Don't use Vercel logos, the triangle, or Vercel marketing styling.
- Don't add a second accent colour or gradients.
- Don't use `border` for cards or controls; use the `--line` shadow.
