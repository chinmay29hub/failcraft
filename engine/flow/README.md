# engine/flow (`failcraft-engine-flow`)

Building blocks for the flow engine, a fast approximate alternative to the exact event engine: requests move as fluid mass, not individual events. Depends only on `failcraft-schema`.

## Files (`src/`)

- `dist.rs` - distributions in `f64` seconds and stratified probes.
- `station.rs` - fluid FIFO station with a stationary (Sakasegawa) wait correction.
- `series.rs` - mass series: delay lines, integer carries, chunked FIFO.
- `estimate.rs` - 90% intervals and statuses for estimated checks.

## Used by

`sims/flashsale/model` (`src/flow/`), which assembles these into the flow model. Docs: `apps/web/content/docs/flow-engine.mdx`. Its accuracy against the exact engine is measured by `make xval` (`testdata/xval/flashsale.json`).

## Test

`cargo test --locked -p failcraft-engine-flow`.

## Contract

Results must be deterministic like the exact engine; carry rounding is integer so totals conserve mass.
