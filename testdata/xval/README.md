# testdata/xval

`flashsale.json` - cross-validation spec comparing the flow engine with the exact engine: seed, per-metric tolerances (`rel` and `abs`), `tiers`, `cases` and `known_gaps` (documented divergences).

- Produced and checked by `sims/flashsale/model/tests/xval.rs`; the tier runs are `#[ignore]`d. Run `make xval`.
- Rendered in the docs by `apps/web/components/docs/xval-table.tsx`.
- Workloads are `testdata/flashsale/scenarios/xval-100k.json` and `xval-1m.json`.

Do not loosen tolerances to make a run pass without understanding the divergence.
