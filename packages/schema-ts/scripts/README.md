# schema-ts/scripts

`gen.mjs` - merges `schema/generated/*.schema.json` into one document with shared `$defs` and compiles it to `../src/generated.ts` with json-schema-to-typescript. `--check` compares with the file on disk and exits 1 without writing. Fails on conflicting `$defs` (two Rust types sharing a name). Run via `make schema`.
