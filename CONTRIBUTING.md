# Contributing to Failcraft

Failcraft is licensed under Apache-2.0. Contributions are accepted under the same licence, and dependencies must be OSI-licensed (MIT, Apache-2.0, BSD, ISC, MPL-2.0).

## Prerequisites

- Rust via [rustup](https://rustup.rs). `rust-toolchain.toml` pins the version and the `wasm32-unknown-unknown` target.
- Node 22.12 or newer. Node 26 is recommended: run `nvm use` (or your version manager's equivalent) to pick up `.nvmrc`.
- pnpm 11.22.0 (pinned by `packageManager` in `package.json`). Corepack is not bundled with Node 25 and newer, so install pnpm with `npm i -g pnpm@11.22.0` or the [standalone installer](https://pnpm.io/installation).
- Docker, for the later "real mode" sub-plans. Not needed yet.

## Commands

| Command        | Does                                                                                                                             |
| -------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| `make setup`   | Adds the wasm target, installs `wasm-bindgen-cli` at the `Cargo.lock` version, runs `pnpm install`, installs Playwright browsers |
| `make test`    | Rust tests, builds the wasm engine and worker, then JS tests                                                                     |
| `make e2e`     | Builds the static site and runs Playwright on Chromium, Firefox and WebKit                                                       |
| `make goldens` | Regenerates every golden file (`UPDATE_GOLDENS=1`). Review the diff: a changed golden means changed engine behaviour (see below) |
| `make schema`  | Regenerates JSON Schemas and TypeScript types from the Rust types                                                                |
| `make ci`      | Everything CI runs: fmt, clippy, schema-check, tests, typechecks, lint, e2e                                                      |

Run `make ci` before opening a pull request.

## Repo map

```
Cargo.toml  Makefile  rust-toolchain.toml     # Rust workspace and task runner
package.json  pnpm-workspace.yaml  turbo.json  biome.json
.github/workflows/ci.yml
DESIGN.md                          # UI design system (tokens, rules)
testdata/goldens/                  # golden hashes shared by native, wasm and browser tests (one file per suite)
schema/                            # failcraft-schema: wire and file contracts; generated/*.schema.json
engine/core/                       # failcraft-engine-core: time, RNG, hashing, event engine, runner
engine/registry/                   # failcraft-registry: the sim table and engine version, shared by every binding
engine/wasm/                       # failcraft-engine-wasm: wasm-bindgen bindings
sims/toy/model/                    # failcraft-sim-toy: the toy queue simulation
packages/schema-ts/                # @failcraft/schema-ts: TypeScript types generated from the schemas
packages/engine-wasm/              # @failcraft/engine-wasm: wasm build output (pkg/ is generated) and tests
packages/engine-client/            # @failcraft/engine-client: worker protocol and client
apps/web/                          # @failcraft/web: Next.js static export, Playwright e2e
apps/web/content/docs/              # site docs (MDX)
sims/flashsale/content/            # stories and box reference pages (see the READMEs there)
```

`make test` and the site build both reject content that breaks the frontmatter or section contract, naming the file.

Rust types in `schema/` are the source of truth for the wire format. After changing them run `make schema`; `make schema-check` (part of CI) fails if generated files are stale.

## Determinism rules

The same request (sim, params, seed, duration, options) and engine version must give an identical `result_hash` and `output_hash` natively, in wasm (Node), and in Chromium, Firefox and WebKit.

- **Time** is integer nanoseconds (`u64`). No `f64` time inside the engine.
- **Maths:** no platform transcendental functions in engine logic. Use the `libm` crate (`libm::log`, `libm::exp`, `libm::sqrt`, `libm::cos`).
- **Ordering:** never iterate a `HashMap` or `HashSet` in engine logic. Use `BTreeMap` or `Vec`.
- **Seeds** are serialized as 16-char lowercase hex strings (`"000000000000002a"`), never as JSON numbers.
- **Trace keys** (`Traceable::trace_key`) must identify the entity an event is about, not just its kind, so a change in which entity wins changes `result_hash`.
- **Metric IDs** look like `name{label="value",...}` with labels sorted by key; with no labels, just `name`.
- **JavaScript number limits:** `u64` JSON fields (`*_ns`, `duration_ms`, `max_events`, `events_processed`) must stay at or below 2^53 - 1.
- **Static site:** Next.js `output: 'export'`. No server actions, ISR, middleware or request-time route handlers. A route handler is allowed only as a static GET (`export const dynamic = "force-static"`), which `next build` writes to a file (search index, sitemap, Open Graph images).
- **Engine assets** are versioned: `/engine/<engine_version>/worker.js` and `/engine/<engine_version>/failcraft_engine_wasm_bg.wasm`, where `engine_version` is the `failcraft-engine-wasm` crate version.

## Goldens and the engine version

Every case in `testdata/goldens/*.json` records the `engine_version` it was produced with, the `result_hash` (the event trace) and the `output_hash` (every emitted metrics bucket plus the summary). Native, wasm, engine-client and browser tests all check every case.

If your change alters any golden hash, bump the engine version (the workspace `version` in `Cargo.toml`) in the same change, then run `make goldens`. The engine version names the versioned asset path (`/engine/<engine_version>/`), so one version must never produce two different results. Tests read the expected engine version from the goldens, so a version bump needs only `make goldens`.

## Commit messages

Use [Conventional Commits](https://www.conventionalcommits.org): `type(scope): summary`, for example `feat(engine): add exponential service times` or `fix(web): keep run button enabled after error`. Common types: `feat`, `fix`, `docs`, `test`, `refactor`, `chore`, `ci`.
