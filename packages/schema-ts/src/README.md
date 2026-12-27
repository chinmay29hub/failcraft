# schema-ts/src

- `generated.ts` - GENERATED from `schema/generated/*.schema.json` by `../scripts/gen.mjs`. Never hand-edit.
- `index.ts` - the public re-export list (`export type { ... }`). After adding a Rust type and regenerating, add its name here to expose it.

Regenerate with `make schema`; CI checks with `make schema-check`.
