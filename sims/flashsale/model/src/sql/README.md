# model/src/sql

SQL stock stores in the exact engine.

- `mod.rs` - statement pipeline: row lock, CPU, snapshots, commit.
- `flavor.rs` - read, lock and conflict rules per store kind and isolation level.
- `programs.rs` - statement steps for each (strategy, transaction kind).
- `group_commit.rs` - one coalescing writer per (store, SKU).

Supported combinations are listed in `../capabilities.rs` (mirrored in `sims/flashsale/ui`). Tests: `tests/strategies.rs`, `isolation.rs`, `group_commit.rs`, `mysql.rs`.
