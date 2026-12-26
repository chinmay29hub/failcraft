# app/docs/[[...slug]]

Optional catch-all route: `page.tsx` renders one docs MDX page (or the index at `/docs/`). Static params come from `docsSource.generateParams()`; metadata and JSON-LD use `lib/seo.ts`. Content is `apps/web/content/docs/`.
