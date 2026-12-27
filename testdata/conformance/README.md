# testdata/conformance

Behaviour vectors. Each file has a shared `seed`, `duration_ms`, optional `scenario`, and `cases[]` of `{name, preset, patch, expect}`: take a preset, apply a JSON-pointer `patch` (e.g. `/boxes/3/isolation`), run, and assert the `expect` block (for example `checks.oversold: "fail"`).

Files: `flashsale*.json` (model vectors, replayed by `sims/flashsale/model/tests/conformance.rs`, which reads every file starting with `flashsale`), `checkout.json`, `fakepay.json`, `fakepay-async.json` (real-mode service vectors; the Go services and CLI tests reuse them).

Add a case by appending to the right file; paths are relative to `testdata/`. Keep `expect` to properties that must hold, not exact numbers (exact numbers belong in `../goldens/`).
