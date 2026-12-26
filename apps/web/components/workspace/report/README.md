# workspace/report

Shareable write-up of a run.

- `report-tab.tsx` - tab and copy/download actions.
- `report-view.tsx` - rendered report.
- `design-diagram.tsx` - static diagram of the design.

Markdown generation and source links are in `lib/report/` (`markdown.ts`, `sources.ts`) and `sims/flashsale/ui/src/report.ts`. Reproduce links keep origin and path only, never a token or fragment. Tests: `test/report-*.test.*`, `test/design-diagram.test.tsx`; e2e: `e2e/report.spec.ts`.
