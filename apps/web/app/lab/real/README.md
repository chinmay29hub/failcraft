# app/lab/real

`page.tsx` - real mode via `createRealClient` (`@failcraft/engine-client/real`): connects to a session served by the CLI, streams updates, shows checks and `PredictionTable`. Without a session it explains that real mode runs from `failcraft up flashsale`. Tests: `test/real-lab.test.tsx`, `e2e/real.spec.ts`.
