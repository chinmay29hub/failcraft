# app/docs

Docs section at `/docs/`, backed by fumadocs.

- `layout.tsx` - docs shell and sidebar from `lib/source.ts` (`docsSource`).
- `[[...slug]]/` - renders each page of `content/docs/*.mdx`; params from `docsSource.generateParams()`.
- `boxes/` - box reference index; `boxes/[kind]/` - one page per box kind, from `sims/flashsale/content/boxes/`.

Everything is prerendered. Add a docs page by adding an MDX file and listing it in `content/docs/meta.json`; add a box page by adding `<kind>.mdx` to the sims content folder.
