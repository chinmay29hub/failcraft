# schema/src

Rust wire and file types (serde + schemars). `lib.rs` re-exports them and defines `SCHEMA_VERSION` and `PROTOCOL_VERSION`.

- `run.rs` - `RunRequest`, `RunUpdate`, `RunSummary`, `EngineInfo`. `dist.rs` - `Dist`. `seed.rs` - 16-hex-char seed. `toy.rs` - toy params.
- `design_file.rs`, `run_file.rs`, `profile.rs` - on-disk formats (design, run, calibration profile).
- `flashsale/` - FlashSale design, scenario, edge, k8s, output and real-mode types.
- `bin/` - `export-schemas` binary.

Changes here ripple to `generated/` and `packages/schema-ts`; run `make schema`. Add optional fields rather than changing meanings.
