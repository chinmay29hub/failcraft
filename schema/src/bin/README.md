# schema/src/bin

`export_schemas.rs` - the `export-schemas` binary. Renders each exported type to `schema/generated/<name>.schema.json` with sorted keys (byte-stable); `-- --check` compares without writing and exits non-zero if stale. Run through `make schema` / `make schema-check`. To export a new type, add it to the `files` array here.
