# engine/wasm/src

`lib.rs` only: the wasm-bindgen API (`engine_info`, `Runner::{new, step, is_done, take_frames}`, `take_last_panic`). Errors throw JS `Error`; panics trap. See `../README.md`.
