# testdata/flashsale

FlashSale fixtures used by the web app, the model tests and the CLI.

- `presets/` - 17 designs, `01-naive-rmw` to `17-k8s-retry-amplification`; each demonstrates one mechanism. Ids are referenced by stories (`sims/flashsale/content/stories`) and deep links (`#preset=<id>`).
- `scenarios/` - traffic and fault scenarios (for example `alibaba-2012-mini`, `k8s-flash-spike`, `redis-failover`); `xval-100k.json` and `xval-1m.json` are the cross-validation workloads.
- `profiles/published.json` - the default calibration profile built from published numbers.
- `catalogue.json` - per-box-kind support matrix (real tech, model/real phase, strategies); checked by `apps/web/test/catalogue-manifest.test.ts`.
- `box-defaults.json` - default settings per box kind; `giant.json` - a very large scenario for flow-engine tests.

## Notes

- Types: `schema/src/flashsale/`. UI imports presets via `sims/flashsale/ui/src/presets.ts`.
- `presets`, `scenarios` and `profiles` are embedded into the CLI by `make cli-sims`. The CLI globs presets by number prefix (`NN-*.json`), so keep numbering unique.
- Editing any file here changes results: re-run `make goldens` and the tests.
