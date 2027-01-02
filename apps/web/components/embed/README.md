# components/embed

`embed-player.tsx` - the player behind `/embed/`: loads a preset or a design from the URL fragment, runs it with the engine client, and shows play/pause, a few stat cards and an "open in workspace" link.

- “Loading player…” sits outside the busy player so assistive technology can announce it while the design loads. Without JavaScript, the workspace link appears instead.
- Never touches storage: saved runs and designs belong to the visitor's browser, not the embedding page (see `../../lib/workspace/embed.ts`).
- A design travels only in the fragment; the query string is read only for `preset` and `scenario`.
- Tests: `test/embed-player.test.tsx`, `test/embed.test.ts`, `e2e/embed.spec.ts`.
