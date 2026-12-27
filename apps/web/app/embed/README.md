# app/embed

`page.tsx` - `/embed/`, a minimal player (`components/embed/embed-player.tsx`) meant for iframes. It is the only route allowed to be framed (see `scripts/vercel-output.mjs`). It reads `?preset=` and `?scenario=`, or a design from the fragment, and touches no storage.
