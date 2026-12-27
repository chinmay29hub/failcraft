# app/lab

Developer and test pages, not in the public nav (each has its own `layout.tsx` for metadata).

- `toy/` - run the M/M/1 toy sim and look at raw output.
- `real/` - real mode: talks to a local stack started by the `failcraft` CLI and shows predicted vs measured.
- `run/` - runs the `RunRequest` encoded in the URL fragment and prints hashes; used by the cross-browser determinism e2e (`e2e/determinism.spec.ts`).
