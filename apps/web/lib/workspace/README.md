# lib/workspace

State and persistence behind the workspace UI.

- `doc.ts` - the workspace document (`request`, `layout`, `name`); the request is the exact engine input. `load.ts` adds auto-layout positions without touching the request.
- `store.ts` - zustand store (doc, run state, sampled tokens, notices). `run-controller.ts` - starts/cancels runs on an engine client and feeds the store. `playback.ts` - animation clock for replay.
- `storage.ts` - Dexie/IndexedDB for saved designs and runs (runs without buckets for listings). `autosave.ts` - debounced save; first save mints the design id and writes `#design=<id>`.
- `fragment.ts` - URL fragment grammar: precedence `d` > `run` > `design` > `preset`; `scenario` only with `preset`; an old `autorun=1` is ignored (opening a link never runs anything). `embed.ts` - embed parsing (design only via fragment).
- `share.ts` - share links (gzip + base64url, size-capped). `files.ts` - import/export of `.json`/gzip run and design files with a decoded-size cap.
- `compare.ts`, `run-label.ts`, `time.ts`, `units.ts` (ms text to integer ns), `tokens.ts` (frame geometry), `profiles.ts` (calibration profiles).

## Contracts

- Seeds, ns times and run files follow `schema/` types; keep encodings stable, saved links and files in the wild depend on them.
- `doc.ts` serialises with sorted keys so equal designs produce equal text.
- Tests: `test/doc.test.ts`, `store.test.ts`, `storage.test.ts`, `fragment.test.ts`, `share.test.ts`, `files.test.ts`, `run-controller.test.ts`, ...
