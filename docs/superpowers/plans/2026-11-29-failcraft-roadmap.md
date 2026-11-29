# Failcraft Build Roadmap

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md) (approved 2026-11-29)

The spec covers many independent subsystems, so the build is split into **sub-plans**. Each sub-plan produces working, testable software on its own.

**Each sub-plan is written when its dependencies are done.** Its tasks can then use real interfaces instead of guessed ones.

Only P1 is written in full now: [`2026-11-29-failcraft-p1-foundations.md`](2026-11-29-failcraft-p1-foundations.md).

## Sub-plans

| # | Sub-plan | Delivers (testable on its own) | Depends on | Spec |
|---|---|---|---|---|
| **P1** | Foundations and contracts | Monorepo, schema crate (→ JSON Schema + TS), deterministic engine core (time, RNG streams, scheduler, metrics), toy M/M/1 simulation checked against queueing theory, wasm build, worker protocol, web shell with design system and `DESIGN.md`, cross-browser determinism test, CI | — | §5, §8.1–8.6, §9, §11 |
| **P2a** | FlashSale core (exact engine) | Design/scenario schema, typed roles + capability matrix, buyers, LB, checkout (threads + pool), Postgres with strategies 1–4 and isolation levels, simple payment + restore, idempotency, per-user limit, all six checks with witnesses, presets 1–4, goldens, conformance vectors. Brief: [`2026-11-29-failcraft-p2a-architecture-brief.md`](2026-11-29-failcraft-p2a-architecture-brief.md) | P1 + fix wave | §7, §8.3–8.5 |
| **P2b** | FlashSale stores and async | MySQL semantics, row-per-unit SKIP LOCKED, bucketed stock, group commit, PgBouncer, read replicas with lag, Valkey/Lua, queues + workers, outbox + reconciler, reservation TTL + expiry, lock strategies, full fakepay semantics, presets 5–8 | P2a | §7.2–7.3 |
| **P2c** | FlashSale edge and faults | CDN, bot filter, rate limiter, waiting room (all modes), lottery/tokens, bots, client retry/clock-skew behaviours, fault timeline (role-targeted), presets 9–10 | P2b | §7.3–7.4, §7.7 |
| **P2d** | Modelled Kubernetes | Nodes, deployment groups, rolling updates, HPA (exact rules), KEDA, probes, mesh, chaos boxes | P2a | §7.3 |
| **P3** | Workspace UI | React Flow canvas with smart boxes, inspector generated from schema, run/timeline/stats/events/checks, PixiJS tokens, IndexedDB storage, share links, Runs and Compare tabs | P1 (P2 for real data; mocks until then) | §6.2, §6.4, §8.6 |
| **P4** | Site and content | Landing, scenario library, story pages (MDX/Fumadocs), box reference docs, `/docs` | P1 | §6.4, §7.6 |
| **P5** | Flow engine | Rate-based models for every box, cross-validation suite against the exact engine, giant-scale scenarios, "estimated" labelling | P2 | §8.4 |
| **P6** | Real mode on Docker (Go) | `failcraft` CLI, WASI engine build + wazero, Compose rendering, preflight, hardened local API, embedded UI, traffic generator + ledger, reference services (checkout strategies, worker, fakepay, outbox, expiry, reconciler, waiting room, lottery), Toxiproxy faults, otel-lgtm, real correctness checks, own-instance target | P1 contracts; P2 for schedule/checks | §6.3, §8.7, §8.8 |
| **P7** | Calibration | `failcraft calibrate`, profile files, predicted-vs-measured UI, nightly real-vs-model job (key effects gate, accuracy tracked) | P5, P6 | §8.9 |
| **P8** | Kubernetes target | kind auto-create + context guard, Helm rendering, HPA/metrics-server, probes, rolling updates, Envoy Gateway, KEDA, Argo Rollouts, Chaos Mesh, Istio ambient, CloudNativePG, Strimzi | P6 | §7.3, §8.7 |
| **P9** | Catalogue breadth | All non-"later" alternatives (§12 step 8): data, messaging, edge, Debezium, Temporal, plus models for model-only boxes | P6, P8 | §7.3, §7.7 |
| **P10** | Experiments, reports, embeds | Parameter sweeps in parallel workers, Markdown/PDF reports, `/embed` player | P3 | §8.6 |
| **P11** | Launch readiness | Performance budgets, accessibility audit, SEO, versioned engine assets policy, release pipeline (GoReleaser, Homebrew, cosign), docs polish | all | §8.4, §10, §11 |

## Parallel lanes

After P1 freezes the contracts (schemas, metric IDs, worker protocol, golden-file format), three lanes run at the same time:

- **Lane Rust:** P2a → P2b → P2c (P2d can run alongside P2b), then P5.
- **Lane Web:** P3 + P4, then P10.
- **Lane Go:** P6 (services and CLI skeleton first; the wazero pieces once P2 lands), then P8, then P9.

P7 joins once P5 and P6 are done. P11 runs last.

## Contracts frozen by P1

Every later plan must respect these:

- **Formats:** wire and file formats are Rust types in `schema/`. They generate `schema/generated/*.schema.json` and `@failcraft/schema-ts`. Seeds are 16-char lowercase hex strings. Times are integer nanoseconds.
- **Metric IDs:** `name{label="value",...}`, with labels sorted. The same IDs are used by modelled and real modes.
- **Worker protocol:** `@failcraft/engine-client` `protocol.ts`.
- **Goldens:** `testdata/goldens/*.json`, holding the request plus the expected `result_hash` and `events_processed`. Rust, wasm and browsers must all match them.
- **Engine assets:** versioned at `apps/web/public/engine/<engine_version>/`.

## Launch

The owner decides when to go public. Every sub-plan must leave the live site deployable.
