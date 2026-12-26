# engine-client/test

Vitest tests (`pnpm --filter @failcraft/engine-client test`).

- `client.test.ts` - client against a fake worker, plus golden replay of every `testdata/goldens/*.json` case through the real wasm (run `make wasm` first).
- `real-client.test.ts` - real-mode client with injected fetch/EventSource.

Golden hashes must match the native engine; a mismatch means a determinism break, not a test to loosen.
