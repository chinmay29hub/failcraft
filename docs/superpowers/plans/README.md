# docs/superpowers/plans - implementation plans and status

One plan per phase, written when its dependencies were done. Start with the roadmap for the dependency graph and parallel lanes. Status below reflects the real code and tests, not the plans' checkboxes.

| Plan | Delivers | Status |
| --- | --- | --- |
| [`roadmap`](2026-11-29-failcraft-roadmap.md) | Phase table, lanes, frozen contracts | Reference |
| [`p1-foundations`](2026-11-29-failcraft-p1-foundations.md) | Monorepo, schema, engine core, toy sim, wasm, web shell, CI | Done |
| [`p2a-architecture-brief`](2026-11-29-failcraft-p2a-architecture-brief.md) | Architecture brief for the exact engine | Reference |
| [`p2a-flashsale-core`](2026-11-29-failcraft-p2a-flashsale-core.md) | FlashSale exact engine, presets 1-4, checks | Done |
| [`p2b-flashsale-stores-async`](2026-11-30-failcraft-p2b-flashsale-stores-async.md) | Stores, queues, outbox, expiry, presets 5-8 | Done |
| [`p2c-flashsale-edge-faults`](2026-11-30-failcraft-p2c-flashsale-edge-faults.md) | CDN, bot filter, waiting room, lottery, faults, presets 9-10 | Done |
| [`p2d-modelled-kubernetes`](2026-11-30-failcraft-p2d-modelled-kubernetes.md) | Modelled nodes, HPA, KEDA, probes, mesh, chaos | Done |
| [`p3a-workspace`](2026-11-29-failcraft-p3a-workspace.md) | Workspace UI: canvas, inspector, results | Done |
| [`p3b-workspace-extras`](2026-11-30-failcraft-p3b-workspace-extras.md) | Workspace extras | Done |
| [`p4-site-content`](2026-11-29-failcraft-p4-site-content.md) | Landing, library, stories, docs | Done |
| [`p5-flow-engine`](2026-11-30-failcraft-p5-flow-engine.md) | Flow engine, cross-validation (`make xval`) | Done |
| [`p6a-real-mode-core`](2026-11-29-failcraft-p6a-real-mode-core.md) | CLI, WASI engine, Compose, services, local API | Done |
| [`p6b-real-mode-own-instance`](2026-11-30-failcraft-p6b-real-mode-own-instance.md) | Own Postgres, async fakepay, fault timeline | Done |
| [`p6c-real-mode-async`](2026-11-30-failcraft-p6c-real-mode-async.md) | Real mode for presets 5-10 | Done |
| [`p7-calibration`](2026-11-30-failcraft-p7-calibration.md) | `failcraft calibrate`, profiles, nightly accuracy | Done |
| [`p8-kubernetes-target`](2026-11-30-failcraft-p8-kubernetes-target.md) | kind target, Helm add-ons, KEDA (task 19 done) | Done; live `make k8s-it` is owner-run |
| [`p9-catalogue-breadth`](2026-11-30-failcraft-p9-catalogue-breadth.md) | Remaining catalogue technologies, real and modelled | Done: includes the Temporal `order_saga` (Docker only) |
| [`p10-experiments-reports-embeds`](2026-11-30-failcraft-p10-experiments-reports-embeds.md) | Parameter sweeps, reports, `/embed` | Done |
| [`p11-launch-readiness`](2026-11-30-failcraft-p11-launch-readiness.md) | Budgets, accessibility, SEO, release pipeline | Partly: budgets, a11y, SEO done; release pipeline (goreleaser, release workflow, `freeze-goldens`) not built |

## Open items (P9)

- **Temporal `order_saga`: built.** Modelled (exact and flow) and real on Docker. Not on Kubernetes; slot saturation and `task_queue_backlog` are not modelled.
- **Real conformance e2e:** `cli/e2e/catalogue_conformance_test.go` exists; two cases are skipped or unjudged with recorded reasons.
- **RAM measurement: pending.** Needs `FAILCRAFT_MEASURE=1 make e2e-real` to write `cli/e2e/measured-ram.json`; research figures remain estimates.

Which technologies run for real today: `apps/web/content/docs/real-catalogue.mdx`.
