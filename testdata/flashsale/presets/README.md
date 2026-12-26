# testdata/flashsale/presets

17 designs, numbered `01-naive-rmw` to `17-k8s-retry-amplification`: 01-07 inventory strategies, 08-10 queue, waiting room, lottery, 11-17 Kubernetes cases. Each is a `Design` (`boxes` + links), not a full request.

The id (file name without `.json`) is used by deep links (`#preset=<id>`), stories' `presets:` frontmatter and `cli/` (globs `NN-*.json`). Keep the numbering unique, and update `apps/web/lib/content/presets.ts` and `sims/flashsale/ui/src/presets.ts` when adding one. Editing a file changes results; regenerate goldens.
