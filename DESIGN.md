# Failcraft UI design system

Source of truth: the approved mockup [`docs/mockups/workspace-v2.html`](docs/mockups/workspace-v2.html). Tokens live in `apps/web/app/globals.css` and are exposed to Tailwind v4 through `@theme inline`. Component reference: `https://vercel.com/geist/<page>.md` (append `.md` to any Geist docs page). The look is Geist-inspired, not a copy: never use Vercel logos or trade dress.

Dark only for now (`color-scheme: dark`). The brand mark is an original cyan rounded square with an inner cut (`components/top-bar.tsx`).

## Tokens

| Token                                                       | Value                                           | Use                                                   |
| ----------------------------------------------------------- | ----------------------------------------------- | ----------------------------------------------------- |
| `--page`                                                    | `#000`                                          | page background                                       |
| `--bg-100`                                                  | `#0a0a0a`                                       | surfaces: cards, top bar, tabs                        |
| `--gray-100` / `200` / `300` / `400`                        | `#1a1a1a` / `#1f1f1f` / `#292929` / `#2e2e2e`   | hover fill / subtle fill / dot grid / hairline border |
| `--gray-500` / `600` / `700`                                | `#454545` / `#5e5e5e` / `#8f8f8f`               | edges, control outlines, icons                        |
| `--gray-900`                                                | `#a1a1a1`                                       | secondary text                                        |
| `--gray-1000`                                               | `#ededed`                                       | primary text                                          |
| `--accent`                                                  | `#22d3ee`                                       | primary action, selection, live                       |
| `--accent-hover`                                            | `#67e8f9`                                       | primary hover                                         |
| `--accent-fg`                                               | `#001014`                                       | text on accent                                        |
| `--accent-bg` / `--accent-line`                             | `rgba(34,211,238,.08)` / `rgba(34,211,238,.45)` | selected / live fill and outline                      |
| `--red` `#ff6166`, `--green` `#62c073`, `--amber` `#f2a40d` |                                                 | fail, pass, warn                                      |
| `--red-bg` `--green-bg` `--amber-bg`                        | the colour at 10% alpha                         | status fills                                          |
| `--red-line`                                                | `rgba(255,97,102,.45)`                          | failing outline                                       |
| `--line`                                                    | `0 0 0 1px var(--gray-400)`                     | the 1px border (a `box-shadow`, not `border`)         |

Tailwind utilities follow the token names: `bg-bg-100`, `text-gray-900`, `bg-accent`, `text-red`, `shadow-[var(--line)]`.

Tailwind's default palette is reset (`--color-*: initial` at the top of `@theme inline`), so only these tokens exist as colour utilities: classes like `bg-white` or `text-red-500` generate nothing. Add a token here before using a new colour.

## Typography

Geist Sans for text, Geist Mono for numbers, IDs, metrics and code (`font-mono`, `tabular-nums` for changing numbers). Loaded with the `geist` package through `next/font`.

| Size / line       | Use                                 |
| ----------------- | ----------------------------------- |
| 14 / 20           | base UI text, buttons, tabs         |
| 16 / 24           | lede, brand wordmark                |
| 20 / 26 (-0.4px)  | section and card titles, weight 600 |
| 24 / 32           | sub-page headings                   |
| 32 / 40 (-1.28px) | page title, weight 600              |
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
