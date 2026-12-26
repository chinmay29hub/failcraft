# sims/flashsale/content

MDX content for the website, loaded by `apps/web/source.config.ts`.

- `stories/` - one page per real-world incident; each links presets that reproduce the mechanism.
- `boxes/` - one reference page per smart-box kind.

Each subfolder's README defines its frontmatter contract; `apps/web/lib/content/schema.ts` enforces it and `apps/web/test/content-files.test.ts` checks every file. The `files: ["*.mdx"]` filter keeps READMEs out of the site.
