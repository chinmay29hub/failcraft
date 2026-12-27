# components/ui

Small styled primitives shared across the site: `badge`, `button`, `card`, `command` (cmdk palette), `dialog`, `dropdown-menu`, `popover`, `switch`, `tabs`. Built on Radix UI (`radix-ui`), `class-variance-authority` and Tailwind, in the shadcn style (see `../../components.json`).

- Used by every other components folder; this folder imports nothing from them.
- Variants are defined with `cva` in each file; extend there rather than overriding with ad-hoc classes at call sites.
- Keep primitives free of app logic and of `"use client"` unless they need it.
- Tested indirectly by the component tests in `../../test/` and by `e2e/a11y.spec.ts`.
