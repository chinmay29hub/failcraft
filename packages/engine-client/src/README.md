# engine-client/src

Package source (exports in `../package.json`: `.` is `client.ts`, `./protocol`, `./real`).

- `client.ts` - `createEngineClient(worker)`: info check, run, cancel, crash tracking (`crashed`), dispose.
- `protocol.ts` - worker messages and `PROTOCOL_VERSION`. Append-only.
- `worker.ts` - worker entry: boots wasm, handles messages. `worker-core.ts` - the same logic against an injectable `WasmLike`, so it is unit-testable.
- `frames.ts` - decoder for the `FCT1` token frames buffer (frozen format shared with `engine/core/src/tokens.rs`).
- `real-client.ts` - real-mode client for the CLI-served local stack.

Tests are in `../test/`. The worker file is bundled by `../scripts/build-worker.mjs`, not by Next.
