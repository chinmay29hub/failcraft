# testdata/

Shared JSON fixtures read by Rust tests, TypeScript tests, e2e and the Go CLI. They are inputs and expected outputs, not generated build output (except `goldens/`, regenerated on purpose).

- `goldens/` - determinism goldens: request plus expected result hash per case. Regenerate with `make goldens`.
- `conformance/` - behaviour vectors: preset + patch + expected checks, replayed by the model tests and (real mode) the CLI/services.
- `flashsale/` - the FlashSale product fixtures: presets, scenarios, profiles, catalogue, box defaults, `giant.json`.
- `xval/` - exact vs flow engine cross-validation spec and tolerances.
- `real/` - inputs for real-mode runs and the checkout and fakepay service configs.
- `calibration/` - vectors for calibration profile application and accuracy metrics.

## Rules

- Tests glob `*.json` in some folders (`goldens/`, `conformance/flashsale*`); keep stray files out or give them another extension.
- Changing a preset, scenario or default changes simulation results: update goldens and conformance vectors in the same change, and bump the engine version if a golden hash moves.
- `flashsale/presets`, `scenarios` and `profiles` are copied into the CLI by `make cli-sims`; do not duplicate them elsewhere.
- Seeds are 16-hex-char strings (e.g. `000000000000002a`).
