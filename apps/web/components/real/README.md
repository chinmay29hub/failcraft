# components/real

`prediction-table.tsx` - "Predicted vs measured" table for real mode. Shows, per metric, what the engine predicted, what the local stack measured, and the accuracy, with the calibration profile used.

Types come from `@failcraft/schema-ts` (`Prediction`, `ProfileRef`); labels and formatting from `@failcraft/sim-flashsale-ui` (`prediction.ts`). Used by `app/lab/real/`. Test: `test/prediction-table.test.tsx`; e2e: `e2e/real.spec.ts`.
