# workspace/results

Result views for the current or a loaded run.

- `stat-cards.tsx` - headline numbers (which stats and formats come from `sims/flashsale/ui`).
- `timeline.tsx` - time series with violation markers.
- `checks-panel.tsx` - invariant checks (Oversold, etc.) with PASS/FAIL and witnesses.
- `events-panel.tsx` - notable events during the run.

Data comes from the store's `RunSummary` and buckets; parsing is in `sims/flashsale/ui/src/results.ts`. Test: `test/results.test.tsx`.
