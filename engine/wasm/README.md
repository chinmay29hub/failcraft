# engine/wasm (`failcraft-engine-wasm`)

wasm-bindgen surface of the engine for the browser (`cdylib`). One file: `src/lib.rs`.

## API

- `engine_info()` - JSON `EngineInfo` (versions, sims, protocol).
- `Runner` - `new(request_json)`, `step(max_events)` returning JSON updates, `is_done()`, `take_frames()` (token frames bytes).
- `take_last_panic()` - message of the last Rust panic; read after a `RuntimeError` trap.

Every fallible path throws a JS `Error`; a panic is a bug that traps the instance.

## Build

`make wasm` (cargo to `wasm32-unknown-unknown`, then `wasm-bindgen --target web` into `packages/engine-wasm/pkg/`); `make engine-assets` also bundles the worker. Needs `make setup` first.

## Used by

`packages/engine-wasm` (output), `packages/engine-client` (worker).

## Gotcha

The `wasm-bindgen-cli` version must match the `wasm-bindgen` entry in `Cargo.lock`; `make setup` installs the right one.
