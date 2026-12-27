# lib/report

Builds the Markdown report for a run.

- `markdown.ts` - emits safe Markdown: single-line fields with no formatting characters or HTML; reproduce links keep origin and path only (no `?token=`, no fragment).
- `sources.ts` - collects source links: the preset's stories first, then the design's box kinds; first occurrence of each URL wins.

Report content/shape lives in `sims/flashsale/ui/src/report.ts`; the view is `components/workspace/report/`. Tests: `test/report-markdown.test.ts`, `test/report-sources.test.ts`.
