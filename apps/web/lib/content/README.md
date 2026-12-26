# lib/content

Helpers for the MDX content in `sims/flashsale/content/` (stories, boxes) and the preset list.

- `schema.ts` - zod frontmatter schemas (`storySchema`, `boxSchema`) used by `source.config.ts`; also frontmatter splitting helpers.
- `stories.ts` - sorting (year desc, undated last), card projection (no MDX body in client props), verified-with-preset selection.
- `boxes.ts` - groups boxes by category, sorted by title.
- `presets.ts` - the 17 preset ids and titles used by the library and deep links.
- `read.ts` - Node-only reader for tests and e2e; `app/` never imports it.

The frontmatter contract is documented in `sims/flashsale/content/stories/README.md` and `.../boxes/README.md`; change schema and docs together. Tests: `test/content-schema.test.ts`, `content-files.test.ts`, `stories.test.ts`, `boxes.test.ts`, `presets.test.ts`.
