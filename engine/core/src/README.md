# engine/core/src

One module per concern: `engine.rs` (scheduler, `Model` trait), `time.rs`, `hash.rs`, `rng.rs` (named streams), `dist.rs`, `metrics.rs`, `runner.rs` (`DynRunner`), `tokens.rs` (token frames). `lib.rs` re-exports. See `../README.md`. No wall clock or OS randomness anywhere in here.
