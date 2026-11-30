# Failcraft P3b: Workspace extras — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Finish the FlashSale workspace: compare two to four runs side by side, watch sampled requests move across the canvas, export and import run and design files, rename and delete saved designs, and give the Experiments, Calibration and Report tabs real empty states.

**Architecture:**

- **Tokens:** the engine samples request positions and keeps them out of every hash. `engine/core` gets a `Tokens` recorder that packs records into one little-endian buffer. FlashSale records a position wherever its truth ledger already records a domain event, plus one record when the server responds. The wasm `Runner::take_frames()` hands the bytes over, the worker posts them as the reserved `frames` message with the `ArrayBuffer` transferred, and the web app turns them into dot positions with pure functions. A lazily loaded PixiJS layer over React Flow draws the dots.
- **Files:** a new Rust `DesignFile` type (spec §8.5: formats are Rust types) joins P6a's `RunFile`. The browser exports a design file as plain JSON and a run file as gzip JSON (the CLI's `*.failcraft-run.json.gz`). Import checks the generated JSON Schema, then P3a's `parseDoc` / `validateParams`, and never coerces a value.
- **Compare:** FlashSale-specific diffs (metrics, checks, chart series) live in `@failcraft/sim-flashsale-ui`. Generic warnings (seed, scenario, engine version, run length) live in `apps/web`. uPlot draws the charts, loaded only when the Compare tab opens.
- **Storage:** IndexedDB v2 moves run buckets into their own table. Listing runs (Runs tab, Compare picker) then never loads every run's buckets. This is the "metadata-only read" item P3a's final review deferred to P3b.

**Tech stack:**

| Area | Tools |
|---|---|
| Existing | Rust engine (`failcraft-engine-core`, `-registry`, `-engine-wasm`, `-sim-flashsale`, `-schema`) · Next.js 16 static export · React 19 · React Flow 12 · zustand 5 · Dexie 4 · `@cfworker/json-schema` 4 (in `@failcraft/sim-flashsale-ui`) · Vitest 5 · Playwright 1.65 · `@axe-core/playwright` |
| Added | `pixi.js` 8 (MIT; request tokens) · `uplot` 1 (MIT; compare charts) |

Check API details before use: `PATH=/opt/homebrew/bin:$PATH npx ctx7@latest library "PixiJS" "<question>"` / `"uPlot"`, then `… docs <id> "<question>"`. Load the `dataviz` skill before writing chart code (Task 10), and the `building-components` skill for new components.

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md): §4 (labels of origin), §6.2 steps 3, 5 and 7, §6.3 step 7, §6.4, §8.4 (streaming, canvas budget, determinism rules), §8.5, §8.6 (Diagram, Charts, Compare, Accessibility), §10 (imported files validated). Previous plan: [P3a](2026-11-29-failcraft-p3a-workspace.md) (its "Scope: P3a and P3b" section defines this plan). Roadmap: [`2026-11-29-failcraft-roadmap.md`](2026-11-29-failcraft-roadmap.md).

## Scope

**In:**
- Compare tab with A–D runs, uPlot overlays, metric and check diffs, and warnings.
- Engine-side token sampling, `frames` messages, and the PixiJS overlay.
- `DesignFile` type; design and run file export and import.
- IndexedDB v2 (bucket split).
- Design library: rename and delete.
- Empty states for Experiments, Calibration and Report.

**Out, on purpose:**
- Experiments and Report content (P10); Calibration (P7).
- Tokens for runs reopened from storage or imported. Those runs have no frames, and re-running replays them exactly.
- Tokens for a buyer's double-click attempt before its first server event. It appears at its first box.
- CLI `--design` reading a `DesignFile` (proposed for P6b: read `request.params.design`).
- Opening real runs on the workspace canvas: they are labelled and compared, not replayed (predicted vs measured is P7).

## Execution gates

| Gate | Needs | Tasks |
|---|---|---|
| **A** | The P3a final-review fix wave is accepted, so `apps/web` and `sims/flashsale/ui` are idle. That wave also makes `parseDoc` stricter: `request.sim === "flashsale"`, a non-empty `skus` list, at most 10,000 buckets per run, and `max_events` capped. Tasks 1–2 also need a **Rust-lane gap**: no P2b, P2c or P2d task may be in flight in `schema/`, `engine/` or `sims/flashsale/model/` | 1, 2 |
| **B** | Task 2 (wasm exports `take_frames`) | 3 → 4 → 5 |
| **B′** | Task 1 (`design-file.schema.json`, `DesignFile` TS type) | 6 → 7 → 8 |
| **C** | Task 6 (`RunRecord.mode`, `RunMeta`) | 9 |
| **D** | Tasks 5, 8, 9 | 10 → 11 → 12 |

Task 12 runs `make visual`, `make e2e` and `make ci`, which rebuild the wasm. It runs in a Rust-lane gap, with no P6a Task 2–4, 15 or 17 in flight.

## Contracts (read from the landed code, 2026-11-30)

- **Engine core** (`engine/core/src`):
  - `trait Model { type Event; fn init; fn handle; fn sim_summary(&self) -> Value }`.
  - `Engine<M>` keeps `model` private (`engine.rs`). `DynRunner { step_updates(max) -> Vec<RunUpdate>; is_done() }` is implemented for `Engine<M>` in `runner.rs`.
  - `result_hash` folds `(t, trace_key)` of every event. `output_hash` folds every bucket and the summary fields. Nothing else feeds either hash.
- **wasm** (`engine/wasm/src/lib.rs`): `Runner::new(json)` throws an `Error`; `step(max_events: u32) -> String` (JSON `RunUpdate[]`); `is_done()`. The WASI binary (`engine/wasi`) drives the same `DynRunner` and never drains frames.
- **FlashSale model:**
  - `Truth::emit(t_ns, box_ix: u16, buyer: u32, attempt: u32, kind: EvKind) -> Ev` (`truth.rs`) is called for every domain event: `Arrive` and `Rejected(ClientTimeout)` at the buyers box, every DB event at the store box, `OrderCreated` and `Rejected(SoldOut)` at the checkout box, payment events at the payment box.
  - `box_ix` is the index into `params.design.boxes`.
  - `FlashSale::new` builds `Truth::new()` (`model.rs` ≈ line 292); `truth.rs`'s own test builds one too (≈ line 228).
  - `FlashSale::respond(ctx, a, o: Outcome)` (`model.rs` ≈ line 882) runs once per attempt the server answers, including idempotency waiters and attempts whose client already timed out.
  - `self.topo.buyers` is the buyers box index.
- **Worker protocol** (`packages/engine-client/src/protocol.ts`): append-only, `PROTOCOL_VERSION = 1`. `FromWorker` reserves `{ type: "frames"; id: number }` ("not sent yet; clients ignore it"). `worker-core.ts` steps in 12 ms slices and posts one `updates` message per slice. `WasmLike.Runner` = `{ step; is_done; free? }`.
- **Client:** `EngineClient.run(req, onUpdates): RunHandle`. A throwing `onUpdates` is logged and does not stop the run. Unknown message types are ignored.
- **Run file** (P6a, `schema/src/run_file.rs`): `RunFile { schema_version: u32, mode: RunMode ("exact" | "flow" | "real"), request: RunRequest, summary: RunSummary, buckets: BucketSnapshot[], environment?: Environment, ledger_summary?: LedgerSummary }`. The schema is `schema/generated/run-file.schema.json`. The CLI writes a real run as `runs/<id>/run.json.gz`, and `failcraft export` writes `./<id>.failcraft-run.json.gz` (gzip JSON). The CLI's request is always `engine: "exact"` with `bucket_ms: 100`.
- **CLI design file** (`cli/internal/flashsale/design.go`): a bare FlashSale `Design` `{ boxes, links }` (serde `deny_unknown_fields`).
- **Web (P3a):**
  - `WorkspaceDoc { v: 1; name; preset?; request; layout }`.
  - `parseDoc(v, validateParams)` validates without coercing. `canonical`, `sameInputs` (`doc.ts`).
  - `encodeShare`/`decodeShare`, `MAX_SHARE_URL = 8192` (`share.ts`).
  - `DesignRecord`, `RunRecord`, `saveRun` (keeps `MAX_RUNS = 50`), `getRun`, `listRuns`, `deleteRun`, `saveDesign`, `getDesign`, `recentDesigns(sim, limit = 10)`, `StorageUnavailable` (`storage.ts`, Dexie v1: `designs: "id, [sim+updatedAt]"`, `runs: "id, [sim+createdAt]"`).
  - `createWorkspaceStore`: actions `loadDoc`, `loadRun`, `runStarted`, `runBuckets`, `runDone`, `runFailed`, `runCancelled`, `setDesignId`, `setNotice`, … (`store.ts`).
  - `createRunController(store, { client, onDone })` (`run-controller.ts`).
  - `RunsTab({ onOpen })`, `ShareDialog`, `Breadcrumb({ onOpen })` (presets plus "Your designs").
  - `StubTab` with "Not available yet." (`workspace.tsx` `TABS`).
  - Canvas: `canvas.tsx` (`CanvasInner` inside `ReactFlowProvider`, `NODE_W = 200`, `NODE_H = 136`, smoothstep edges from the `r` source handle to the `l` target handle).
  - Test helpers: `presetDoc`, `runRecord(over)`, `fixtureRun`, `withStore`, `wipeStorage` in `apps/web/test/fixtures.ts`; `loadEngine`, `runToEnd` in `sims/flashsale/ui/test/wasm.ts`.
- **sim UI package:** `selectStats` reads metric ids through a private `names(params)` (`metrics.ts`). `PARAMS_SCHEMA`/`validateParams` use `@cfworker/json-schema` (`schema.ts`). `parseSummary`, `CHECK_ORDER`, `CHECK_LABEL`, `fmtCount`, `fmtDuration`, `autoLayout`, `SIM_ID`.
- **Visual baseline:** `apps/web/e2e/visual.spec.ts-snapshots/workspace-naive-chromium-darwin.png`. It is taken with `reducedMotion: "reduce"`.
- **Docs page:** `/docs/run-locally/` exists (`apps/web/content/docs/run-locally.mdx`).

**Produced for other plans:**
- `frames` v1 buffer format and `decodeFrames` (P5's flow engine may emit tokens later).
- `DesignFile` and its schema (P6b CLI).
- `compareWarnings`, `seriesOf`, `MODE_LABEL` (P7 predicted-vs-measured, P10 experiments).
- `EmptyTab`, which P10 and P7 replace with content.
- P2b, P2c and P2d models: any box whose events go through `Truth::emit` gets tokens with no extra work.

## Global Constraints

- **Git:** agents never stage, commit, stash, branch, reset or push. The owner commits manually. Every task's last step is: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Cloud and Kubernetes:** this phase needs no Kubernetes. Never run `gcloud`, `kubectl`, `helm`, `kind` or any cloud CLI against the owner's contexts, and never read or modify `~/.kube/`, `KUBECONFIG` or `~/.config/gcloud/`. If any future step seems to need Kubernetes, stop and report BLOCKED. Owner rule: Kubernetes work happens only in an isolated kind cluster whose dedicated `KUBECONFIG` file lives under the repo's `tmp/`, never `~/.kube`.
- **Commands:**
  - Run from the repo root.
  - Prefix every JS command (pnpm, node, npx, and `make` targets that run JS: `schema`, `schema-check`, `engine-assets`, `test`, `e2e`, `visual`, `ci`) with `PATH=/opt/homebrew/bin:$PATH` (Node 26).
  - Scoped gates: `PATH=/opt/homebrew/bin:$PATH pnpm --filter <pkg> test|typecheck`, `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check --write <changed files>`, then `… biome check <paths>`. Web e2e: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e <spec names>`.
  - Rust: `cargo test --locked -p <crate>`, `cargo clippy --locked -p <crate> --all-targets -- -D warnings`, `cargo fmt --check`.
  - Only Task 12 runs `make e2e`, `make visual` or `make ci`.
  - Change `pnpm-lock.yaml` only through `pnpm add`. Never run a pnpm install while any other pnpm command runs. Keep `allowBuilds: esbuild: false`. On `ERR_PNPM_IGNORED_BUILDS`, add the package to `allowBuilds` as `false` and report it.
  - If an RTK-condensed result is empty, garbled or contradicts its exit code, re-run it as `rtk bypass <cmd>`.
  - shadcn components: `cd apps/web && PATH=/opt/homebrew/bin:$PATH pnpm dlx shadcn@latest add <names> --yes`, never `--overwrite`. Restyle them to the tokens.
- **Determinism (spec §5, §8.4):**
  - "The same design, scenario, seed and engine version must give identical results."
  - Token recording never draws randomness, never schedules events and never feeds `result_hash` or `output_hash`.
  - Token sampling uses integer arithmetic only (`buyer % stride`). Token times are integer ns stored as `f64`, which is exact because `MAX_DURATION_MS` keeps them ≤ 2^53.
  - The UI never changes engine inputs implicitly. Imports validate and never fill in, fix or coerce a value.
- **Goldens:** `testdata/goldens/*.json` and the visual baseline change only with a reason written in the task report and approved by the controller. This plan expects **no** golden change and **no** visual-baseline change. If `cargo test -p failcraft-registry --test golden` or `make visual` fails, stop and report. Do not run `make goldens` or `make visual-update`.
- **Protocol:** append-only. `frames` gains a `buffer` field (it was reserved and never sent). `PROTOCOL_VERSION` stays 1.
- **License:** Apache-2.0 code; dependencies OSI-licensed (pixi.js MIT, uPlot MIT).
- **Static site and CSP:**
  - Next.js `output: "export"`; no server features.
  - No `eval` or `new Function`, so a strict CSP stays possible (spec §10). Load Pixi's CSP-safe module (`pixi.js/unsafe-eval` in v8; confirm the name in the docs) before creating the renderer.
  - Imported files are "validated against the schema before use" (§10).
- **Bundle:** "Initial JS ≤ 300 KB gzipped" (§8.4). The gate is `apps/web/e2e/budget.spec.ts`. PixiJS and uPlot load only through `next/dynamic` or `import()`, never in the page's initial scripts.
- **Canvas:** "60 fps with up to ~5k visible tokens; beyond that, one dot represents N requests" (§8.4). The engine samples at most `TOKEN_POPULATION_CAP = 5_000` buyers, and the legend shows N.
- **Labels of origin (§4):** every run in Runs and Compare shows its mode in words: `exact (modelled)`, `estimated (flow)` or `measured (real)`.
- **Look:** `DESIGN.md` and mockup v2.
  - Dark only; accent `#22d3ee`.
  - Red, green and amber only for fail, pass and warn, always with text or an icon.
  - Token-only colour utilities (`--color-*: initial`).
  - Text ≥ 12px; Geist Mono with `tabular-nums` for changing numbers.
  - Charts follow the `dataviz` skill.
- **Accessibility (§8.6):** keyboard-operable, visible focus, status in text (never colour alone), reduced motion. Under `prefers-reduced-motion: reduce` the token layer is not mounted. Every chart has a text equivalent (the metric table) and an `aria-label`.
- **Copy:** sentence case; `en-US` grouping; negative numbers use U+2212 (`−4`).
- **Concurrency:** one shared working tree.
  - Tasks 1–2 run only in a Rust-lane gap.
  - Builds, e2e runs and `build-worker` share `apps/web/.next`, `apps/web/out` and `apps/web/public/engine/`, so no two of them run at once.
  - Shared files: re-read right before editing and make minimal edits. These are `DESIGN.md` (Tasks 5, 10), `apps/web/app/globals.css` (Task 10), `packages/schema-ts/scripts/gen.mjs` and `schema/src/lib.rs` (Task 1; P2b also edits `lib.rs` re-exports), and `apps/web/content/docs/run-locally.mdx` (Task 12; P6a may edit it).
- **Browsers:** latest two versions of Chrome, Edge, Firefox and Safari; Playwright runs Chromium, Firefox and WebKit.

## Review Focus

1. **Hostile or wrong import files.** Cases: a gzip bomb, a file over 16 MB, text that is not JSON, valid JSON that is not a Failcraft file, a newer `schema_version`, a run for another simulation, an unknown box field, a summary that disagrees with its request, buckets out of order. Expected: one clear message, nothing saved, the workspace unchanged. Tests: Task 6 (`readImport refuses …`), Task 7 (`a bad file shows the reason and adds nothing`).
2. **Comparing runs that are not like for like.** Cases: different seeds, scenarios, engine versions or run lengths; a real run beside exact ones; a run with no buckets or no readable summary. Expected: plain-language warnings, every value shown or "—" (never `NaN`), and the origin label on each run. Tests: Task 9 (`compareWarnings …`, `a metric the run lacks shows a dash, never NaN`), Task 10 (`real runs are labelled measured (real)`).
3. **Tokens when the picture changes underneath them.** Cases: WebGL unavailable, reduced motion, the design edited after the run (a box removed or moved), a reopened stored run with no frames, a cancelled run. Expected: no crash and no unhandled rejection; dots only for boxes that still exist; no layer at all where tokens can't be shown. Tests: Task 4 (`tokens naming a box missing from the layout are skipped`), Task 5 (`when Pixi fails to start …`, `reduced motion mounts no token layer`).
4. **Renaming and deleting designs**, including the open one, an empty or 201-character name, a delete while an autosave is pending, and storage unavailable. Expected: the reason shown, nothing saved, the title updates, and a deleted design never comes back. Tests: Task 8 (`an empty or too long name …`, `deleting the open design keeps it open and forgets its id`, `storage unavailable …`).
5. **Frames must never change results**, even when a run hits the record cap or frames are never drained (WASI). Expected: identical hashes and goldens, and bounded memory. Tests: Task 2 (`frames_do_not_change_results`, `recording_stops_at_max_token_records`, golden suite unchanged).

---

## File map

```
schema/src/design_file.rs                     # DesignFile, LayoutPoint (Task 1)
schema/src/lib.rs  schema/src/bin/export_schemas.rs
schema/generated/design-file.schema.json      # generated
packages/schema-ts/scripts/gen.mjs  src/index.ts  src/generated.ts
engine/core/src/tokens.rs                     # Tokens, TokenStatus, constants, packing (Task 2)
engine/core/src/{lib,engine,runner}.rs        # Model::take_tokens, Engine::take_tokens, DynRunner::take_frames
engine/wasm/src/lib.rs                        # Runner::take_frames
engine/registry/tests/frames.rs               # frames determinism + invariants
sims/flashsale/model/src/{truth,model}.rs     # token hook in Truth::emit / respond
packages/engine-client/src/{protocol,worker-core,worker,client}.ts  src/frames.ts (Task 3)
apps/web/lib/workspace/tokens.ts              # TokenTrack + geometry (Task 4)
apps/web/lib/workspace/{store,run-controller}.ts
apps/web/components/workspace/canvas/token-layer.tsx   # PixiJS (Task 5)
apps/web/components/workspace/canvas/canvas.tsx
apps/web/lib/workspace/files.ts               # export/import (Task 6)
apps/web/lib/workspace/storage.ts             # Dexie v2, RunMeta, design rename/delete
sims/flashsale/ui/src/schema.ts               # RUN_FILE_SCHEMA, DESIGN_FILE_SCHEMA, validators
apps/web/components/workspace/import-button.tsx  runs-tab.tsx  share-dialog.tsx  (Task 7)
apps/web/components/workspace/designs-dialog.tsx  breadcrumb.tsx                  (Task 8)
apps/web/lib/workspace/doc.ts                 # checkName (Task 8)
sims/flashsale/ui/src/compare.ts  src/metrics.ts (metricNames)  src/index.ts      (Task 9)
apps/web/lib/workspace/compare.ts             # warnings, toCompareRuns          (Task 9)
apps/web/components/workspace/compare/{compare-tab,compare-charts}.tsx             (Task 10)
apps/web/components/workspace/empty-tab.tsx   # replaces stub-tab.tsx            (Task 11)
apps/web/components/workspace/workspace.tsx   # Tasks 7, 8, 10, 11
apps/web/app/globals.css  DESIGN.md           # token + chart colours (Tasks 5, 10)
apps/web/e2e/{workspace,a11y}.spec.ts         # Tasks 5, 7, 8, 10, 11, 12
```

---

### Task 1: `DesignFile` type, schema and TypeScript (Gate A)

**Files:**
- Create: `schema/src/design_file.rs`
- Modify: `schema/src/lib.rs` (`mod design_file;` and `pub use design_file::{DesignFile, LayoutPoint};`), `schema/src/bin/export_schemas.rs` (add `("design-file.schema.json", render::<DesignFile>())`), `packages/schema-ts/scripts/gen.mjs` (insert `"design-file"` right after `"run-file"`: it also embeds a title-less `RunRequest` that the `run-request` root later replaces), `packages/schema-ts/src/index.ts` (export `DesignFile`, `LayoutPoint`)
- Generated by `make schema`: `schema/generated/design-file.schema.json`, `packages/schema-ts/src/generated.ts`

**Interfaces:**
- Consumes: `RunRequest` (`schema/src/run.rs`).
- Produces:

```rust
/// A design on disk (spec §8.5): the whole workspace document, so it is also the share link's
/// "export file" fallback. A CLI design file (a bare `Design`) is accepted on import too.
#[derive(Serialize, Deserialize, JsonSchema, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct DesignFile {
    pub schema_version: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    pub request: RunRequest,
    pub layout: BTreeMap<String, LayoutPoint>,
}
#[derive(Serialize, Deserialize, JsonSchema, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayoutPoint { pub x: f64, pub y: f64 }
```

  The TS types are `DesignFile` and `LayoutPoint` from `@failcraft/schema-ts`.

Ruling (planner): the design file holds the full `RunRequest` (design, scenario, seed, run options) plus layout and name. The spec's row says "boxes, connections, settings, layout positions". It also says designs too large for a link "fall back to 'export file'", and that fallback must reproduce the link's contents. Cost if wrong: one more file kind later.

- [ ] **Step 1: Write the failing tests** (in `design_file.rs`)

```rust
#[test]
fn design_file_round_trips() {
    let v = json!({"schema_version":1,"name":"mine","preset":"01-naive-rmw",
        "request":{"schema_version":1,"sim":"toy.single-queue","engine":"exact",
            "seed":"000000000000002a","duration_ms":1000,"params":{},
            "options":{"bucket_ms":100,"max_events":50000000}},
        "layout":{"lb":{"x":10.5,"y":-3.0}}});
    let f: DesignFile = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(serde_json::to_value(&f).unwrap(), v);
    let mut no_preset = v.clone();
    no_preset.as_object_mut().unwrap().remove("preset");
    let g: DesignFile = serde_json::from_value(no_preset.clone()).unwrap();
    assert_eq!(serde_json::to_value(&g).unwrap(), no_preset); // None is omitted
}
#[test]
fn design_file_rejects_unknown_fields() {
    // top level `extra` → error contains "unknown field `extra`";
    // layout point {"x":1,"y":2,"z":3} → error contains "unknown field `z`"
}
#[test]
fn design_file_schema_is_strict() {
    let s = serde_json::to_value(schemars::schema_for!(DesignFile)).unwrap();
    assert_eq!(s["additionalProperties"], false);
    for k in ["schema_version", "name", "request", "layout"] {
        assert!(s["required"].as_array().unwrap().contains(&json!(k)), "{k}");
    }
}
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `cargo test --locked -p failcraft-schema design_file`
Expected: FAIL to compile (`DesignFile` not found).

- [ ] **Step 3: Implement the types, register the schema, update `gen.mjs` and `index.ts`, regenerate**

Run: `PATH=/opt/homebrew/bin:$PATH make schema`
Expected: `schema/generated/design-file.schema.json` is created, and `generated.ts` gains `export interface DesignFile` and `export interface LayoutPoint`. `gen.mjs` raises no "conflicting $defs" error: `RunRequest` is identical in both files.

- [ ] **Step 4: Verify**

Run: `cargo test --locked -p failcraft-schema && PATH=/opt/homebrew/bin:$PATH make schema-check && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/schema-ts typecheck && cargo clippy --locked -p failcraft-schema --all-targets -- -D warnings && cargo fmt --check && git status --short testdata/ schema/generated/`
Expected: all pass; `schema-check` exits 0. The status shows only `?? schema/generated/design-file.schema.json` (no other generated schema changed) and nothing under `testdata/`.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 2: Engine-side token sampling (Gate A)

**Files:**
- Create: `engine/core/src/tokens.rs` (with unit tests), `engine/registry/tests/frames.rs`
- Modify:
  - `engine/core/src/lib.rs` (`mod tokens; pub use tokens::{Tokens, TokenStatus, TOKEN_POPULATION_CAP, MAX_TOKEN_RECORDS, FRAMES_MAGIC};`)
  - `engine/core/src/engine.rs` (`Model::take_tokens`, `Engine::take_tokens`)
  - `engine/core/src/runner.rs` (`DynRunner::take_frames`)
  - `engine/wasm/src/lib.rs` (`Runner::take_frames`)
  - `sims/flashsale/model/src/truth.rs`, `sims/flashsale/model/src/model.rs`

**Interfaces:**
- Consumes: the contracts above (`Truth::emit`, `FlashSale::respond`, `self.topo.buyers`).
- Produces:

```rust
// engine/core/src/tokens.rs
pub const TOKEN_POPULATION_CAP: u64 = 5_000;   // spec §8.4: ~5k visible tokens
pub const MAX_TOKEN_RECORDS: usize = 262_144;  // lifetime cap: bounds memory when nobody drains
pub const FRAMES_MAGIC: [u8; 4] = *b"FCT1";
#[repr(u8)] #[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenStatus { Moving = 0, Ok = 1, Rejected = 2, Failed = 3 }
pub struct Tokens { /* stride, SoA vecs, lifetime count */ }
impl Tokens {
    pub fn new(population: u64) -> Tokens;   // stride = max(1, ceil(population / CAP)), as u32
    pub fn stride(&self) -> u32;
    pub fn sampled(&self, entity: u32) -> bool;   // entity % stride == 0
    pub fn record(&mut self, t_ns: u64, token: u32, box_ix: u16, status: TokenStatus); // no-op past the cap
    pub fn take_packed(&mut self) -> Vec<u8>;     // empty Vec when nothing is pending; drains
}
// engine.rs
pub trait Model { /* … */ fn take_tokens(&mut self) -> Vec<u8> { Vec::new() } }
impl<M: Model> Engine<M> { pub fn take_tokens(&mut self) -> Vec<u8> }   // delegates to the model
// runner.rs
pub trait DynRunner { /* … */ fn take_frames(&mut self) -> Vec<u8> { Vec::new() } }  // Engine<M> overrides
// engine/wasm/src/lib.rs
impl Runner { pub fn take_frames(&mut self) -> Vec<u8> }  // wasm-bindgen returns a fresh Uint8Array
```

- **Frames buffer v1** (little-endian, structure of arrays, so every typed-array view is aligned):

  | Offset | Content |
  |---|---|
  | 0 | `"FCT1"` |
  | 4 | `count: u32` |
  | 8 | `weight: u32` (the stride, i.e. requests per dot) |
  | 12 | `0u32` |
  | 16 | `t_ns: f64 × count` |
  | 16 + 8·count | `token: u32 × count` (attempt id) |
  | 16 + 12·count | `box: u16 × count` (index into `design.boxes`) |
  | 16 + 14·count | `status: u8 × count` |

  Records come in event order, so `t_ns` never decreases within a buffer or across buffers.
- **FlashSale:**
  - `Truth::new(population: u64)` owns a `Tokens`. `FlashSale::new` passes `scenario.buyers.count`; `truth.rs`'s test passes 0.
  - `Truth::emit` also records, when `tokens.sampled(buyer)`: status `Failed` for `Rejected(ClientTimeout)`, `Moving` for everything else.
  - New `Truth::respond(t_ns: u64, box_ix: u16, buyer: u32, attempt: u32, status: TokenStatus)` records when sampled. `FlashSale::respond` calls it once per answered attempt, at the buyers box (`self.topo.buyers as u16`). The outcome maps as: `Ok` → `Ok`; `SoldOut | LimitExceeded` → `Rejected`; `PaymentFailed | Error` → `Failed`.
  - `FlashSale` implements `take_tokens` as `self.truth.tokens.take_packed()`. The toy sim keeps the default.

- [ ] **Step 1: Capture the performance baseline before any change**

Run: `make perf`
Expected: `default scenario: <N> events in <T>`. Record N and T in the report.

- [ ] **Step 2: Write the failing unit tests** (`engine/core/src/tokens.rs`)

```rust
#[test]
fn stride_keeps_at_most_the_cap() {
    assert_eq!(Tokens::new(0).stride(), 1);
    assert_eq!(Tokens::new(5_000).stride(), 1);
    assert_eq!(Tokens::new(5_001).stride(), 2);
    assert_eq!(Tokens::new(1_000_000).stride(), 200);
}
#[test]
fn sampled_is_every_stride_th_entity() {
    let t = Tokens::new(20_000); // stride 4
    assert!(t.sampled(0) && t.sampled(4) && !t.sampled(1) && !t.sampled(7));
}
#[test]
fn packed_layout_is_soa_little_endian() {
    let mut t = Tokens::new(10);
    t.record(5, 7, 2, TokenStatus::Moving);
    t.record(9, 7, 3, TokenStatus::Ok);
    let b = t.take_packed();
    let u32_at = |i: usize| u32::from_le_bytes(b[i..i + 4].try_into().unwrap());
    let f64_at = |i: usize| f64::from_le_bytes(b[i..i + 8].try_into().unwrap());
    assert_eq!(b.len(), 16 + 2 * 15);
    assert_eq!(&b[0..4], b"FCT1");
    assert_eq!((u32_at(4), u32_at(8), u32_at(12)), (2, 1, 0));
    assert_eq!((f64_at(16), f64_at(24)), (5.0, 9.0));
    assert_eq!((u32_at(32), u32_at(36)), (7, 7));
    assert_eq!(u16::from_le_bytes([b[40], b[41]]), 2);
    assert_eq!(u16::from_le_bytes([b[42], b[43]]), 3);
    assert_eq!((b[44], b[45]), (0, 1));
}
#[test]
fn take_packed_drains_and_is_empty_when_idle() {
    // fresh Tokens → take_packed() is empty; after one record and one take, the next take is empty
}
#[test]
fn recording_stops_at_max_token_records() {
    // record MAX_TOKEN_RECORDS + 5 times → the packed count is MAX_TOKEN_RECORDS; a later record → empty take
}
```

- [ ] **Step 3: Write the failing integration tests** (`engine/registry/tests/frames.rs`)

Build every request from the first flashsale golden case (the same lookup as `golden_request` in `registry/src/lib.rs`), with `duration_ms` set to 2_000. Drive it through `create_runner` and `step_updates(100_000)`.

```rust
#[test] fn frames_do_not_change_results()
// Run once calling take_frames() after every step and once never calling it: the final
// RunSummary values are equal (result_hash, output_hash, events_processed, sim_summary).
#[test] fn frames_are_deterministic()
// Two runs, each concatenating every take_frames() buffer: the byte vectors are equal and non-empty.
#[test] fn frames_are_time_ordered_and_name_design_boxes()
// Decode every buffer (magic "FCT1", weight 1): t_ns never decreases across all buffers;
// every box < params.design.boxes.len(); every status <= 3; some status == 1 (an Ok response).
#[test] fn large_populations_are_sampled()
// scenario.buyers.count = 20_000, duration_ms = 200: at least one buffer, and every
// non-empty buffer's weight == 4. (Which buyers are kept is pinned by the unit test
// sampled_is_every_stride_th_entity.)
#[test] fn toy_sim_has_no_frames()
// The toy golden request: take_frames() is empty after every step.
```

- [ ] **Step 4: Run them and confirm they fail**

Run: `cargo test --locked -p failcraft-engine-core tokens && cargo test --locked -p failcraft-registry --test frames`
Expected: FAIL to compile (`Tokens`, `take_frames` not found).

- [ ] **Step 5: Implement `tokens.rs`, the trait methods, the wasm export and the FlashSale hook**

Keep the hook to `truth.rs` plus three lines in `model.rs` (the constructor argument, the `respond` call, the `take_tokens` impl). P2b edits `model.rs` concurrently, so make no other changes there.

- [ ] **Step 6: Verify results are unchanged**

Run: `cargo test --locked --workspace && cargo test --locked -p failcraft-registry --test golden && git status --short testdata/`
Expected: all pass with no `UPDATE_GOLDENS`, and the status prints nothing.

- [ ] **Step 7: Performance, wasm build, lint**

Run: `make perf && make wasm && grep -c "take_frames" packages/engine-wasm/pkg/failcraft_engine_wasm.d.ts && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-wasm test && cargo clippy --locked --workspace --all-targets -- -D warnings && cargo fmt --check`
Expected:
- `make perf` prints the same N as Step 1, with T under 1 s. Report T against the baseline; a slowdown over 10 % needs a note.
- `grep` prints ≥ 1.
- The wasm determinism tests and lint pass.

- [ ] **Step 8: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 3: `frames` messages in the worker protocol and client (Gate B)

**Files:**
- Create: `packages/engine-client/src/frames.ts`
- Modify: `packages/engine-client/src/protocol.ts`, `src/worker-core.ts`, `src/worker.ts`, `src/client.ts` (re-export `frames.ts`), `test/client.test.ts`

**Interfaces:**
- Consumes: wasm `Runner.take_frames(): Uint8Array` (Task 2); the frames buffer v1 layout.
- Produces:
  - `protocol.ts`: the reserved entry becomes `{ type: "frames"; id: number; buffer: ArrayBuffer }`, documented as "Sampled request tokens (`decodeFrames`). Posted before the same slice's `updates` message, with `buffer` transferred". `PROTOCOL_VERSION` stays 1.
  - `frames.ts`:

    ```ts
    export const FRAMES_HEADER_BYTES = 16;
    export const TOKEN_STATUS = { moving: 0, ok: 1, rejected: 2, failed: 3 } as const;
    export interface TokenFrames {
      weight: number; t_ns: Float64Array; token: Uint32Array; box: Uint16Array; status: Uint8Array;
    }
    /** Views into `buf` (no copy). Throws Error("frames: bad magic") or Error("frames: truncated"). */
    export function decodeFrames(buf: ArrayBuffer): TokenFrames;
    ```

  - `worker-core.ts`:
    - `WasmLike.Runner` instances gain `take_frames?(): Uint8Array`.
    - `createWorkerHandler(wasm, post: (m: FromWorker, transfer?: Transferable[]) => void, opts)`.
    - After each slice's stepping loop, and inside the same `try`, call `runner.take_frames?.()`. A throw there is fatal, exactly like `step`. If the result is non-empty, post `{ type: "frames", id, buffer }` with `[buffer]` as the transfer list, **before** that slice's `updates`. `buffer` holds exactly the returned bytes (slice when `byteOffset`/`byteLength` do not cover the whole `ArrayBuffer`).
  - `worker.ts`: `const post = (m, transfer = []) => self.postMessage(m, transfer)`.
  - `client.ts`: `EngineClient.run(req, onUpdates, onFrames?: (buffer: ArrayBuffer) => void): RunHandle`. On a `frames` message for a pending run whose `buffer` is an `ArrayBuffer`, call `onFrames`; a throw is logged with `console.error("engine-client: onFrames callback threw", e)` and the run continues. Frames for unknown, cancelled or settled ids are dropped.

- [ ] **Step 1: Write the failing tests** (append to `test/client.test.ts`; `flashCase` = the first golden case with `sim === "flashsale"`)

```ts
test("frames arrive before done and decode to time-ordered tokens", async () => {
  const order: string[] = [];
  const chunks: TokenFrames[] = [];
  const h = createEngineClient(fakeWorker()).run(
    { ...flashCase.request, duration_ms: 1000 },
    (us) => us.some((u) => u.type === "done") && order.push("done"),
    (buf) => { order.push("frames"); chunks.push(decodeFrames(buf)); },
  );
  await h.done;
  expect(chunks.length).toBeGreaterThan(0);
  expect(order.lastIndexOf("frames")).toBeLessThan(order.indexOf("done"));
  const t = chunks.flatMap((c) => [...c.t_ns]);
  expect(t).toEqual([...t].sort((a, b) => a - b));
  expect(chunks.every((c) => c.weight === 1)).toBe(true);
});
test("the same request gives byte-identical frames", …);       // concatenate both runs' raw bytes → toEqual
test("the toy sim sends no frames", …);                         // onFrames spy: not called
test("the worker transfers each frames buffer", …);             // createWorkerHandler(wasm, postSpy): for every
                                                                // frames message m, postSpy's 2nd arg toEqual([m.buffer])
test("a throwing onFrames callback is logged and does not break the run", …); // done resolves; console.error called
test("decodeFrames rejects a bad magic and a truncated buffer", () => {
  expect(() => decodeFrames(new ArrayBuffer(16))).toThrow("frames: bad magic");
  const h = new Uint8Array(16); h.set([0x46, 0x43, 0x54, 0x31]); new DataView(h.buffer).setUint32(4, 2, true);
  expect(() => decodeFrames(h.buffer)).toThrow("frames: truncated");
});
```

The existing test "unknown message types are ignored by the client" emits `{ type: "frames", id }` with no buffer. It must still pass unchanged.

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client test`
Expected: FAIL (`decodeFrames` not exported; no frames delivered).

- [ ] **Step 3: Implement `frames.ts`, the protocol type, the worker post and the client callback**

- [ ] **Step 4: Verify and rebuild the worker asset**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check packages/engine-client && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-client build-worker && grep -c '"frames"' apps/web/public/engine/0.1.0/worker.js`
Expected: all tests pass; typecheck and lint exit 0; `engine 0.1.0 -> …/apps/web/public/engine/0.1.0`; `grep` prints ≥ 1. This step needs no Rust build: it uses Task 2's `pkg/`.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 4: Token track, dot geometry and store wiring (Gate B)

**Files:**
- Create: `apps/web/lib/workspace/tokens.ts`, `apps/web/test/tokens.test.ts` (`// @vitest-environment node`)
- Modify: `apps/web/lib/workspace/store.ts`, `apps/web/lib/workspace/run-controller.ts`, `apps/web/test/store.test.ts`, `apps/web/test/run-controller.test.ts`

**Interfaces:**
- Consumes: `decodeFrames`, `TokenFrames`, `TOKEN_STATUS` from `@failcraft/engine-client` (Task 3); `Link` from `@failcraft/schema-ts`.
- Produces (`tokens.ts`):

```ts
export const TRAVEL_NS = 40_000_000;  // ponytail: visual tuning knob (sim time a dot spends on links)
export const LINGER_NS = 150_000_000; // a finished request stays visible this long
export type Rect = { x: number; y: number; w: number; h: number };
export type Point = { x: number; y: number };
export interface TokenScene {
  boxIds: string[];                  // the RUN request's design order (box index → id)
  links: Link[];                     // the run request's links
  rect(id: string): Rect | undefined; // the box's current flow-space rectangle
}
export class TokenTrack {
  weight: number;                     // 0 until the first chunk
  append(f: TokenFrames): void;       // groups records per token, keeps time order across chunks
  get tokenCount(): number;
}
/** [x, y, status] per visible dot; grows `out` when needed and returns the array it wrote. */
export function tokenPositions(track: TokenTrack, t_ns: number, scene: TokenScene, out: Float32Array):
  { count: number; out: Float32Array };
export function boxPath(links: Link[], from: string, to: string): string[] | null; // BFS, undirected, ties in link order
export function edgePolyline(a: Rect, b: Rect): Point[]; // a right-middle → (midX, a.cy) → (midX, b.cy) → b left-middle
export function pointAlong(points: Point[], f: number): Point; // by arc length, f clamped to [0, 1]
export function dwellPoint(r: Rect, token: number): Point;     // a stable spot in the band just below the box
```

**Rules for `tokenPositions` at time t, per token** (records r₀…rₖ sorted by time):

1. Let i be the last record with tᵢ ≤ t. If there is none, the token is hidden.
2. If rᵢ is final (status ≠ moving): the dot shows at `dwellPoint(rect(rᵢ.box))` with that status while t − tᵢ < `LINGER_NS`, and is hidden after that.
3. If rᵢ is moving and there is a next record r with a different box: let travel = min(`TRAVEL_NS`, r.t − tᵢ). If t ≥ r.t − travel, the dot travels along the path from rᵢ.box to r.box, at f = (t − (r.t − travel)) / travel, with status moving. Otherwise it dwells at rᵢ.box.
4. Otherwise the dot dwells at rᵢ.box.
5. **Path:** `boxPath` returns ids b₀…bₙ. Each hop uses `edgePolyline(rect(bⱼ), rect(bⱼ₊₁))` when a link bⱼ→bⱼ₊₁ exists, otherwise the reverse of `edgePolyline(rect(bⱼ₊₁), rect(bⱼ))`. Concatenate the hops; a dot crosses an intermediate box from its left edge to its right edge.
6. A token whose box (or any box on its path) has no `rect`, or whose path is null, is skipped.

**Store and controller:**
- `RunState` gains `tokens?: TokenTrack` and `tokenWeight?: number`.
- `runStarted` sets `tokens: new TokenTrack()` and leaves `tokenWeight` undefined. `loadRun` and `loadDoc` leave both undefined.
- New action `runFrames(buf: ArrayBuffer, runId?: string): void`. It ignores a superseded `runId`. It decodes and appends **in place, without `set`**: the token layer reads the track every animation frame, so React need not re-render. It calls `set` only when `tokenWeight` changes. A decode error logs `console.warn` once per run and drops the chunk.
- `createRunController` passes `(buf) => mine() && store.getState().runFrames(buf, runId)` as `run`'s third argument.

- [ ] **Step 1: Write the failing tests**

```ts
// tokens.test.ts — rects: buyers {0,0,200,100}, lb {300,0,200,100}, checkout {600,0,200,100}, pg {900,0,200,100};
// links buyers→lb (http), lb→checkout (http), checkout→pg (stock_store); frames(...) builds a TokenFrames.
test("a token travels along the link path during the last TRAVEL_NS before its next hop", () => {
  const track = new TokenTrack();
  track.append(frames([[0, 7, 0, 0], [100e6, 7, 3, 0]])); // [t_ns, token, box, status]
  const { count, out } = tokenPositions(track, 100e6 - TRAVEL_NS / 2, scene, new Float32Array(3));
  expect(count).toBe(1);
  expect([out[0], out[1], out[2]]).toEqual([550, 50, 0]); // midpoint of the 700px path from (200,50) to (900,50)
});
test("a token dwells below its box between hops", …);            // within [x+8, x+w-8] × [y+h+8, y+h+20]; same point twice
test("a final record lingers for LINGER_NS then disappears", …); // status 1 visible at t+LINGER_NS-1, hidden at t+LINGER_NS
test("tokens before their first record are hidden", …);
test("tokens naming a box missing from the layout are skipped", …); // rect("pg") undefined → count 0 for a pg-bound token
test("TokenTrack keeps a token's records in order across chunks", …); // record split over two appends → one token, 2 hops
test("boxPath finds the shortest undirected path and returns null when disconnected", () => {
  expect(boxPath(links, "pg", "buyers")).toEqual(["pg", "checkout", "lb", "buyers"]);
  expect(boxPath(links, "buyers", "nowhere")).toBeNull();
});
test("edgePolyline goes right-middle to left-middle through the mid x", () =>
  expect(edgePolyline({ x: 0, y: 0, w: 200, h: 100 }, { x: 400, y: 200, w: 200, h: 100 }))
    .toEqual([{ x: 200, y: 50 }, { x: 300, y: 50 }, { x: 300, y: 250 }, { x: 400, y: 250 }]));
// store.test.ts
test("runFrames appends to the current run's tokens and ignores other runs", …);
test("runFrames records the dot weight", …);   // frames with weight 4 → run.tokenWeight === 4
test("a loaded run has no tokens", …);          // loadRun → run.tokens undefined
// run-controller.test.ts
test("engine frames reach the current run's token track", …); // fake client calls onFrames → tokens.tokenCount > 0
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/tokens.test.ts test/store.test.ts test/run-controller.test.ts`
Expected: FAIL (`tokens.ts` missing; `runFrames` not a function).

- [ ] **Step 3: Implement `tokens.ts`, the store fields and action, and the controller wiring**

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web/lib apps/web/test`
Expected: every test file passes; typecheck and lint exit 0.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 5: PixiJS token layer on the canvas (Gate B)

**Files:**
- Create: `apps/web/components/workspace/canvas/token-layer.tsx`, `apps/web/test/token-layer.test.tsx`
- Modify: `apps/web/components/workspace/canvas/canvas.tsx`, `apps/web/package.json` (via `pnpm add`), `apps/web/test/canvas.test.tsx`, `apps/web/e2e/workspace.spec.ts`, `DESIGN.md` (a "Request token" row)

**Interfaces:**
- Consumes: `tokenPositions`, `TokenScene`, `Rect` (Task 4); `run.tokens`, `run.tokenWeight`, `run.request`, `playback.t_ns` from the store; React Flow `useReactFlow()` (`getNodes()` for `position` and `measured`; `getViewport()`).
- Produces:
  - `TokenLayer` (default export, `"use client"`). It is loaded in `canvas.tsx` with `next/dynamic` (`ssr: false`) and mounted inside the React Flow area only when `!useMediaQuery("(prefers-reduced-motion: reduce)")` and `run.tokens` exists.
  - It renders `<div data-testid="token-layer" data-state="starting|ready|unavailable" data-token-count={n} aria-hidden="true" className="pointer-events-none absolute inset-0 z-[5]">`. `data-token-count` refreshes at most every 250 ms.
  - Inside an effect it runs `await import("pixi.js")` plus the CSP-safe module, then `new Application()` and `await app.init({ backgroundAlpha: 0, resizeTo: <the div>, antialias: true })`.
    - It draws one `ParticleContainer` of `Particle`s from a single 3px circle texture, so a dot stays 3px at every zoom.
    - On each `app.ticker` tick it reads the store with `getState()`, builds the `TokenScene` from `run.request`'s design and the nodes' rectangles (`measured` size, or 200 × 136), calls `tokenPositions`, and places particles in screen space from the viewport.
    - Colours are read once from CSS variables: moving and ok → `--accent`, rejected → `--gray-900`, failed → `--red`.
  - A failed `init` or import sets `data-state="unavailable"`, logs `console.info` once, and renders nothing more. Unmount calls `app.destroy(true)`.
  - Toolbar legend, next to "failing path", only while the layer is mounted and `run.tokens` exists: an accent dot plus `requests`, or `1 dot = {fmtCount(weight)} requests` when `tokenWeight > 1`.

- [ ] **Step 1: Write the failing tests**

```ts
// token-layer.test.tsx (vi.mock("pixi.js", () => ({ Application: class { init() { return Promise.reject(new Error("no webgl")); } } })))
test("when Pixi fails to start, the layer marks itself unavailable and nothing throws", async () => {
  render(withStore(<ReactFlowProvider><TokenLayer /></ReactFlowProvider>, storeWithTokens()));
  await waitFor(() => expect(screen.getByTestId("token-layer")).toHaveAttribute("data-state", "unavailable"));
});
// canvas.test.tsx
test("reduced motion mounts no token layer", …); // matchMedia reduce → queryByTestId("token-layer") is null even with run.tokens
test("the legend shows the dot weight", …);      // tokenWeight 4 → getByText("1 dot = 4 requests")
```

```ts
// e2e/workspace.spec.ts
test("request tokens move during playback", async ({ page, browserName }) => {
  test.skip(browserName !== "chromium", "headless WebGL is reliable in chromium only");
  await page.goto(naive);
  await page.getByRole("button", { name: "Run" }).click();
  const layer = page.getByTestId("token-layer");
  await expect(layer).toHaveAttribute("data-state", "ready");
  await expect.poll(async () => Number(await layer.getAttribute("data-token-count"))).toBeGreaterThan(0);
});
test("reduced motion shows no token layer", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(naive);
  await runAndWait(page);
  await expect(page.getByTestId("token-layer")).toHaveCount(0);
});
```

- [ ] **Step 2: Install PixiJS and confirm the unit tests fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web add pixi.js@^8 && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/token-layer.test.tsx test/canvas.test.tsx`
Expected: FAIL (`token-layer.tsx` missing; no legend).

- [ ] **Step 3: Implement `TokenLayer`, mount it from `canvas.tsx`, add the legend and the `DESIGN.md` row**

Check the Pixi v8 `Application.init`, `ParticleContainer`/`Particle`, `generateTexture` and CSP-module APIs with ctx7 first.

- [ ] **Step 4: Verify (unit, types, lint, build, e2e, budget)**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web DESIGN.md && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e workspace budget a11y`
Expected: all pass. `initial JS on /sim/flashsale/ is within the budget` passes, because Pixi is in a lazy chunk.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 6: File export/import core and IndexedDB v2 (Gate B′)

**Files:**
- Create: `apps/web/lib/workspace/files.ts`, `apps/web/test/files.test.ts` (`// @vitest-environment node`)
- Modify: `sims/flashsale/ui/src/schema.ts`, `sims/flashsale/ui/test/schema.test.ts`, `apps/web/lib/workspace/storage.ts`, `apps/web/test/storage.test.ts`

**Interfaces:**
- Consumes: `DesignFile` (Task 1), `RunFile`, `RunMode`, `Environment`, `LedgerSummary` (`@failcraft/schema-ts`); `parseDoc`, `WorkspaceDoc`; `validateParams`, `parseSummary`, `autoLayout`, `SIM_ID`.
- Produces:
  - `sims/flashsale/ui/src/schema.ts`:

    ```ts
    export const RUN_FILE_SCHEMA: JsonSchema;     // schema/generated/run-file.schema.json
    export const DESIGN_FILE_SCHEMA: JsonSchema;  // schema/generated/design-file.schema.json
    export function validateRunFile(v: unknown): string | null;    // first error, as validateParams formats it
    export function validateDesignFile(v: unknown): string | null;
    ```

    This is the one schema adapter in the TS tree. It moves to a shared package when a second sim lands.
  - `storage.ts`:
    - Dexie `version(2)` stores `designs: "id, [sim+updatedAt]"`, `runs: "id, [sim+createdAt]"`, `runBuckets: "id"`. Its `upgrade` moves each v1 run's `buckets` into `runBuckets` as `{ id, buckets }` and deletes the field from `runs`.
    - `RunRecord` gains `mode?: RunMode` (absent means `"exact"`), `environment?: Environment` and `ledger_summary?: LedgerSummary`.
    - `export type RunMeta = Omit<RunRecord, "buckets">`.
    - `saveRun(r: RunRecord)` writes both tables in one transaction and prunes both to `MAX_RUNS`.
    - `getRun(id): Promise<RunRecord | undefined>` joins them; a missing buckets row gives `buckets: []`.
    - `listRuns(sim): Promise<RunMeta[]>` returns newest first, without buckets. `deleteRun(id)` deletes from both tables.
    - New: `listDesigns(sim): Promise<DesignRecord[]>` (all, newest first); `renameDesign(id, name): Promise<void>` (sets `name`, `doc.name` and `updatedAt = Date.now()`, and throws `Error("design not found")` for a missing id); `deleteDesign(id): Promise<void>`.
  - `files.ts`:

    ```ts
    export const MAX_FILE_BYTES = 16 * 1024 * 1024;
    export const MAX_FILE_DECODED_BYTES = 64 * 1024 * 1024;
    export class FileError extends Error {
      constructor(readonly code: "too_large" | "malformed" | "unsupported_version" | "invalid" | "unknown_kind", message: string);
    }
    export type Imported = { kind: "run"; record: RunRecord } | { kind: "design"; doc: WorkspaceDoc };
    export function toDesignFile(doc: WorkspaceDoc): DesignFile;  // { schema_version: 1, name, preset?, request, layout }
    export function toRunFile(r: Pick<RunRecord, "doc" | "summary" | "buckets" | "mode" | "environment" | "ledger_summary">): RunFile;
    export function encodeFile(value: unknown, gzip: boolean): Promise<Uint8Array>; // JSON, then CompressionStream("gzip")
    export function readImport(file: File, current: WorkspaceDoc, now?: () => number): Promise<Imported>;
    export function exportName(name: string, kind: "design" | "run", seed?: string): string;
    export function download(name: string, bytes: Uint8Array, type: string): void; // object URL + <a download>, revoked after click
    ```

**`readImport` rules, in order.** Each failure throws `FileError` with exactly this copy:

1. `file.size > MAX_FILE_BYTES` → `too_large`: "This file is larger than 16 MB."
2. Bytes starting `1f 8b` are inflated with `DecompressionStream("gzip")`, counting bytes. Past `MAX_FILE_DECODED_BYTES` → `too_large`: "This file unpacks to more than 64 MB." Build it on `Response`/`ReadableStream`, as `share.ts` does.
3. A UTF-8 (`fatal: true`), stream or JSON failure → `malformed`: "This file is not valid JSON or gzip-compressed JSON."
4. **Kind:** an object with `summary` is a run; with `request` and `layout`, a design file; with `boxes` and `links` (and no `request`), a CLI design. Anything else → `unknown_kind`: "This file is not a Failcraft run or design file."
5. A numeric `schema_version` > 1 → `unsupported_version`: "This file was made by a newer version of Failcraft."
6. A schema error → `invalid`: `This run file is not valid: ${error}` / `This design file is not valid: ${error}`.
7. **Run checks** (each `invalid`):
   - `request.sim !== SIM_ID` → `This run is for the "${sim}" simulation, not FlashSale.`
   - `summary.sim` or `summary.seed` differs from the request → "This run file's summary does not match its request."
   - `parseSummary(summary.sim_summary)` is null → "This run file has no readable FlashSale checks."
   - Bucket `start_ns` decreases → "This run file's metric buckets are out of order."
   - Then `parseDoc({ v: 1, name, request, layout: autoLayout(design) }, validateParams)`; a `DocError` gives its own message.
   - The record gets a fresh `crypto.randomUUID()` id, `sim: SIM_ID`, `createdAt: now()`, and `mode`, `environment` and `ledger_summary` from the file.
   - The name is the file name minus `.failcraft-run.json.gz`, `.json.gz` or `.json`, trimmed and cut to 200 characters, or "Imported run" when empty.
8. **Design file:** `parseDoc({ v: 1, name, preset?, request, layout }, validateParams)`.
9. **CLI design:** `parseDoc` of a doc that takes `current.request` and replaces only `params.design` (scenario, seed and run options stay). Its layout is `autoLayout(design)`, and its name comes from the file name (minus `.json`), or "Imported design".

**`exportName`:** lowercase the name, join its `[a-z0-9]+` runs with `-`, cut to 60 characters, and fall back to `failcraft`. A design gives `${slug}.failcraft-design.json`; a run gives `${slug}-${seed}.failcraft-run.json.gz`.

- [ ] **Step 1: Write the failing tests**

```ts
// files.test.ts — helpers: asFile(bytes, name), gz(text)
test("a design file round-trips through export and import", async () => {
  const doc = presetDoc();
  const f = asFile(await encodeFile(toDesignFile(doc), false), "naive.failcraft-design.json");
  expect(await readImport(f, doc)).toEqual({ kind: "design", doc });
});
test("a run file round-trips, keeping mode, environment and ledger summary", async () => {
  const rec = runRecord({ mode: "real", environment: env(), ledger_summary: ledger() });
  const got = await readImport(asFile(await encodeFile(toRunFile(rec), true), "r1.failcraft-run.json.gz"), presetDoc(), () => 7);
  expect(got.kind).toBe("run");
  // A run file carries no name, preset or layout: the doc is rebuilt from the request.
  const doc = { v: 1, name: "r1", request: rec.doc.request, layout: autoLayout(params(rec.doc).design) };
  expect(got.kind === "run" && { ...got.record, id: "r" }).toEqual({ ...rec, name: "r1", createdAt: 7, doc });
});
test("exported run files are gzip and match the run-file schema", async () => {
  const bytes = await encodeFile(toRunFile(runRecord()), true);
  expect([bytes[0], bytes[1]]).toEqual([0x1f, 0x8b]);
  expect(validateRunFile(toRunFile(runRecord()))).toBeNull();
});
test("readImport refuses a gzip bomb", …);               // gz(" ".repeat(70 * 2 ** 20)) → { code: "too_large" }
test("readImport refuses a file over 16 MB before reading", …); // fake File, size 16 MB + 1, text() spy not called
test("readImport refuses text that is not JSON", …);     // "nope" → { code: "malformed" }
test("readImport refuses an unrelated JSON object", …);  // {"hello":1} → { code: "unknown_kind" }
test("readImport refuses a newer schema_version", …);    // run file with schema_version 2 → { code: "unsupported_version" }
test("readImport refuses a run for another simulation", …); // request.sim "toy.single-queue" → message names "toy.single-queue"
test("readImport refuses an unknown box field in a design file", …); // boxes[0].bogus = 1 → { code: "invalid" }
test("readImport refuses a summary that disagrees with its request", …); // summary.seed changed
test("readImport refuses buckets out of order", …);
test("a CLI design file opens with the current scenario and seed", …); // { boxes, links } of preset 04 → doc.request.seed
                                                                       // and scenario equal current; design equals the file's
test("exportName slugs names", () => {
  expect(exportName("Naive RMW (copy)", "design")).toBe("naive-rmw-copy.failcraft-design.json");
  expect(exportName("", "design")).toBe("failcraft.failcraft-design.json");
  expect(exportName("naive-checkout", "run", "000000000000002a")).toBe("naive-checkout-000000000000002a.failcraft-run.json.gz");
});
// storage.test.ts
test("run listings carry no buckets, and getRun joins them", …);
test("run records keep mode and environment", …);
test("deleteRun and pruning remove buckets too", …);     // save MAX_RUNS + 1 → oldest gone from both tables
test("a v1 database upgrades with its buckets moved", …); // raw Dexie v1 db + record, close, vi.resetModules(),
                                                          // import storage → getRun returns the same buckets
test("renameDesign updates the record and its doc name", …);
test("deleteDesign removes it and listDesigns returns every design newest first", …);
// sims/flashsale/ui/test/schema.test.ts
test("validateDesignFile and validateRunFile accept valid files and name the first error", …);
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/files.test.ts test/storage.test.ts && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test`
Expected: FAIL (`files.ts` missing; `validateRunFile` not exported; `listDesigns` not a function).

- [ ] **Step 3: Implement the validators, storage v2 and `files.ts`**

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web sims/flashsale/ui`
Expected: all pass; the Runs tab and load tests still pass against `RunMeta`.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 7: Import and export in the Runs tab and the share dialog (Gate B′)

**Files:**
- Create: `apps/web/components/workspace/import-button.tsx`
- Modify: `apps/web/components/workspace/runs-tab.tsx`, `share-dialog.tsx`, `workspace.tsx`, `apps/web/lib/workspace/store.ts`, tests `runs-tab.test.tsx`, `share-dialog.test.tsx`, `store.test.ts`, `apps/web/e2e/workspace.spec.ts`

**Interfaces:**
- Consumes: `readImport`, `FileError`, `Imported`, `toRunFile`, `toDesignFile`, `encodeFile`, `exportName`, `download` (Task 6); `listRuns`, `getRun`, `saveRun`, `RunMeta`; `MODE_LABEL` is defined in Task 9, so this task writes the three strings through a local `modeLabel` that Task 9 replaces with the import.
- Produces:
  - `ImportButton({ label, onImported }: { label: string; onImported(i: Imported): void | Promise<void> })`. It renders a `Button` that opens a hidden `<input type="file" accept=".json,.gz,application/json,application/gzip">`, reads the current doc from `useWorkspaceStore()`, shows "Importing…" while busy, and shows a `FileError`'s message inline (`role="alert"`). It resets the input so the same file can be chosen again.
  - Store action `importDoc(doc: WorkspaceDoc)`: like `loadDoc`, but `dirty: true` (so autosave saves it as a new design) and `notice: { tone: "info", text: \`Imported "${doc.name}".\` }`.
  - `RunsTab({ onOpen, onOpenDesign }: { onOpen(runId: string): void; onOpenDesign(doc: WorkspaceDoc): void })`:
    - A toolbar above the table with `ImportButton label="Import file"`.
    - A new **Mode** column after Run, showing `exact (modelled)`, `estimated (flow)` or `measured (real)`.
    - Per row: **Open** for `mode` exact or absent only, **Export** (`getRun` → `encodeFile(toRunFile(rec), true)` → `download(exportName(rec.name, "run", rec.summary.seed), bytes, "application/gzip")`), and **Delete**.
    - An imported run is saved with `saveRun`, the list reloads, and `Imported "${name}".` shows in a `role="status"` line. An imported design calls `onOpenDesign`.
    - Empty state copy: "No runs yet. Run a design in the Workspace tab, or import a run file." with the import button.
  - `workspace.tsx`: `onOpenDesign = (doc) => { ctl.cancel(); store.getState().importDoc(withLayout(doc)); history.replaceState(null, "", location.pathname); setTab("workspace"); }`.
  - `ShareDialog`:
    - Too large: `This design is too large for a link (${n} characters; the limit is ${limit}). Download it as a file instead.` plus a **Download design file** button.
    - Normal: the same button as a secondary action under the link.
    - The button runs `download(exportName(doc.name, "design"), await encodeFile(toDesignFile(doc), false), "application/json")`.

- [ ] **Step 1: Write the failing tests**

```ts
// runs-tab.test.tsx (fake-indexeddb; stub URL.createObjectURL/revokeObjectURL; spy HTMLAnchorElement.prototype.click)
test("each run shows its mode in words", …);            // runRecord() → "exact (modelled)"; mode real → "measured (real)"
test("real runs have no Open button but can be exported", …);
test("Export downloads a gzip run file named after the run and seed", …); // anchor.download === "naive-checkout-000000000000002a.failcraft-run.json.gz"
test("importing a run file adds it to the list", …);     // user.upload(input, File(encodeFile(toRunFile(runRecord({mode:"real"}))))) → 2 rows, status "Imported"
test("a bad file shows the reason and adds nothing", …); // File("nope") → alert "This file is not valid JSON or gzip-compressed JSON."; rows unchanged
test("an imported design file opens in the workspace", …); // onOpenDesign called with the doc
// share-dialog.test.tsx
test("a design too large for a link offers a design file", …); // maxLength 10 → "Download it as a file instead." + click → download name ends ".failcraft-design.json"
// store.test.ts
test("importDoc opens the doc as an unsaved edit", …);   // dirty true, designId undefined, run idle, notice "Imported \"…\"."
```

```ts
// e2e/workspace.spec.ts
test("a run file exported from Runs imports back with the same result hash", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("tab", { name: "Runs" }).click();
  const dl = page.waitForEvent("download");
  await page.getByRole("button", { name: /^Export run/ }).click();
  const file = await (await dl).path();
  const chooser = page.waitForEvent("filechooser");
  await page.getByRole("button", { name: "Import file" }).click();
  await (await chooser).setFiles(file);
  const hashes = page.getByTestId("run-hash");
  await expect(hashes).toHaveCount(2);
  expect(await hashes.nth(0).textContent()).toBe(await hashes.nth(1).textContent());
});
test("a design file downloaded from Share opens as a new design", …); // download, import from Runs → Workspace tab, h1 = design name, URL gains #design=
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/runs-tab.test.tsx test/share-dialog.test.tsx test/store.test.ts`
Expected: FAIL.

- [ ] **Step 3: Implement `ImportButton`, `importDoc`, the Runs tab changes, the share fallback and the `workspace.tsx` wiring**

Give buttons accessible names with context: `Export run ${name}, ${relativeTime}`, like P3a's Open and Delete buttons.

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e workspace`
Expected: all pass on chromium, firefox and webkit.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 8: Design library: rename and delete (Gate B′)

**Files:**
- Create: `apps/web/components/workspace/designs-dialog.tsx`, `apps/web/test/designs-dialog.test.tsx`
- Modify: `apps/web/lib/workspace/doc.ts` (`checkName`), `apps/web/lib/workspace/store.ts`, `apps/web/components/workspace/breadcrumb.tsx`, `workspace.tsx`, `apps/web/test/{doc,store,breadcrumb}.test.ts(x)`, `apps/web/e2e/workspace.spec.ts`

**Interfaces:**
- Consumes: `listDesigns`, `renameDesign`, `deleteDesign`, `StorageUnavailable` (Task 6); `ImportButton`, `importDoc` (Task 7); `toDesignFile`, `encodeFile`, `exportName`, `download`; `fragmentFor`.
- Produces:
  - `checkName(raw: string): { ok: true; name: string } | { ok: false; reason: string }`. It trims the input. Empty gives "Name can't be empty."; more than 200 characters gives "Name can't be longer than 200 characters."
  - Store actions:
    - `rename(name: string)`: an edit (`dirty: true`), so autosave writes it and the title updates. Callers pass a checked name.
    - `forgetDesign()`: `{ designId: undefined, dirty: false }`. A pending autosave then finds nothing dirty and saves nothing, so a deleted design never comes back.
  - `DesignsDialog({ open, onOpenChange, onOpen, onOpenDesign }: { open: boolean; onOpenChange(o: boolean): void; onOpen(id: string): void; onOpenDesign(doc: WorkspaceDoc): void })`:
    - **"Open now"** row: the current doc's name, with **Rename**, **Download design file** and **Delete**. Delete appears only when `designId` is set.
    - **"Saved in this browser"** list: `listDesigns(SIM_ID)` minus the current `designId`, each with its name, `relativeTime(updatedAt)`, **Open**, **Rename**, **Download design file** and **Delete**.
    - Footer: `ImportButton label="Import file"`.
    - Rename is inline: an input labelled `New name for "${name}"`, Enter or **Save** saves, Escape or **Cancel** cancels. A `checkName` failure shows its reason (`role="alert"`) and saves nothing. The open design goes through `store.rename`; others through `renameDesign`, then the list reloads.
    - Delete asks `window.confirm(\`Delete "${name}" from this browser?\`)`. For the open design it calls `forgetDesign()`, `deleteDesign(id)`, `history.replaceState(null, "", location.pathname)`, then sets the notice `Deleted "${name}" from this browser. It stays open here; edit it to save it again.`
    - A storage failure shows one message in the dialog: `Designs can't be saved in this browser: ${message}`.
  - `Breadcrumb` gains `onManage(): void`, shown as a "Manage designs…" item at the end of "Your designs". `workspace.tsx` holds the dialog's open state, passes `onOpen={(id) => location.assign(fragmentFor({ kind: "design", id }))}`, and passes Task 7's `onOpenDesign`.

- [ ] **Step 1: Write the failing tests**

```ts
// doc.test.ts
test("checkName trims and bounds names", () => {
  expect(checkName("  mine ")).toEqual({ ok: true, name: "mine" });
  expect(checkName("   ")).toEqual({ ok: false, reason: "Name can't be empty." });
  expect(checkName("x".repeat(201))).toEqual({ ok: false, reason: "Name can't be longer than 200 characters." });
});
// designs-dialog.test.tsx (fake-indexeddb, withStore)
test("renaming the open design updates the title and marks it for autosave", …); // store doc.name === "new", dirty true
test("renaming a saved design updates storage", …);       // getDesign(id).name and .doc.name === "new"
test("an empty or too long name shows the reason and saves nothing", …);
test("deleting a saved design removes it from the list", …);
test("deleting the open design keeps it open and forgets its id", …); // designId undefined, dirty false, getDesign → undefined, notice text
test("storage unavailable shows one message", …);         // vi.stubGlobal("indexedDB", undefined) → one alert "Designs can't be saved in this browser: …"
// store.test.ts
test("forgetDesign stops a pending autosave from recreating the design", …); // edit → forgetDesign → flush timers → no saveDesign call
// breadcrumb.test.tsx
test("Manage designs opens the dialog", …);
```

```ts
// e2e/workspace.spec.ts
test("rename and delete a design from the designs dialog", async ({ page }) => {
  await page.goto(naive);
  await page.locator(".react-flow__pane").click();
  await page.getByLabel("Buyers", { exact: true }).fill("5000");
  await expect(page).toHaveURL(/#design=/, { timeout: 5_000 });
  await page.getByRole("navigation", { name: "Breadcrumb" }).getByRole("button").click();
  await page.getByRole("menuitem", { name: "Manage designs…" }).click();
  await page.getByRole("button", { name: /^Rename/ }).first().click();
  await page.getByLabel(/^New name for/).fill("My checkout");
  await page.keyboard.press("Enter");
  await expect(page.getByRole("heading", { level: 1 })).toHaveText("My checkout");
  page.once("dialog", (d) => d.accept());
  await page.getByRole("button", { name: /^Delete/ }).first().click();
  await expect(notice(page)).toContainText('Deleted "My checkout"');
  await expect(page).not.toHaveURL(/#design=/);
});
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/doc.test.ts test/designs-dialog.test.tsx test/store.test.ts test/breadcrumb.test.tsx`
Expected: FAIL.

- [ ] **Step 3: Implement `checkName`, the store actions, the dialog and the breadcrumb item**

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e workspace`
Expected: all pass.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 9: Compare logic: metrics, checks, series, warnings (Gate C)

**Files:**
- Create: `sims/flashsale/ui/src/compare.ts`, `sims/flashsale/ui/test/compare.test.ts`, `apps/web/lib/workspace/compare.ts`, `apps/web/test/compare.test.ts` (`// @vitest-environment node`)
- Modify: `sims/flashsale/ui/src/metrics.ts` (rename the private `names` to the exported `metricNames(params)`; `selectStats` keeps using it), `sims/flashsale/ui/src/index.ts` (`export * from "./compare"`)

**Interfaces:**
- Consumes: `metricNames`, `metricId`, `parseSummary`, `CHECK_ORDER`, `CHECK_LABEL`, `fmtCount`, `fmtDuration`; `RunRecord` (with `mode`) from Task 6; `canonical` from `apps/web/lib/workspace/doc.ts`.
- Produces (`sims/flashsale/ui/src/compare.ts`):

```ts
export type CompareMetricId = "orders" | "oversold" | "stock_left" | "p99" | "pool_wait" | "rejected";
export type SeriesId = "orders" | "oversold" | "p99";
export interface CompareInput { params: FlashSaleParams; summary: RunSummary; buckets: BucketSnapshot[] }
export const COMPARE_METRICS: { id: CompareMetricId; label: string; unit: "count" | "ns" }[] = [
  { id: "orders", label: "Orders", unit: "count" },
  { id: "oversold", label: "Oversold units", unit: "count" },
  { id: "stock_left", label: "Stock left", unit: "count" },
  { id: "p99", label: "p99 latency", unit: "ns" },
  { id: "pool_wait", label: "Pool wait p95 (worst bucket)", unit: "ns" },
  { id: "rejected", label: "Sold-out responses", unit: "count" },
];
export const COMPARE_SERIES: { id: SeriesId; label: string }[] = [
  { id: "orders", label: "Orders confirmed" }, { id: "oversold", label: "Oversold units" },
  { id: "p99", label: "p99 latency (ms)" },
];
export const MODE_LABEL: Record<RunMode, string> =
  { exact: "exact (modelled)", flow: "estimated (flow)", real: "measured (real)" };
export interface MetricRow { id: CompareMetricId; label: string; values: (number | null)[]; text: string[]; delta: (string | null)[] }
export interface CheckRow { id: CheckId; label: string; statuses: (CheckStatus | null)[]; differs: boolean }
export function finalMetrics(r: CompareInput): Record<CompareMetricId, number | null>;
export function metricRows(runs: CompareInput[]): MetricRow[];   // COMPARE_METRICS order; delta[0] = null
export function checkRows(runs: CompareInput[]): CheckRow[];     // CHECK_ORDER order
export function seriesOf(r: CompareInput, id: SeriesId): [number[], (number | null)[]];
export function fmtDelta(d: number, unit: "count" | "ns"): string;
```

**Definitions.** Every bucket-derived value is null when `buckets` is empty. Ids come from `metricNames(params)` (first SKU, as `selectStats` does):
- `orders`: Σ `orders_confirmed_total{sku}` over all buckets.
- `oversold`: the last bucket's `oversold_units{sku}` gauge.
- `stock_left`: the last bucket's `stock_true{sku}` gauge.
- `p99`: `parseSummary(summary.sim_summary)?.latency.p99_ns`, else null.
- `pool_wait`: the largest `pool_wait_ns{box}.p95_ns` over every bucket and checkout, else null.
- `rejected`: Σ buyers' `requests_total{outcome="sold_out"}`.

**Formatting:**
- `text`: `fmtCount` for counts, `fmtDuration` for ns, "—" for null.
- `delta` for run j > 0: "—" if either value is null, else `fmtDelta(vⱼ − v₀)`.
- `fmtDelta`: "0" for zero; otherwise "+" or "−" (U+2212), then `fmtCount(|d|)` or `fmtDuration(|d|)`.
- `checkRows`: each check's status from `parseSummary`, null if absent; `differs` = not all statuses equal.

**`seriesOf`:** x = `end_ns / 1e9` per bucket. `orders` is the running Σ; `oversold` is the gauge or null; `p99` is `latency_ns{box=<buyers>}.p99_ns / 1e6` or null.

- Produces (`apps/web/lib/workspace/compare.ts`):

```ts
export const RUN_LABELS = ["A", "B", "C", "D"] as const;
export interface CompareRun extends CompareInput {
  label: (typeof RUN_LABELS)[number]; id: string; name: string; mode: RunMode; request: RunRequest; createdAt: number;
}
/** Oldest first, labelled A–D; throws Error("compare needs 2 to 4 runs") outside that range. */
export function toCompareRuns(recs: RunRecord[]): CompareRun[];
/** In this order: seeds, scenarios, engine versions, run lengths. */
export function compareWarnings(runs: CompareRun[]): string[];
```

- [ ] **Step 1: Write the failing tests**

```ts
// sims/flashsale/ui/test/compare.test.ts
const input = (req: RunRequest) => ({ params: req.params as FlashSaleParams, ...runToEnd(loadEngine(), req) });
test("preset 01 oversells and preset 04 does not, and the diff says so", () => {
  const runs = [input(presetRequest("01-naive-rmw") as RunRequest), input(presetRequest("04-conditional-update") as RunRequest)];
  const oversold = metricRows(runs).find((r) => r.id === "oversold") as MetricRow;
  expect(oversold.values[0]).toBeGreaterThan(0);
  expect(oversold.values[1]).toBe(0);
  expect(oversold.delta).toEqual([null, expect.stringMatching(/^−\d/)]);
  expect(checkRows(runs).find((r) => r.id === "oversold")).toMatchObject({ statuses: ["fail", "pass"], differs: true });
});
test("a metric the run lacks shows a dash, never NaN", () => {
  const empty = { params: sampleParams(), summary: { ...summaryFixture, sim_summary: null }, buckets: [] };
  for (const row of metricRows([empty, empty])) {
    expect(row.text).toEqual(["—", "—"]);
    expect(row.delta).toEqual([null, "—"]);
  }
});
test("fmtDelta signs counts and durations", () => {
  expect(fmtDelta(12, "count")).toBe("+12");
  expect(fmtDelta(-4, "count")).toBe("−4");
  expect(fmtDelta(0, "count")).toBe("0");
  expect(fmtDelta(1_234, "count")).toBe("+1,234");
  expect(fmtDelta(-12_000_000, "ns")).toBe("−12ms");
});
test("seriesOf gives seconds on x and cumulative orders", …); // buckets ending 0.1s/0.2s with orders 3 and 2 → [[0.1, 0.2], [3, 5]]
test("MODE_LABEL names every mode's origin", () =>
  expect(MODE_LABEL).toEqual({ exact: "exact (modelled)", flow: "estimated (flow)", real: "measured (real)" }));
```

```ts
// apps/web/test/compare.test.ts — run(label, over) builds a CompareRun from runRecord()
test("compareWarnings names differing seeds, scenarios, engines and run lengths", () => {
  const a = run("A");
  const b = run("B", { seed: "00000000000000ff", duration_ms: 60_000, stock: 5, engine_version: "0.2.0" });
  expect(compareWarnings([a, b])).toEqual([
    "Seeds differ (A 000000000000002a, B 00000000000000ff). Buyer behaviour is not identical, so part of each difference is noise.",
    "Scenarios differ: B uses a different scenario from A. Compare designs on the same scenario.",
    "Engine versions differ (A 0.1.0, B 0.2.0). Results can change between engine versions.",
    "Run lengths differ (A 10s, B 60s). Totals cover different time spans.",
  ]);
});
test("identical inputs give no warnings", …);
test("scenario differences are listed per run", …); // B and C differ → "Scenarios differ: B, C use a different scenario from A. Compare designs on the same scenario."
test("toCompareRuns labels runs A to D, oldest first, and refuses fewer than two or more than four", …);
```

Seconds in "Run lengths" are `duration_ms / 1000` written without trailing zeros (`10s`, `1.5s`).

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui exec vitest run test/compare.test.ts && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/compare.test.ts`
Expected: FAIL (modules missing).

- [ ] **Step 3: Implement both `compare.ts` files and the `metricNames` export**

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/sim-flashsale-ui typecheck && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check sims/flashsale/ui apps/web/lib apps/web/test`
Expected: all pass; the existing `metrics.test.ts` (`selectStats`) passes unchanged.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 10: Compare tab with uPlot overlays (Gate D)

**Files:**
- Create: `apps/web/components/workspace/compare/compare-tab.tsx`, `apps/web/components/workspace/compare/compare-charts.tsx`, `apps/web/test/compare-tab.test.tsx`
- Modify: `apps/web/components/workspace/workspace.tsx` (the Compare tab renders `CompareTab`), `apps/web/components/workspace/runs-tab.tsx` (swap the local `modeLabel` for `MODE_LABEL`), `apps/web/package.json` (via `pnpm add`), `apps/web/app/globals.css`, `DESIGN.md`, `apps/web/e2e/workspace.spec.ts`

**Interfaces:**
- Consumes: `listRuns`, `getRun`, `RunMeta` (Task 6); `toCompareRuns`, `compareWarnings`, `RUN_LABELS` (Task 9); `metricRows`, `checkRows`, `seriesOf`, `COMPARE_SERIES`, `MODE_LABEL`; `ImportButton` (Task 7); `useWorkspaceTabs`.
- Produces:
  - `CompareTab()`. It mounts when the tab opens (Radix unmounts inactive panels), loads `listRuns(SIM_ID)`, and pre-selects the two newest runs.
    - **Picker:** a `<fieldset>` with legend "Runs to compare". One checkbox per run, labelled with the name, `relativeTime`, mode label and seed. Once four are selected, the other boxes are disabled. With fewer than two selected it shows "Pick two to four runs."
    - It loads the selected runs' full records with `getRun` and labels them through `toCompareRuns` (A = oldest).
    - **Warnings:** each one an amber line with a warning icon (`role="status"`).
    - **Legend:** A–D, each with name, `MODE_LABEL` text, seed, and a swatch line in its series colour and dash.
    - **Metric table:** caption "Final values. Differences are against run A." Columns: Metric, then each run's value with its delta below in `text-gray-900`.
    - **Checks table:** each cell has an icon plus `PASS`, `FAIL`, `WARN` or `—`, plus a "Differs" text tag on differing rows.
    - **Charts:** `next/dynamic(() => import("./compare-charts"), { ssr: false })`.
    - **Empty state** (fewer than two saved runs): "Compare needs at least two saved runs. Run a design twice with one setting changed, or import a run file." with **Go to Workspace** (`setTab("workspace")`) and `ImportButton label="Import run file"`. An imported run is saved and the list reloads.
    - A storage error shows its message.
  - `CompareCharts({ runs }: { runs: CompareRun[] })` (default export). For each `COMPARE_SERIES` entry it renders a `<figure>` with a `<figcaption>` (the label) and a uPlot chart.
    - Data: `uPlot.join(runs.map((r) => seriesOf(r, id)))`. Height 220, width from a `ResizeObserver`, no points, the built-in legend hidden, cursor sync key `"compare"`.
    - Colours are read from `--series-1…4`. Dashes: `[]`, `[6, 4]`, `[2, 3]`, `[8, 3, 2, 3]`.
    - Axes and grid use `--gray-900` and `--gray-300`.
    - Each chart's `aria-label` is `${label} over time for runs ${labels}`.
    - Import `uplot/dist/uPlot.min.css` here (lazy chunk only).
  - `globals.css` `:root`: `--series-1: #22d3ee; --series-2: #a78bfa; --series-3: #ededed; --series-4: #60a5fa;`. Add a `DESIGN.md` row "Chart series 1–4 (Compare), with dash patterns". Load the `dataviz` skill and run its palette validator against `--bg-100`. If a colour fails, change only that colour and report it. Red, green and amber are never series colours.

- [ ] **Step 1: Write the failing tests**

```ts
// compare-tab.test.tsx (fake-indexeddb; vi.mock("@/components/workspace/compare/compare-charts", () => ({ default: () => <div data-testid="charts" /> })))
test("shows the empty state with fewer than two runs", …);   // one saved run → "Compare needs at least two saved runs." + both actions
test("picks the two newest runs, oldest as A", …);           // three runs → columns "A" and "B" are the 2nd newest and newest; charts mounted
test("shows the seed warning when seeds differ", …);         // getByText(/^Seeds differ \(A /)
test("limits the selection to four runs", …);                // five runs, four checked → the fifth checkbox is disabled
test("check differences are labelled in text", …);           // 01 vs 04 fixture summaries → row "Oversold" has "FAIL", "PASS", "Differs"
test("real runs are labelled measured (real)", …);           // mode real → legend contains "measured (real)"
```

```ts
// e2e/workspace.spec.ts
test("compare two runs with different seeds", async ({ page }) => {
  await page.goto(naive);
  await runAndWait(page);
  await page.getByRole("button", { name: /^seed / }).click();
  await page.getByLabel("Seed").fill("00000000000000ff");
  await page.getByRole("button", { name: "Apply" }).click();
  await runAndWait(page);
  await page.getByRole("tab", { name: "Compare" }).click();
  await expect(page.getByText(/^Seeds differ \(A 000000000000002a, B 00000000000000ff\)/)).toBeVisible();
  await expect(page.locator("figure canvas")).toHaveCount(3); // one per COMPARE_SERIES entry
  await expect(page.getByRole("table").first()).toContainText("Oversold units");
});
```

- [ ] **Step 2: Install uPlot and confirm the tests fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web add uplot@^1 && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/compare-tab.test.tsx`
Expected: FAIL (`compare-tab.tsx` missing).

- [ ] **Step 3: Implement `CompareTab`, `CompareCharts`, the tokens and the `DESIGN.md` row; mount the tab in `workspace.tsx`**

Check `uPlot.join`, `cursor.sync` and `series.dash` with ctx7 first.

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web DESIGN.md && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e workspace budget`
Expected: all pass; `/sim/flashsale/` stays within 300 KB (uPlot is lazy).

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 11: Empty states for Experiments, Calibration and Report (Gate D)

**Files:**
- Create: `apps/web/components/workspace/empty-tab.tsx`
- Delete: `apps/web/components/workspace/stub-tab.tsx`
- Modify: `apps/web/components/workspace/workspace.tsx` (`TABS` and panel rendering), `apps/web/test/workspace-shell.test.tsx`, `apps/web/e2e/workspace.spec.ts` (the P3a test "workspace route renders tabs and the top-bar slot" clicks **Report** instead of Compare; reason: Compare is no longer a stub)

**Interfaces:**
- Consumes: `useWorkspaceTabs`, the store (`run`, `doc`), `isStale`, `toRunFile`, `encodeFile`, `exportName`, `download` (Task 6), and the workspace's `setShareOpen`.
- Produces: `EmptyTab({ icon, title, description, body, children }: { icon: LucideIcon; title: string; description: string; body: string; children: ReactNode })`. It renders the icon (`aria-hidden`), an `h2` title, the description, the line "Not available yet.", the body, and an action row. Copy is exact:

| Tab | Icon | Body | Actions |
|---|---|---|---|
| Experiments | `FlaskConical` | "Parameter sweeps arrive in a later release. Until then, change one setting, run again, and compare the two runs." | Button **Open Compare** → `setTab("compare")` |
| Calibration | `Gauge` | "Calibration needs measurements from a real run on your machine. Until then, run a design locally with the Failcraft CLI, then import its run file in Runs to compare it with the model." | Link **Run locally** → `/docs/run-locally/`; Button **Open Runs** → `setTab("runs")` |
| Report | `FileText` | "Reports arrive in a later release. Until then, share a link to this design or download the run file." | Button **Share** → opens the share dialog; Button **Download run file**, enabled only when `run.status === "done"` and the run is not stale. It downloads `toRunFile({ doc: { ...doc, request: run.request }, summary, buckets, mode: "exact" })`. When disabled, it is described by the text "Run the design first." |

Descriptions stay as P3a's `TABS` entries.

- [ ] **Step 1: Write the failing tests** (`workspace-shell.test.tsx`; the existing test keeps passing)

```ts
test("the Experiments empty state points to Compare", …);   // click "Open Compare" → Compare tab selected
test("the Calibration empty state links to the local-run guide", …); // link "Run locally" href "/docs/run-locally/"
test("Report's download is disabled until a run finishes", …); // disabled + "Run the design first."; after loadRun → enabled
```

- [ ] **Step 2: Run them and confirm they fail**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web exec vitest run test/workspace-shell.test.tsx`
Expected: FAIL (no "Open Compare" button).

- [ ] **Step 3: Implement `EmptyTab`, update `TABS`, delete `stub-tab.tsx`, adjust the P3a e2e test**

- [ ] **Step 4: Verify**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web test && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web typecheck && PATH=/opt/homebrew/bin:$PATH pnpm exec biome check apps/web && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e workspace`
Expected: all pass.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

### Task 12: Close: accessibility, docs, visual check and full CI (Gate D, Rust-lane gap)

**Files:**
- Modify: `apps/web/e2e/a11y.spec.ts`, `apps/web/content/docs/run-locally.mdx` (re-read first; P6a may have edited it), `CONTRIBUTING.md` (one line on the frames buffer and its version)

**Interfaces:**
- Consumes: everything above.
- Produces:
  - **a11y:** a test `compare tab has no WCAG A/AA violations` uses P4's bar: tags `wcag2a`, `wcag2aa`, `wcag21a`, `wcag21aa`, `wcag22aa`, with only `.react-flow__attribution` excluded. It runs the preset twice with different seeds and opens Compare. Add the same check for the open designs dialog.
  - **`run-locally.mdx`** gains a short section, "Open a real run on the site": "Run `failcraft export latest`, then open the workspace's **Runs** tab, choose **Import file** and pick the `.failcraft-run.json.gz` file. Real runs are labelled *measured (real)* and can be compared with modelled runs in **Compare**."
  - **`CONTRIBUTING.md`:** "The worker's `frames` message carries the token buffer v1 (`engine/core/src/tokens.rs`); a layout change needs a new magic (`FCT2`) and a matching `decodeFrames` branch."

- [ ] **Step 1: Write the a11y tests and run them on the current build**

Run: `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web build && PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web e2e a11y`
Expected: PASS. If axe reports violations, fix them in the component that owns them and re-run.

- [ ] **Step 2: Visual baseline unchanged**

Run: `PATH=/opt/homebrew/bin:$PATH make visual`
Expected: `workspace matches the approved look` passes with no snapshot update: the token layer is not mounted under reduced motion, and Tasks 7–8 added nothing to the visible workspace. If it fails, stop and report the diff image. Do not run `make visual-update` without a controller ruling.

- [ ] **Step 3: Full CI**

Run: `PATH=/opt/homebrew/bin:$PATH make ci`
Expected: `cargo fmt --check`, clippy, `schema-check`, `make test` (cargo workspace with goldens unchanged, engine assets, every JS package), root typecheck and lint, and `make e2e` on three browsers all pass. If P6a Task 17 has landed and `make ci` runs Go targets, report Go failures; do not fix them here.

- [ ] **Step 4: Confirm no golden or baseline moved**

Run: `git status --short testdata/ apps/web/e2e/visual.spec.ts-snapshots/`
Expected: no output.

- [ ] **Step 5: Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.**

---

## Parallel groups

There is one shared working tree. "Parallel" means: disjoint files, no interface dependency, no pnpm install alongside any other pnpm command, no two builds, e2e runs or `build-worker` at once, and neither task's commands compile what the other edits.

| Group | Tasks | Why it is safe | Constraint |
|---|---|---|---|
| G1 | **1 ∥ 2** | `schema/` + `packages/schema-ts` vs `engine/` + `sims/flashsale/model/`; Cargo's target lock serializes builds harmlessly | Both inside one Rust-lane gap (no P2b/P2c/P2d task in flight); P2b resumes after both report |
| G2 | **3 ∥ 6** | `packages/engine-client` vs `apps/web/lib/workspace/{files,storage}.ts` + `sims/flashsale/ui/src/schema.ts`; neither installs | Task 3's `build-worker` must not overlap a web build (none in Task 6) |
| G3 | **4 ∥ 9** | `apps/web/lib/workspace/{tokens,store,run-controller}.ts` vs `sims/flashsale/ui/src/{compare,metrics,index}.ts` + `apps/web/lib/workspace/compare.ts`; no installs, no builds | 4 needs 3; 9 needs 6 |
| Chain | **5 → 7 → 8 → 10 → 11 → 12** | Shared `store.ts`, `workspace.tsx`, `canvas.tsx`, `package.json` installs (5, 10), and every one builds and runs e2e | Strictly sequential; 5 needs 4, 7 needs 6, 10 needs 9 |

**Other lanes:**
- Go-lane waves of P6a that edit only `cli/` and `services/` run beside every P3b task except 12.
- P6a Tasks 2–4, 15 and 17 never run beside Tasks 2 or 12. Task 15 also edits `packages/engine-client` and `apps/web`, so never beside Tasks 3–11.
- After Task 2, the P2b controller re-reads `truth.rs`/`model.rs`: `Truth::new` now takes the buyer count.

## Self-review

- **Spec coverage:**

  | Spec requirement | Task |
  |---|---|
  | §6.2 step 3, "watch requests flow" | 2, 3, 4, 5 |
  | §6.2 step 5 / §8.6 Compare (2–4 runs, any mix of modes, metric diffs, overlaid charts, check differences, warnings when seeds or scenarios differ) | 9, 10 |
  | §6.2 step 7, export | 7 |
  | §6.3 step 7, "Export the run file and open it on the live site" | 6, 7, 12 |
  | §8.4 streaming through transferable `ArrayBuffer`s, no SharedArrayBuffer | 3 |
  | §8.4 canvas budget and "one dot = N" | 2, 5 |
  | §8.4 determinism rules | Global Constraints, 2 |
  | §8.5 design and run files, compression, share-link fallback | 1, 6, 7 |
  | §8.6 PixiJS overlay and uPlot | 5, 10 |
  | §8.6 IndexedDB | 6 |
  | §8.6 accessibility and reduced motion | 5, 10, 12 |
  | §4 labels of origin | 7, 9, 10 |
  | §10 imported files validated | 6 |
  | Design library rename/delete (P3a scope) | 8 |
  | Empty states | 11 |
  | P3a-deferred "metadata-only runs read" | 6 |

  Gaps: none. Experiments, Report and Calibration content is out of scope by the roadmap (P10, P7).
- **Type consistency:**
  - `take_frames` (Rust and wasm) → `Runner.take_frames?(): Uint8Array` (worker) → `onFrames(buffer: ArrayBuffer)` (client) → `runFrames(buf, runId)` (store) → `TokenTrack.append(decodeFrames(buf))`.
  - `TokenStatus` 0–3 matches `TOKEN_STATUS`.
  - `RunMeta`/`RunRecord.mode` (6) is used by 7, 9 and 10.
  - `MODE_LABEL` (9) replaces Task 7's local strings in Task 10.
  - `Imported`/`readImport` (6) is consumed by `ImportButton` (7), which 8 and 10 reuse.
  - `importDoc` (7) is used by 8.
- **Review Focus:** each of the five lines has named tests in the owning task.
- **Proportion:** the code blocks are interfaces, test names and assertions. Function bodies appear only for exact copy and the frames layout.
