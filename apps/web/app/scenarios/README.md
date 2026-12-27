# app/scenarios

`page.tsx` - the scenario library at `/scenarios/`: the 17 presets with the stories and scenarios that use them, filterable by tag (`?tag=`). Every card links into the workspace with `#preset=...` (see `lib/workspace/fragment.ts`). Edge case: an unknown tag shows an empty state (`e2e/site-qa.spec.ts`).
