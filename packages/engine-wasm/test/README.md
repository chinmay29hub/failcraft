# engine-wasm/test

`determinism.test.ts` - loads the built wasm from `../pkg` and replays every case of every `testdata/goldens/*.json`, asserting the result and output hashes. Run `make wasm`, then `pnpm --filter @failcraft/engine-wasm test`. Proves wasm matches native Rust (`engine/registry/tests/golden.rs`).
