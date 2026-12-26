# components/charts

Chart components for experiments and reports (plain React, no chart library). The compare tab uses uPlot separately in `workspace/compare/compare-charts.tsx`.

- `frame.tsx` - shared chart frame (axes, title, accessible label, empty state).
- `line-chart.tsx`, `bar-chart.tsx`, `heatmap.tsx` - the chart types.

Scales and tick math come from `../../lib/charts/scale.ts`. Data shapes are plain numbers and labels; formatting helpers come from `@failcraft/sim-flashsale-ui` (`format.ts`). Tests: `test/charts.test.tsx`, `test/chart-scale.test.ts`.
