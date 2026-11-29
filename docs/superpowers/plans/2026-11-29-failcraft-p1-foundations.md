# Failcraft P1: Foundations and Contracts — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build the monorepo foundation and freeze the shared contracts. When this plan is done:

- a deterministic Rust engine runs a toy queueing simulation natively, in WebAssembly, and in every browser, with identical results;
- a Vercel-style web shell shows the result.

**Architecture:**

- Rust crates:
  - `schema` defines every wire/file type and emits JSON Schema.
  - `engine/core` provides time, RNG streams, scheduler and metrics.
  - `sims/toy` is an M/M/1 model used to validate the engine.
  - `engine/wasm` exports a `Runner` through wasm-bindgen.
- TypeScript packages:
  - `@failcraft/schema-ts` holds types generated from the JSON Schema.
  - `@failcraft/engine-wasm` holds the wasm-bindgen output.
  - `@failcraft/engine-client` holds the worker protocol, client, and a bundled worker that the web app loads from a versioned path.
- The Next.js app in `apps/web` is a static export.

**Tech stack:**

| Area | Tools |
|---|---|
| Rust | 1.99.1 · serde · schemars 1.2 · rand_xoshiro 0.8 · libm 0.2 · hdrhistogram 7.6 · wasm-bindgen 0.2.130 |
| JS tooling | Node ≥ 20.18 · pnpm 11 · Turborepo 2 · Biome 2 |
| Web | Next.js 16 (static export) · React 19 · Tailwind CSS 4 · shadcn/ui · `geist` fonts |
| Build and test | esbuild · Vitest 5 · Playwright 1.65 · json-schema-to-typescript 16 |

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md). The roadmap is [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md).

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Leave all changes in the working tree.
- **License:** Apache-2.0 for all project code. Dependencies must be OSI-licensed (MIT, Apache-2.0, BSD, ISC, MPL-2.0).
- **Determinism:** the same request (sim, params, seed, duration, options) and engine version must give an identical `result_hash` natively, in wasm (Node), and in Chromium, Firefox and WebKit.
- **Time:** virtual time is integer nanoseconds (`u64`). No `f64` time inside the engine.
- **Maths:** no platform transcendental maths in engine logic. Use the `libm` crate (`libm::log`, `libm::exp`, `libm::sqrt`, `libm::cos`).
- **Ordering:** never iterate a `HashMap`/`HashSet` in engine logic. Use `BTreeMap`/`Vec`.
- **Seeds:** serialized as **16-char lowercase hex strings** (`"000000000000002a"`), never as JSON numbers.
- **Metric IDs:** `name{label="value",...}`, labels sorted by key. With no labels, just `name`.
- **Static site:** Next.js `output: 'export'`. No server actions, route handlers, ISR or middleware.
- **Engine assets:** served from `/engine/<engine_version>/worker.js` and `/engine/<engine_version>/failcraft_engine_wasm_bg.wasm`. `engine_version` is the `failcraft-engine-wasm` crate version (`0.1.0`).
- **UI look:**
  - Colours: dark by default (page `#000`, surface `#0a0a0a`); accent cyan `#22d3ee` with foreground `#001014`. Red `#ff6166`, green `#62c073` and amber `#f2a40d` are reserved for fail, pass and warn.
  - Type: Geist Sans and Geist Mono. Base text 14px/20px; page title 32px/40px with letter-spacing −1.28px, weight 600.
  - Components: buttons 40px tall with 6px radius; cards 12px radius with 1px borders drawn as `box-shadow: 0 0 0 1px`.
  - No Vercel logo or trade dress.
- **Browsers:** the latest 2 versions of Chrome, Edge, Firefox and Safari.

## Review Focus

These are the inputs most likely to break things for a real user that no feature test would naturally cover. Each one has a pinned test in the owning task.

1. **Seeds above 2^53** (`"ffffffffffffffff"`) must round-trip exactly through JSON, wasm and TypeScript, and replay deterministically. Tests in Task 2 and Task 8.
2. **Malformed or hostile run requests** (bad JSON, unknown sim, wrong schema version) must return a clear error and must never panic or abort the wasm instance. Tests in Task 6 and Task 8.
3. **Runaway simulations,** e.g. an unstable queue with λ > μ, must stop at `max_events` and report `truncated: true` instead of freezing the tab. Tests in Task 6 and Task 9.
4. **Cancelling a long run mid-way** must stop updates promptly, and updates must arrive incrementally rather than all at the end. Test in Task 9.
5. **The production static export** must load the worker and wasm from the versioned path with the correct MIME type, not just the dev server. The test in Task 11 runs against `apps/web/out` served statically.

A sixth case, extreme delays (`schedule_in(u64::MAX)`), must saturate without overflow panics. Test in Task 5.

---

## File map

```
.gitignore  LICENSE  README.md  CONTRIBUTING.md  Makefile  rust-toolchain.toml
Cargo.toml                         # Rust workspace
package.json  pnpm-workspace.yaml  turbo.json  biome.json
.github/workflows/ci.yml
DESIGN.md                          # UI design system (tokens, rules)
testdata/goldens/toy-single-queue.json
schema/                            # crate failcraft-schema
  Cargo.toml  src/lib.rs  src/seed.rs  src/run.rs  src/dist.rs  src/toy.rs
  src/bin/export_schemas.rs  generated/*.schema.json
engine/core/                       # crate failcraft-engine-core
  Cargo.toml  src/lib.rs  src/time.rs  src/hash.rs  src/rng.rs  src/dist.rs
  src/metrics.rs  src/engine.rs  src/runner.rs
engine/wasm/                       # crate failcraft-engine-wasm (cdylib + rlib)
  Cargo.toml  src/lib.rs  src/registry.rs
sims/toy/model/                    # crate failcraft-sim-toy
  Cargo.toml  src/lib.rs  tests/analytic.rs  tests/golden.rs
packages/schema-ts/                # @failcraft/schema-ts
  package.json  tsconfig.json  scripts/gen.mjs  src/generated.ts  src/index.ts  test/types.test.ts
packages/engine-wasm/              # @failcraft/engine-wasm
  package.json  pkg/ (generated, gitignored)  test/determinism.test.ts
packages/engine-client/            # @failcraft/engine-client
  package.json  tsconfig.json  src/protocol.ts  src/client.ts  src/worker-core.ts  src/worker.ts
  scripts/build-worker.mjs  test/client.test.ts
apps/web/                          # @failcraft/web (Next.js static export)
  package.json  next.config.ts  tsconfig.json  components.json  playwright.config.ts
  app/layout.tsx  app/globals.css  app/page.tsx  app/lab/toy/page.tsx
  components/top-bar.tsx  components/ui/*  lib/engine.ts
  e2e/shell.spec.ts  e2e/determinism.spec.ts
```

---

### Task 1: Repository scaffold and tooling

**Files:**
- Create: `.gitignore`, `LICENSE`, `README.md`, `Makefile`, `rust-toolchain.toml`, `Cargo.toml`, `package.json`, `pnpm-workspace.yaml`, `turbo.json`, `biome.json`

**Interfaces:**
- Produces:
  - Cargo workspace members: `schema`, `engine/core`, `engine/wasm`, `sims/toy/model`.
  - pnpm workspaces: `apps/*`, `packages/*`.
  - Make targets: `setup`, `schema`, `schema-check`, `wasm`, `engine-assets`, `test`, `e2e`, `goldens`, `ci`.

- [ ] **Step 1:** The git repo already exists and the owner manages it, so do not run `git init`. Extend the existing `.gitignore` (which has `.superpowers/` and `.DS_Store`) to also cover:
  - `target/`, `node_modules/`, `.next/`, `apps/web/out/`
  - `packages/engine-wasm/pkg/`, `apps/web/public/engine/`
  - `.superpowers/`, `.turbo/`, `playwright-report/`, `test-results/`, `.DS_Store`
- [ ] **Step 2:** Create the remaining files:
  - `LICENSE`: full Apache-2.0 text, copyright "2026 Failcraft contributors".
  - `rust-toolchain.toml`: `channel = "1.99.1"`, `targets = ["wasm32-unknown-unknown"]`, `components = ["rustfmt", "clippy"]`.
  - Root `Cargo.toml`: `[workspace]` with `resolver = "3"`, the four members, and `[workspace.package]` with `edition = "2024"`, `license = "Apache-2.0"`, `version = "0.1.0"`.
  - `package.json`: `"private": true`, `"packageManager": "pnpm@11.22.0"`, `"engines": {"node": ">=20.18"}`, scripts `test` and `lint` delegating to `turbo run test` and `biome check .`.
  - `pnpm-workspace.yaml`.
  - `turbo.json`: tasks `build`, `test`, `gen`.
  - `biome.json`: formatter with 2-space indent and line width 100; ignore generated dirs.
  - `README.md`: one paragraph on what Failcraft is, plus `make setup` / `make test`.
- [ ] **Step 3:** Create a `Makefile` with these targets:

  | Target | Does |
  |---|---|
  | `setup` | `rustup target add wasm32-unknown-unknown`; install `wasm-bindgen-cli` at **exactly** the `wasm-bindgen` version in `Cargo.lock` (`cargo install wasm-bindgen-cli --locked --version $$(cargo metadata --format-version 1 \| jq -r '.packages[]\|select(.name=="wasm-bindgen").version')`); `pnpm install`; `pnpm --filter @failcraft/web exec playwright install` |
  | `schema` | `cargo run -p failcraft-schema --bin export-schemas && pnpm --filter @failcraft/schema-ts gen` |
  | `schema-check` | `cargo run -p failcraft-schema --bin export-schemas -- --check && pnpm --filter @failcraft/schema-ts gen --check`. Each command regenerates in memory and exits non-zero if the files on disk differ. No git needed |
  | `wasm` | `cargo build -p failcraft-engine-wasm --target wasm32-unknown-unknown --release && wasm-bindgen --target web --out-dir packages/engine-wasm/pkg target/wasm32-unknown-unknown/release/failcraft_engine_wasm.wasm` |
  | `engine-assets` | `make wasm && pnpm --filter @failcraft/engine-client build-worker` |
  | `test` | `cargo test --workspace && make engine-assets && pnpm -r test` |
  | `e2e` | `make engine-assets && pnpm --filter @failcraft/web build && pnpm --filter @failcraft/web e2e` |
  | `goldens` | `UPDATE_GOLDENS=1 cargo test -p failcraft-sim-toy --test golden` |
  | `ci` | `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `make schema-check`, `make test`, `pnpm lint`, `make e2e` |
- [ ] **Step 4:** Verify. Run `cargo metadata --format-version 1 >/dev/null`. Expected: it fails only because member crates don't exist yet. Create empty member crates (`cargo new --lib` in each path), then re-run. Expected: exit 0. `pnpm install` exits 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 2: Schema crate (wire and file contracts)

**Files:**
- Create: `schema/Cargo.toml`, `schema/src/lib.rs`, `schema/src/seed.rs`, `schema/src/run.rs`, `schema/src/dist.rs`, `schema/src/toy.rs`
- Test: inline `#[cfg(test)]` modules

**Interfaces:**
- Produces (crate `failcraft_schema`, all `#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]`):
  - `pub const SCHEMA_VERSION: u32 = 1;`
  - `pub struct Seed(pub u64)`: custom serde as a 16-char lowercase hex string. JsonSchema is `{"type":"string","pattern":"^[0-9a-f]{16}$"}`. Also `impl FromStr`/`Display`.
  - `pub enum EngineKind { Exact, Flow }`, serde `rename_all = "snake_case"`.
  - `pub struct RunOptions { pub bucket_ms: u32 /* default 100 */, pub max_events: u64 /* default 50_000_000 */ }` with `#[serde(default)]`.
  - `pub struct RunRequest { pub schema_version: u32, pub sim: String, pub engine: EngineKind, pub seed: Seed, pub duration_ms: u64, pub params: serde_json::Value, #[serde(default)] pub options: RunOptions }`
  - `pub struct HistSummary { pub count: u64, pub p50_ns: u64, pub p95_ns: u64, pub p99_ns: u64, pub max_ns: u64 }`
  - `pub struct BucketSnapshot { pub start_ns: u64, pub end_ns: u64, pub counters: BTreeMap<String, u64>, pub gauges: BTreeMap<String, f64>, pub histograms: BTreeMap<String, HistSummary> }`
  - `pub struct RunSummary { pub engine_version: String, pub sim: String, pub seed: Seed, pub end_time_ns: u64, pub events_processed: u64, pub truncated: bool, pub result_hash: String /* 16-char hex */, pub sim_summary: serde_json::Value }`
  - `pub struct EngineInfo { pub engine_version: String, pub schema_version: u32, pub sims: Vec<String> }`
  - `pub enum RunUpdate { Progress { now_ns: u64, events_processed: u64 }, Metrics { buckets: Vec<BucketSnapshot> }, Done { summary: RunSummary }, Error { message: String } }`, serde `tag = "type"`, `rename_all = "snake_case"`.
  - `pub enum Dist { Constant { ns: u64 }, Uniform { min_ns: u64, max_ns: u64 }, Exponential { mean_ns: u64 }, LogNormal { median_ns: u64, sigma: f64 } }`, serde `tag = "kind"`, `rename_all = "snake_case"`.
  - `pub struct ToyParams { pub arrival_rate_per_s: f64, pub service_rate_per_s: f64 }`

- [ ] **Step 1: Write failing tests** in `seed.rs` and `run.rs`:

```rust
#[test] fn seed_serializes_as_16_hex() {
    assert_eq!(serde_json::to_string(&Seed(42)).unwrap(), "\"000000000000002a\"");
}
#[test] fn seed_max_round_trips() {
    let s: Seed = serde_json::from_str("\"ffffffffffffffff\"").unwrap();
    assert_eq!(s, Seed(u64::MAX));
    assert_eq!(serde_json::to_string(&s).unwrap(), "\"ffffffffffffffff\"");
}
#[test] fn seed_rejects_bad_input() {
    for bad in ["\"2a\"", "\"000000000000002A\"", "\"zzzzzzzzzzzzzzzz\"", "42"] {
        assert!(serde_json::from_str::<Seed>(bad).is_err(), "{bad}");
    }
}
#[test] fn run_update_is_tagged() {
    let u = RunUpdate::Progress { now_ns: 5, events_processed: 2 };
    assert_eq!(serde_json::to_value(&u).unwrap(),
        serde_json::json!({"type":"progress","now_ns":5,"events_processed":2}));
}
#[test] fn run_options_default_when_missing() {
    let r: RunRequest = serde_json::from_value(serde_json::json!({
        "schema_version":1,"sim":"toy.single-queue","engine":"exact",
        "seed":"000000000000002a","duration_ms":1000,"params":{}})).unwrap();
    assert_eq!(r.options, RunOptions { bucket_ms: 100, max_events: 50_000_000 });
}
```

- [ ] **Step 2:** Run `cargo test -p failcraft-schema`. Expected: FAIL (types not defined).
- [ ] **Step 3:** Implement the types above. `Seed` serialize: `format!("{:016x}", self.0)`. Deserialize: require exactly 16 chars, all in `[0-9a-f]`, then `u64::from_str_radix(s, 16)`.
- [ ] **Step 4:** Run `cargo test -p failcraft-schema`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 3: Deterministic primitives (time, hash, RNG streams, distributions)

**Files:**
- Create: `engine/core/Cargo.toml` (deps: `failcraft-schema`, `rand_core`, `rand_xoshiro`, `libm`, `hdrhistogram`, `serde_json`), `engine/core/src/{lib,time,hash,rng,dist}.rs`

**Interfaces:**
- Consumes: `failcraft_schema::Dist`.
- Produces:
  - `pub struct SimTime(pub u64)`, derives `Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Default`.
    - `SimTime::ZERO`
    - `fn from_millis(ms: u64) -> SimTime` (saturating)
    - `fn add_ns(self, ns: u64) -> SimTime` (saturating)
    - `fn as_ns(self) -> u64`
  - `pub fn fnv1a64(bytes: &[u8]) -> u64`
  - `pub fn splitmix64(x: u64) -> u64`
  - `pub struct TraceHasher` with `fn new() -> Self`, `fn write_u64(&mut self, v: u64)` (FNV-1a over the 8 little-endian bytes), `fn finish(&self) -> u64`
  - `pub struct RngStreams { seed: u64 }` with `fn new(seed: u64) -> Self` and `fn stream(&self, key: &str) -> rand_xoshiro::Xoshiro256PlusPlus`
  - `pub fn unit_f64(rng: &mut impl rand_core::RngCore) -> f64`, returning a value in [0, 1)
  - `pub trait SampleNs { fn sample_ns(&self, rng: &mut impl rand_core::RngCore) -> u64; }`, implemented for `failcraft_schema::Dist`

- [ ] **Step 1: Write failing tests:**

```rust
#[test] fn fnv_vectors() {
    assert_eq!(fnv1a64(b""), 0xcbf29ce484222325);
    assert_eq!(fnv1a64(b"a"), 0xaf63dc4c8601ec8c);
    assert_eq!(fnv1a64(b"buyers"), 0xeccd148592af8081);
}
#[test] fn splitmix_vectors() {
    assert_eq!(splitmix64(0), 0xe220a8397b1dcdaf);
    assert_eq!(splitmix64(42), 0xbdd732262feb6e95);
}
#[test] fn same_seed_same_stream() {
    let (mut a, mut b) = (RngStreams::new(42).stream("buyers"), RngStreams::new(42).stream("buyers"));
    for _ in 0..1000 { assert_eq!(a.next_u64(), b.next_u64()); }
}
#[test] fn streams_are_independent() {
    let s = RngStreams::new(42);
    let first: Vec<u64> = { let mut r = s.stream("a"); (0..10).map(|_| r.next_u64()).collect() };
    let mut other = s.stream("b"); for _ in 0..500 { other.next_u64(); }
    let again: Vec<u64> = { let mut r = s.stream("a"); (0..10).map(|_| r.next_u64()).collect() };
    assert_eq!(first, again);
    assert_ne!(first[0], s.stream("b").next_u64());
}
#[test] fn unit_f64_in_range() {
    let mut r = RngStreams::new(1).stream("u");
    for _ in 0..100_000 { let u = unit_f64(&mut r); assert!((0.0..1.0).contains(&u)); }
}
#[test] fn exponential_mean_within_1pct() {
    let mut r = RngStreams::new(7).stream("e");
    let d = Dist::Exponential { mean_ns: 1_000_000 };
    let mean = (0..1_000_000).map(|_| d.sample_ns(&mut r) as f64).sum::<f64>() / 1e6;
    assert!((mean - 1_000_000.0).abs() / 1_000_000.0 < 0.01, "{mean}");
}
#[test] fn lognormal_median_within_1pct() {
    let mut r = RngStreams::new(9).stream("l");
    let d = Dist::LogNormal { median_ns: 2_000_000, sigma: 0.5 };
    let mut v: Vec<u64> = (0..200_001).map(|_| d.sample_ns(&mut r)).collect(); v.sort_unstable();
    assert!((v[100_000] as f64 - 2e6).abs() / 2e6 < 0.01);
}
#[test] fn uniform_and_constant() {
    let mut r = RngStreams::new(3).stream("x");
    assert_eq!(Dist::Constant { ns: 7 }.sample_ns(&mut r), 7);
    for _ in 0..10_000 { let x = Dist::Uniform { min_ns: 10, max_ns: 20 }.sample_ns(&mut r); assert!((10..=20).contains(&x)); }
}
#[test] fn sim_time_saturates() {
    assert_eq!(SimTime(u64::MAX - 1).add_ns(10), SimTime(u64::MAX));
}
```

- [ ] **Step 2:** Run `cargo test -p failcraft-engine-core`. Expected: FAIL.
- [ ] **Step 3:** Implement. The algorithms:
  - `RngStreams::stream(key)`: seed a `Xoshiro256PlusPlus` from 32 bytes. Take `k = fnv1a64(key.as_bytes())`, then four words `w_i = splitmix64(seed ^ k.rotate_left(i*16) ^ i)` for i = 0..4, as little-endian bytes.
  - `unit_f64`: `(rng.next_u64() >> 11) as f64 * (1.0 / (1u64 << 53) as f64)`.
  - Exponential: `-(mean as f64) * libm::log(1.0 - u)`, rounded to nearest, saturating to `u64`.
  - LogNormal: Box–Muller. `z = libm::sqrt(-2.0 * libm::log(1.0 - u1)) * libm::cos(2π u2)`, then `median * libm::exp(sigma * z)`.
  - Uniform: inclusive range via `min + (next_u64() % (max - min + 1))`. Note the modulo bias is acceptable at simulation ranges.
- [ ] **Step 4:** Run `cargo test -p failcraft-engine-core`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 4: Bucketed metrics

**Files:**
- Create: `engine/core/src/metrics.rs`

**Interfaces:**
- Consumes: `failcraft_schema::{BucketSnapshot, HistSummary}`, `SimTime`.
- Produces:
  - `pub fn metric_id(name: &str, labels: &[(&str, &str)]) -> String`
  - `pub struct Metrics` with:
    - `fn new(bucket_ns: u64) -> Self`
    - `fn advance_to(&mut self, now: SimTime)`: closes every bucket whose end ≤ now, including empty ones
    - `fn inc(&mut self, id: &str, n: u64)`
    - `fn set_gauge(&mut self, id: &str, v: f64)`
    - `fn observe_ns(&mut self, id: &str, v: u64)`
    - `fn take_closed(&mut self) -> Vec<BucketSnapshot>`
    - `fn finish(&mut self, end: SimTime) -> Vec<BucketSnapshot>`: closes the partial last bucket with `end_ns = end`
  - Semantics: counters and histograms reset each bucket. Gauges carry their last value into later buckets.

- [ ] **Step 1: Write failing tests:**

```rust
#[test] fn metric_id_sorts_labels() {
    assert_eq!(metric_id("requests_total", &[("outcome","ok"),("box","lb")]), r#"requests_total{box="lb",outcome="ok"}"#);
    assert_eq!(metric_id("queue_depth", &[]), "queue_depth");
}
#[test] fn counters_split_by_bucket_and_gauges_carry() {
    let mut m = Metrics::new(100);
    m.inc("c", 1); m.set_gauge("g", 3.0);
    m.advance_to(SimTime(150)); m.inc("c", 2);
    m.advance_to(SimTime(320));
    let b = m.take_closed();
    assert_eq!(b.len(), 3);
    assert_eq!((b[0].start_ns, b[0].end_ns, b[0].counters["c"]), (0, 100, 1));
    assert_eq!(b[1].counters["c"], 2);
    assert!(!b[2].counters.contains_key("c"));
    assert_eq!(b[2].gauges["g"], 3.0);
}
#[test] fn histogram_percentiles() {
    let mut m = Metrics::new(1_000_000_000);
    for v in 1..=1000u64 { m.observe_ns("lat", v * 1_000); }
    let h = &m.finish(SimTime(10))[0].histograms["lat"];
    assert_eq!(h.count, 1000);
    assert!((h.p50_ns as i64 - 500_000).abs() <= 1_000);
    assert!((h.p99_ns as i64 - 990_000).abs() <= 1_000);
}
#[test] fn finish_closes_partial_bucket() {
    let mut m = Metrics::new(100); m.inc("c", 1);
    let b = m.finish(SimTime(42));
    assert_eq!((b.len(), b[0].end_ns), (1, 42));
}
```

- [ ] **Step 2:** Run `cargo test -p failcraft-engine-core metrics`. Expected: FAIL.
- [ ] **Step 3:** Implement with `BTreeMap`s and `hdrhistogram::Histogram<u64>`, 3 significant figures, auto-resize. Percentiles come from `value_at_quantile`.
- [ ] **Step 4:** Run `cargo test -p failcraft-engine-core metrics`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 5: Scheduler, model trait and engine

**Files:**
- Create: `engine/core/src/engine.rs`, `engine/core/src/runner.rs`

**Interfaces:**
- Consumes: Tasks 3–4; `failcraft_schema::{RunSummary, RunUpdate, Seed}`.
- Produces:
  - `pub trait Traceable { fn trace_key(&self) -> u64; }`
  - `pub trait Model { type Event: Traceable; fn init(&mut self, ctx: &mut Ctx<Self::Event>); fn handle(&mut self, ctx: &mut Ctx<Self::Event>, event: Self::Event); fn sim_summary(&self) -> serde_json::Value; }`
  - `pub struct Ctx<E>` with:
    - `fn now(&self) -> SimTime`
    - `fn schedule_at(&mut self, at: SimTime, event: E)`: clamps `at` to `now` if earlier
    - `fn schedule_in(&mut self, delay_ns: u64, event: E)`: saturating
    - `fn rng(&mut self, key: &str) -> &mut Xoshiro256PlusPlus`: lazily created from `RngStreams`, cached in a `BTreeMap<String, _>`
    - `pub metrics: Metrics`
  - `pub struct EngineOptions { pub end: SimTime, pub max_events: u64, pub bucket_ns: u64 }`
  - `pub enum StepOutcome { Running, Finished { truncated: bool } }`
  - `pub struct Engine<M: Model>` with:
    - `fn new(model: M, seed: Seed, sim: &str, engine_version: &str, opts: EngineOptions) -> Self`: calls `init`
    - `fn step(&mut self, max_events: u64) -> StepOutcome`
    - `fn take_buckets(&mut self) -> Vec<BucketSnapshot>`
    - `fn summary(&self) -> RunSummary`
    - `fn now(&self) -> SimTime`
    - `fn events_processed(&self) -> u64`
  - `pub trait DynRunner { fn step_updates(&mut self, max_events: u64) -> Vec<RunUpdate>; fn is_done(&self) -> bool; }`, with a blanket impl for `Engine<M>`. It emits `Progress` and, if there are closed buckets, `Metrics`. On finish it emits the final buckets and then `Done`.
- Rules:
  - Queue order is `(time, insertion seq)`.
  - Before handling each event: `metrics.advance_to(event.time)`, then `hasher.write_u64(time)`, then `hasher.write_u64(event.trace_key())`.
  - The run finishes when the queue is empty, the next event is after `end`, or `events_processed == max_events`. The last case sets `truncated = true`.
  - `result_hash = format!("{:016x}", hasher.finish() ^ splitmix64(events_processed))`.

- [ ] **Step 1: Write failing tests** with a test-only model that schedules labelled events:

```rust
#[test] fn events_fire_by_time_then_insertion() { /* schedule (10,'a'),(5,'b'),(10,'c') in init; handled order == ['b','a','c'] */ }
#[test] fn stops_at_end_time() { /* event at t=200 with end=100 is never handled; outcome Finished{truncated:false} */ }
#[test] fn step_budget_respected() { /* 5 queued events; step(2) handles exactly 2 and returns Running */ }
#[test] fn max_events_truncates() { /* self-rescheduling model; max_events=1000 → events_processed==1000, summary.truncated==true */ }
#[test] fn schedule_in_saturates() { /* schedule_in(u64::MAX) at now=10 does not panic; event time == SimTime(u64::MAX) */ }
#[test] fn hash_is_deterministic_and_seed_sensitive() { /* random-delay model: same seed → equal result_hash; Seed(1) vs Seed(2) → different */ }
#[test] fn dyn_runner_ends_with_done() { /* step_updates until is_done; last update is RunUpdate::Done with events_processed matching */ }
```

- [ ] **Step 2:** Run `cargo test -p failcraft-engine-core engine`. Expected: FAIL.
- [ ] **Step 3:** Implement. Use `BinaryHeap<Reverse<(u64 time, u64 seq, usize slot)>>` with events stored in a `Vec<Option<E>>` slab, or an equivalent ordered structure. `clippy -D warnings` must stay clean.
- [ ] **Step 4:** Run `cargo test -p failcraft-engine-core`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 6: Toy simulation (M/M/1) with analytic validation and goldens

**Files:**
- Create: `sims/toy/model/Cargo.toml`, `sims/toy/model/src/lib.rs`, `sims/toy/model/tests/analytic.rs`, `sims/toy/model/tests/golden.rs`, `testdata/goldens/toy-single-queue.json`

**Interfaces:**
- Consumes: `Model`, `Ctx`, `Engine`, `Dist` + `SampleNs`, `ToyParams`, `RunRequest`.
- Produces:
  - `pub const SIM_ID: &str = "toy.single-queue";`
  - `pub struct SingleQueue` implementing `Model`, with `fn new(p: &ToyParams) -> Result<Self, String>`.
  - `pub fn build(req: &RunRequest, engine_version: &str) -> Result<Engine<SingleQueue>, String>`. It validates the request: `schema_version == SCHEMA_VERSION`, `sim == SIM_ID`, `engine == Exact`, both rates finite and > 0. It maps `duration_ms` → `end`, `bucket_ms` → `bucket_ns`, `max_events` → `max_events`.
  - Behaviour:
    - Poisson arrivals use RNG stream `"arrivals"`; exponential service uses `"service"`. Single server, FIFO.
    - Metrics: `requests_total{outcome="served"}` counter; `queue_depth` gauge (waiting, not in service); `latency_ns` histogram of time in system.
    - `sim_summary = {"served": u64, "mean_time_in_system_ns": u64}`.
    - Event trace keys: Arrival = 1, Departure = 2.
  - Golden file format: `{"cases":[{"name":string,"request":RunRequest,"result_hash":string,"events_processed":u64}]}`.

- [ ] **Step 1: Write failing tests:**

```rust
// tests/analytic.rs — M/M/1 time in system W = 1/(μ−λ)
#[test] fn mm1_rho_half() { /* λ=500, μ=1000, 600_000 ms, seed 1 → mean_time_in_system_ns within 3% of 2_000_000 */ }
#[test] fn mm1_rho_point_eight() { /* λ=800, μ=1000, 600_000 ms, seed 1 → within 5% of 5_000_000 */ }
#[test] fn rejects_bad_requests() {
    // each returns Err with a message naming the problem:
    // schema_version 99, sim "nope", engine Flow, arrival_rate_per_s 0, service_rate_per_s NaN, params {} (missing fields)
}
#[test] fn unstable_queue_truncates() { /* λ=2000, μ=1000, duration 3_600_000 ms, max_events 100_000 → summary.truncated==true, events_processed==100_000 */ }

// tests/golden.rs
#[test] fn golden_cases_match() {
    // load testdata/goldens/toy-single-queue.json; for each case run build(&case.request,"0.1.0") to end;
    // if env UPDATE_GOLDENS=1 → rewrite file with computed result_hash/events_processed; else assert equality.
}
```

Seed the golden file with one case:
- name `"seed42-l800-m1000-10s"`
- request `{"schema_version":1,"sim":"toy.single-queue","engine":"exact","seed":"000000000000002a","duration_ms":10000,"params":{"arrival_rate_per_s":800,"service_rate_per_s":1000},"options":{"bucket_ms":100,"max_events":50000000}}`
- `result_hash: ""`, `events_processed: 0`

Add a second case with `"seed":"ffffffffffffffff"` and the same params (Review Focus #1).

- [ ] **Step 2:** Run `cargo test -p failcraft-sim-toy`. Expected: FAIL (not implemented).
- [ ] **Step 3:** Implement `SingleQueue` and `build`.
- [ ] **Step 4:** Run `make goldens`, then `cargo test -p failcraft-sim-toy`. Expected: PASS. The golden file now holds non-empty hashes. Run the tests twice to confirm they are stable.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 7: JSON Schema export and TypeScript types

**Files:**
- Create: `schema/src/bin/export_schemas.rs`, `schema/generated/*.schema.json`, `packages/schema-ts/{package.json,tsconfig.json,scripts/gen.mjs,src/generated.ts,src/index.ts,test/types.test.ts}`

**Interfaces:**
- Consumes: the Task 2 types.
- Produces:
  - `schema/generated/` contains `run-request.schema.json`, `run-update.schema.json`, `run-summary.schema.json`, `engine-info.schema.json`, `toy-params.schema.json`, generated with `schemars::schema_for!`, pretty-printed, keys sorted.
  - `@failcraft/schema-ts` exports TS types `RunRequest`, `RunUpdate`, `RunSummary`, `EngineInfo`, `BucketSnapshot`, `HistSummary`, `ToyParams`, `EngineKind`, `Seed` (= `string`).
  - Its `gen` script runs `json-schema-to-typescript` over `schema/generated/*.schema.json` into `src/generated.ts`.
  - **`--check` mode:** both `export-schemas -- --check` and `gen --check` compute their output in memory and compare it with the files on disk. They exit 1 with the differing file names on a mismatch, and write nothing.

- [ ] **Step 1: Write a failing test** `test/types.test.ts`. A Vitest test that type-checks and asserts at runtime:

```ts
import type { RunRequest, RunUpdate } from "../src/index";
import { expectTypeOf, test } from "vitest";
test("seed is a string and updates are a tagged union", () => {
  const r: RunRequest = { schema_version: 1, sim: "toy.single-queue", engine: "exact",
    seed: "000000000000002a", duration_ms: 10, params: {}, options: { bucket_ms: 100, max_events: 1 } };
  expectTypeOf(r.seed).toEqualTypeOf<string>();
  const u: RunUpdate = { type: "progress", now_ns: 1, events_processed: 1 };
  if (u.type === "progress") expectTypeOf(u.now_ns).toEqualTypeOf<number>();
});
```

- [ ] **Step 2:** Run `pnpm --filter @failcraft/schema-ts test`. Expected: FAIL (module missing).
- [ ] **Step 3:** Implement the `export-schemas` binary and the `gen.mjs` script. Run `make schema`.
- [ ] **Step 4:** Run `pnpm --filter @failcraft/schema-ts test` and `make schema-check`. Expected: PASS, and no diff after regenerating.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 8: WASM bindings and cross-target determinism

**Files:**
- Create: `engine/wasm/Cargo.toml` (`crate-type = ["cdylib","rlib"]`, deps `wasm-bindgen = "=0.2.130"`, `failcraft-engine-core`, `failcraft-sim-toy`, `failcraft-schema`, `serde_json`), `engine/wasm/src/{lib,registry}.rs`, `packages/engine-wasm/{package.json,test/determinism.test.ts}`

**Interfaces:**
- Consumes: `DynRunner`; `failcraft_sim_toy::{build, SIM_ID}`.
- Produces:
  - Rust `registry::create_runner(request_json: &str) -> Result<Box<dyn DynRunner>, String>`. It parses JSON (error message prefix `"invalid request: "`), matches on `sim` (unknown → `"unknown sim: <id>"`), and calls `build`.
  - wasm exports:
    - `engine_info() -> String`: JSON `EngineInfo` with `engine_version = env!("CARGO_PKG_VERSION")`, `schema_version = 1`, `sims = ["toy.single-queue"]`
    - `class Runner { constructor(request_json: string) /* throws Error */; step(max_events: number): string /* JSON RunUpdate[] */; is_done(): boolean }`
  - `@failcraft/engine-wasm` exports `pkg/failcraft_engine_wasm.js`, plus the `.wasm` path.
  - Never panic across the boundary. Constructor errors become `JsError`. Set `panic = "abort"` off in the dev profile; release keeps the default.

- [ ] **Step 1: Write a failing test** `packages/engine-wasm/test/determinism.test.ts` (Node, Vitest):

```ts
// initSync({ module: readFileSync(<pkg>/failcraft_engine_wasm_bg.wasm) })
// for each case in testdata/goldens/toy-single-queue.json:
//   const r = new Runner(JSON.stringify(case.request)); loop r.step(100_000) until r.is_done();
//   final Done.summary.result_hash === case.result_hash && events_processed === case.events_processed
test("unknown sim throws a clear error", () => { expect(() => new Runner(JSON.stringify({...valid, sim: "nope"}))).toThrow(/unknown sim: nope/); });
test("bad json throws and the instance stays usable", () => {
  expect(() => new Runner("{not json")).toThrow(/invalid request/);
  /* then a valid golden case still produces the golden hash */
});
test("engine_info lists the toy sim", () => { expect(JSON.parse(engine_info()).sims).toContain("toy.single-queue"); });
```

- [ ] **Step 2:** Run `make wasm && pnpm --filter @failcraft/engine-wasm test`. Expected: FAIL.
- [ ] **Step 3:** Implement the registry and bindings.
- [ ] **Step 4:** Run `make wasm && pnpm --filter @failcraft/engine-wasm test`. Expected: PASS, with hashes identical to the native goldens. Check size with `gzip -c packages/engine-wasm/pkg/*.wasm | wc -c`. Expected: well under 1,500,000 bytes.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 9: Engine client (worker protocol, client, versioned worker bundle)

**Files:**
- Create: `packages/engine-client/{package.json,tsconfig.json,src/protocol.ts,src/client.ts,src/worker-core.ts,src/worker.ts,scripts/build-worker.mjs,test/client.test.ts}`

**Interfaces:**
- Consumes: `@failcraft/schema-ts` types; `@failcraft/engine-wasm` (`engine_info`, `Runner`, init).
- Produces (`protocol.ts`, frozen contract):

```ts
export type ToWorker =
  | { type: "info"; id: number }
  | { type: "run"; id: number; request: RunRequest }
  | { type: "cancel"; id: number };
export type FromWorker =
  | { type: "info"; id: number; info: EngineInfo }
  | { type: "updates"; id: number; updates: RunUpdate[] }
  | { type: "error"; id: number; message: string };
```

- `client.ts`:
  - `createEngineClient(worker: WorkerLike): EngineClient`
  - `EngineClient { info(): Promise<EngineInfo>; run(req: RunRequest, onUpdates: (u: RunUpdate[]) => void): RunHandle; dispose(): void }`
  - `RunHandle { done: Promise<RunSummary>; cancel(): void }`
  - `WorkerLike { postMessage(m: ToWorker): void; addEventListener(t: "message", f: (e: { data: FromWorker }) => void): void; terminate(): void }`
- `worker-core.ts`: `createWorkerHandler(wasm: { engine_info(): string; Runner: new (json: string) => { step(n: number): string; is_done(): boolean } }, post: (m: FromWorker) => void, opts?: { chunkEvents?: number /* default 20_000 */ }): (m: ToWorker) => void`
  - It steps in chunks.
  - It yields between chunks with `setTimeout(0)` so cancel messages are processed.
  - It batches updates per chunk.
  - A cancel stops the loop and posts no further updates for that id.
- `build-worker.mjs`:
  - Bundles `src/worker.ts` with esbuild (format `esm`, target `es2022`).
  - Copies the bundle and the `.wasm` into `apps/web/public/engine/<engine_version>/` as `worker.js` and `failcraft_engine_wasm_bg.wasm`.
  - `engine_version` is read from `engine/wasm/Cargo.toml`.
  - The worker loads the wasm via `new URL("./failcraft_engine_wasm_bg.wasm", import.meta.url)`.

- [ ] **Step 1: Write failing tests** `test/client.test.ts`. Use an in-process fake `WorkerLike` wired to `createWorkerHandler` with the real wasm (initialised as in Task 8).

```ts
test("golden run resolves with golden hash", async () => { /* run case 0 → (await done).result_hash === golden */ });
test("updates arrive incrementally", async () => { /* chunkEvents 5_000 on the 10s case → onUpdates called ≥ 3 times before done */ });
test("cancel stops updates and rejects done", async () => {
  /* λ=800 μ=1000 duration 3_600_000 ms; cancel after first onUpdates; wait 100 ms;
     no further onUpdates; done rejects with /cancelled/ */
});
test("runaway sim finishes truncated", async () => { /* λ=2000 μ=1000 long duration max_events 100_000 → summary.truncated true */ });
test("bad request surfaces error", async () => { /* sim "nope" → done rejects /unknown sim/ */ });
```

- [ ] **Step 2:** Run `pnpm --filter @failcraft/engine-client test`. Expected: FAIL.
- [ ] **Step 3:** Implement `protocol.ts`, `client.ts`, `worker-core.ts`, `worker.ts` (wasm init + `self.onmessage` → handler), and `build-worker.mjs`.
- [ ] **Step 4:** Run `pnpm --filter @failcraft/engine-client test && make engine-assets`. Expected: PASS, and `apps/web/public/engine/0.1.0/{worker.js,failcraft_engine_wasm_bg.wasm}` exist.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 10: Web shell and design system

**Files:**
- Create: `apps/web/{package.json,next.config.ts,tsconfig.json,components.json,app/layout.tsx,app/globals.css,app/page.tsx,components/top-bar.tsx,components/ui/*,playwright.config.ts,e2e/shell.spec.ts}`, `DESIGN.md`

**Interfaces:**
- Produces:
  - `next.config.ts`: `{ output: "export", images: { unoptimized: true }, trailingSlash: true }`.
  - CSS variables in `globals.css`, exposed to Tailwind v4 via `@theme inline`. The values come from [`docs/mockups/workspace-v2.html`](../../mockups/workspace-v2.html):
    - `--page`, `--bg-100`, `--gray-100`…`--gray-1000`
    - `--accent`, `--accent-hover`, `--accent-fg`, `--accent-bg`, `--accent-line`
    - `--red`, `--green`, `--amber` with their `-bg` variants
  - Fonts: `geist` package (`GeistSans`, `GeistMono` via next/font). In `@theme inline`, use the **literal** family names (`"Geist", "Geist Fallback"`), not `var(--font-geist-sans)`. This is a known Tailwind v4 + shadcn bug.
  - shadcn/ui components: `button` (default variant = accent, 40px, radius 6px), `badge`, `card` (radius 12px, `box-shadow: 0 0 0 1px var(--gray-400)`), `tabs`.
  - `TopBar`: mark + "Failcraft" wordmark, breadcrumb slot, right-side links (Scenarios, Docs, GitHub) and a "Run locally" button. Height 64px.
  - `app/page.tsx`: landing with `<h1>Failcraft</h1>`, a lede, a primary button "Open the lab" → `/lab/toy/`.
  - `DESIGN.md`: tokens table, type scale (14/16/20/24/32), spacing (4px grid), radii (6/12), components rules, colour semantics, do/don't (no Vercel logos; no colour-only status; min text 12px), reference to the mockup and `https://vercel.com/geist/<page>.md`.

- [ ] **Step 1: Write a failing e2e test** `e2e/shell.spec.ts`. The Playwright `webServer` runs `npx serve out -l 4173`.

```ts
test("landing renders the design system", async ({ page }) => {
  await page.goto("/");
  await expect(page.getByRole("heading", { level: 1, name: "Failcraft" })).toBeVisible();
  expect(await page.evaluate(() => getComputedStyle(document.body).backgroundColor)).toBe("rgb(0, 0, 0)");
  const btn = page.getByRole("link", { name: "Open the lab" });
  expect(await btn.evaluate((el) => getComputedStyle(el).backgroundColor)).toBe("rgb(34, 211, 238)");
  expect(await page.evaluate(() => getComputedStyle(document.body).fontFamily)).toContain("Geist");
});
```

- [ ] **Step 2:** Run `pnpm --filter @failcraft/web build && pnpm --filter @failcraft/web e2e -- shell`. Expected: FAIL.
- [ ] **Step 3:** Implement the shell, tokens, components and `DESIGN.md`. Then run the installed **web-design-guidelines** skill on `apps/web/app` and `apps/web/components`, and fix what it reports.
- [ ] **Step 4:** Run `pnpm --filter @failcraft/web build && pnpm --filter @failcraft/web e2e -- shell`. Expected: PASS on chromium, firefox and webkit, and `apps/web/out/index.html` exists.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 11: Toy lab page and cross-browser determinism (production export)

**Files:**
- Create: `apps/web/lib/engine.ts`, `apps/web/app/lab/toy/page.tsx`, `apps/web/e2e/determinism.spec.ts`

**Interfaces:**
- Consumes: `createEngineClient`; the assets at `/engine/0.1.0/`; the golden file.
- Produces:
  - `lib/engine.ts`: `getEngineClient(): EngineClient`, a lazy singleton creating `new Worker("/engine/" + ENGINE_VERSION + "/worker.js", { type: "module" })`. `ENGINE_VERSION` is generated at build time from `engine/wasm/Cargo.toml`.
  - `/lab/toy/` page (client component, inside the TopBar layout):
    - inputs for λ, μ, duration and seed, defaulting to the golden case 0 values;
    - a **Run** button (accent);
    - `data-testid="status"` showing `"Idle" | "Running" | "Done" | "Error: …"`;
    - `data-testid="events"` showing events processed;
    - `data-testid="result-hash"`;
    - a small table of the latest bucket's counters, gauges and latency p50/p95/p99.

- [ ] **Step 1: Write a failing e2e test** `e2e/determinism.spec.ts`. It runs on all three Playwright projects.

```ts
import golden from "../../../testdata/goldens/toy-single-queue.json";
for (const c of golden.cases) test(`golden ${c.name} matches in this browser`, async ({ page }) => {
  await page.goto("/lab/toy/");
  await page.getByLabel("Seed").fill(c.request.seed);
  await page.getByRole("button", { name: "Run" }).click();
  await expect(page.getByTestId("status")).toHaveText("Done", { timeout: 30_000 });
  await expect(page.getByTestId("result-hash")).toHaveText(c.result_hash);
  await expect(page.getByTestId("events")).toHaveText(String(c.events_processed));
});
```

- [ ] **Step 2:** Run `make e2e`. Expected: FAIL (no page).
- [ ] **Step 3:** Implement `lib/engine.ts` and the lab page.
- [ ] **Step 4:** Run `make e2e`. Expected: all specs PASS on chromium, firefox and webkit **against the static export served by `serve`**.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

### Task 12: CI and contributor docs

**Files:**
- Create: `.github/workflows/ci.yml`, `CONTRIBUTING.md`
- Modify: `2026-11-29-failcraft-design.md` (§11 and §15 item 14: `justfile` → `Makefile`)

**Interfaces:**
- Produces:
  - A CI workflow on `push` and `pull_request` with one job on `ubuntu-latest`:
    - checkout;
    - Rust 1.99.1 + the wasm32 target (`dtolnay/rust-toolchain`);
    - cargo cache;
    - install `wasm-bindgen-cli` at the `Cargo.lock` version;
    - Node 20 + pnpm (`pnpm/action-setup`);
    - `pnpm install --frozen-lockfile`;
    - `pnpm --filter @failcraft/web exec playwright install --with-deps`;
    - `make ci`.
  - `CONTRIBUTING.md`: repo map (from this plan's file map), prerequisites (Rust via rustup, Node ≥ 20.18, pnpm 11, Docker for later real mode), `make setup / test / e2e / goldens`, the determinism rules (Global Constraints), and conventional commit style.

- [ ] **Step 1:** Write the workflow and `CONTRIBUTING.md`. Update the design doc lines.
- [ ] **Step 2:** Run `make ci` locally. Expected: exit 0 (fmt, clippy, schema-check, unit tests, wasm tests, client tests, lint, e2e on 3 browsers).
- [ ] **Step 3:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Self-review notes

- **Spec coverage:**
  - §5 (static, determinism, licence) → Global Constraints and Tasks 1, 10, 11.
  - §8.4 (integer time, RNG streams, libm, versioned assets, transferable-friendly worker protocol, bundle budget) → Tasks 3, 5, 8, 9.
  - §8.5 (schema source of truth, seeds) → Tasks 2 and 7.
  - §8.6 (Next export, shadcn, Geist, tokens, `DESIGN.md`, accessibility audit) → Task 10.
  - §9 (determinism tests across native, wasm and browsers) → Tasks 6, 8, 11.
  - §11 (monorepo, CI) → Tasks 1 and 12.
- **Deferred:** later sub-plans cover the FlashSale boxes, flow engine, real mode, Kubernetes, content and extras (see the roadmap).
- **Types:** `RunUpdate` variants, `Seed` hex and the `result_hash` format are used identically in Tasks 2, 5, 6, 8, 9 and 11.
