# testdata/calibration

Vectors for calibration profiles (measured component timings that replace published defaults).

- `apply-profile.json` - cases applying a profile to a design and the expected number of changed fields; used by the CLI and UI (`cli/internal/calibrate`, `sims/flashsale/ui`).
- `accuracy-metrics.json` - the list of metric ids that get accuracy labels (`sims/flashsale/ui/test/prediction.test.ts`).
- `invalid-profiles.json` - a base profile plus patches (`set`) that must be rejected with the stated error.

Profile schema: `schema/generated/profile.schema.json` (Rust: `schema/src/profile.rs`). The default profile is `testdata/flashsale/profiles/published.json`.
