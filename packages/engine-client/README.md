# @failcraft/engine-client

TypeScript client that runs the Failcraft engine (wasm) in a web worker and, for real mode, talks to a local stack.

## Contents

- `src/client.ts` - `EngineClient` checks `protocol_version` via `info()` before the first run. `run(request, onUpdates, onFrames?)` returns a handle with a `done` promise and `cancel()`. A fatal trap, failed wasm boot, or worker error terminates the worker, sets `client.crashed` to `true`, and rejects pending and subsequent requests. After a fatal trap or failed wasm boot, `error` arrives before `fatal`, so `done` (or `info()`) may reject before `client.crashed` becomes `true`. To detect when `crashed` is ready, register your own `worker.addEventListener("message", ({ data }) => ...)` after calling `createEngineClient(worker)` and react to `data.type === "fatal"` — because it runs after the client's listener, `client.crashed` is already `true` there (do not call `dispose()` before that check). Worker `error` and `messageerror` events need no extra step because they call `crash()` and set `client.crashed` before rejecting pending calls. To recover, create a fresh worker and pass it to `createEngineClient`. `client.dispose()` shuts down the worker without marking a crash.
- `src/protocol.ts` - worker message types and `PROTOCOL_VERSION`. APPEND-ONLY: add message types or optional fields, never change or remove; a breaking change bumps the version here and in `schema/src/lib.rs`.
- `src/worker.ts`, `src/worker-core.ts` - worker entry (imports `@failcraft/engine-wasm`) and its testable message handler.
- `src/frames.ts` - decoder for the token frames buffer (`"FCT1"` header, structure of arrays), mirror of `engine/core/src/tokens.rs`.
- `src/real-client.ts` - client for the local real-mode stack session (exported as `@failcraft/engine-client/real`).
- `scripts/build-worker.mjs` - bundles worker + wasm into `apps/web/public/engine/<engine_version>/` and writes `apps/web/lib/engine-version.generated.ts`.
- `test/` - Vitest tests, including golden replay against `testdata/goldens/`.

## Commands

- `make engine-assets` (wasm then `pnpm --filter @failcraft/engine-client build-worker`).
- `pnpm --filter @failcraft/engine-client test` / `typecheck`.

## Gotchas

- `frames.ts` layout is a frozen format shared with Rust; change both sides and the frame version together.
- The wasm package (`packages/engine-wasm/pkg`) must be built first or the worker build fails.
