# app/stories/[slug]

- `page.tsx` - story page; params from `allStories`. Shows the MDX body, sources and "open in workspace" links; adds JSON-LD.
- `og.png/route.tsx` - per-story 1200x630 social image rendered at build time with `lib/og.tsx`.

Unverified stories (`verified: false`) are labelled as such; do not hide that label.
