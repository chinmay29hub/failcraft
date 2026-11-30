# Failcraft P11: Launch Readiness — Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make Failcraft launchable at any moment. Every page stays inside its budgets and passes accessibility and SEO gates. Old share links replay on the engine build they were made with. The site deploys to Vercel as static files with strict security headers. The CLI release pipeline (GoReleaser, Homebrew cask, cosign, GHCR image by digest, install script, release-please) exists as configuration and passes dry runs. The docs and project files describe what was actually built.

**Architecture:**

- **Gates extend the P4/P3a specs; they do not duplicate them.** `budget.spec.ts`, `a11y.spec.ts` and `seo.spec.ts` stop listing pages by hand. They read every exported page (from `apps/web/out/` or `sitemap.xml`), so a page added later is gated automatically. A new engine-size check closes the gap between `CONTRIBUTING.md` (which claims a 1.5 MB gate) and `budget.spec.ts` (which has none).
- **CSP is computed at build time.** `apps/web/scripts/csp.mjs` runs after `next build`. It writes a `<meta http-equiv="Content-Security-Policy">` into every exported HTML file, with a `sha256-` hash for each inline script. So the same strict policy applies on Vercel, in the CLI's local UI (it embeds the same export) and in local e2e. `frame-ancestors` cannot live in a meta tag, so it is a Vercel header that exempts `/embed/` (P10).
- **Vercel deploys use prebuilt output** (Ruling R7: Vercel build images have no Rust). CI builds the engine and the site. `apps/web/scripts/vercel-output.mjs` writes `.vercel/output/` in Build Output API v3 format (static files plus `config.json` routes for headers, trailing-slash redirects and 404). `vercel deploy --prebuilt` uploads it. This plan writes that workflow but never runs it.
- **Versioned engine assets.**
  - Each release attaches the current engine's two files as release assets.
  - A checked-in manifest, `engine-archive.json`, lists the archived versions with sha256 hashes. At deploy time, `scripts/engine-archive.mjs restore` downloads them, verifies them and places them at `public/engine/<version>/`.
  - The workspace checks whether a share link's engine exists (a version-pattern guard, then a HEAD request, then the engine's own reported version). If it exists, the link replays on it. If not, the workspace offers "Re-run with the current engine" (spec §8.4).
  - Released goldens are frozen copies under `testdata/goldens/released/<version>/`, so a released engine version can never produce two results.
- **Release = one workflow**, because tags created with `GITHUB_TOKEN` do not trigger other workflows. The jobs run in order:
  1. release-please opens or merges the release PR.
  2. On a release, the multi-arch `failcraft-services` image is pushed to GHCR and cosign-signed by digest.
  3. GoReleaser builds the CLI with that digest injected through `-ldflags`. It signs `checksums.txt` with cosign (keyless) and updates the Homebrew tap.
  - Locally, only `goreleaser check`, `release --snapshot --skip=publish,sign`, actionlint, single-platform image builds and script tests run.

**Tech stack:**

| Area | Tools (pin the latest stable at execution time unless a version is given; record each pin in the report) |
|---|---|
| Web gates | Playwright 1.65 · @axe-core/playwright 4.14 · Lighthouse 13.6.0 (via `npx`) · Node 26 `node:crypto`/`node:zlib` |
| Deploy | Vercel Build Output API v3 · `vercel` CLI (pinned exact version, CI only) · `@vercel/analytics` (production builds only) |
| Release | GoReleaser v2 (`v2.20.3` or the latest v2 patch; `homebrew_casks` with `hooks.post.install_steps` needs ≥ v2.19) · cosign (keyless, CI only, via `sigstore/cosign-installer`) · release-please (`googleapis/release-please-action` v4) · docker buildx · actionlint (latest v1) |
| Supply chain | CodeQL (`github/codeql-action` v3 or later) · Renovate (config only) |
| Repo-level script tests | `node --test` (Node 26 standard library only: no new dependency) |

- **Current docs:** before writing GoReleaser, Vercel, cosign, release-please or CodeQL config, fetch current docs with the `ctx7` CLI (`npx ctx7@latest library …`, then `docs …`). If a key named here differs from the docs, use the documented key and note it under "Rulings needed".

**Spec:** [`2026-11-29-failcraft-design.md`](../../../2026-11-29-failcraft-design.md). This plan covers §5 (static hosting, determinism), §6.4 (docs), §8.4 (performance targets, versioned engine builds), §8.6 (static export, analytics, browsers, accessibility), §8.7 (distribution), §9 (performance budgets, accessibility checks, visual regression), §10 (supply chain, live-site CSP) and §11 (CI/CD, release-please, GoReleaser + Homebrew, docs versioned with releases, code of conduct, issue templates).

**Also read:** the [roadmap](2026-11-29-failcraft-roadmap.md) (P11 row: "runs last"), [P4](2026-11-29-failcraft-p4-site-content.md) (the gates this plan extends), [P10](2026-11-30-failcraft-p10-experiments-reports-embeds.md) (`/embed/` must stay frameable), [P6b](2026-11-30-failcraft-p6b-real-mode-own-instance.md) (D12: GHCR publishing deferred to P11), [P8](2026-11-30-failcraft-p8-kubernetes-target.md) (K3: no bring-your-own cluster; affects docs copy), and the ledgers under `.superpowers/sdd/*/progress.md`.

## Global Constraints

- **NO PUBLISHING (HARD).** No task pushes, tags, releases, deploys, uploads, signs with a real identity, or logs in to any registry.
  - Never run: `goreleaser release` without `--snapshot`, `docker push`, `docker login`, `docker buildx … --push`, `cosign sign*`, `vercel` (any subcommand), `gh release`, or `npm publish`.
  - GitHub workflows are written and linted (actionlint) but never triggered.
  - Secrets are referenced by name only (`VERCEL_TOKEN`, `VERCEL_ORG_ID`, `VERCEL_PROJECT_ID`, `HOMEBREW_TAP_TOKEN`). No task creates, reads or prints a secret value.
- **Git:** agents never stage, commit, stash, branch, tag, reset or push. Every task ends with: "Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report."
- **Kubernetes and cloud:** P11 has no Kubernetes work. Never run `gcloud`, `kubectl`, `helm`, `kind`, `k3d` or `minikube`, and never read or modify `~/.kube`, `KUBECONFIG` or `~/.config/gcloud`. If any later fix ever needs a cluster, it must use an isolated kind cluster with a dedicated `KUBECONFIG` file under the repo's `tmp/` (P8's `make k8s-it` harness), and only with the owner's approval. Otherwise stop and report BLOCKED.
- **Commands:**
  - Run everything from the repo root. Prefix every JS command, and every `make` target that runs pnpm or node, with `PATH=/opt/homebrew/bin:$PATH` (Node 26, pnpm 11.22.0).
  - `… <script>` is short for `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/web <script>`, for example `… build`, or `… e2e budget` (Playwright file filter).
  - `… lint` is short for `PATH=/opt/homebrew/bin:$PATH pnpm exec biome check <changed paths>`. Before it, run `biome check --write <changed paths>` (100-column rule).
  - Repo-level script tests: `PATH=/opt/homebrew/bin:$PATH node --test scripts/*.test.mjs` (`make scripts-test`, from Task 1).
  - Go tools run as `go run <module>@<pinned version>` (no global installs, no Homebrew installs).
  - An RTK hook may condense output. If a result is empty, garbled or contradicts its exit code, re-run it as `rtk bypass <cmd>`.
- **Static site (§5, §8.6):** keep `output: "export"`, `trailingSlash: true` and `images.unoptimized`. No middleware, server actions, ISR or request-time handlers. Static GET handlers with `dynamic = "force-static"` stay allowed (Ruling P4-1). No COOP/COEP headers (§8.4: they break embeds).
- **Determinism and goldens:** P11 changes no engine logic. Existing goldens stay byte-identical. Every Rust touch is verified with `cargo test --locked -p failcraft-registry --test golden`, which compares and never rewrites. No agent runs `make goldens` or `make freeze-goldens` against the real `testdata/`. The owner freezes goldens right before the first release. A task whose change would alter a golden stops and reports.
- **Budgets (§8.4), copied verbatim:** "Initial JS ≤ 300 KB gzipped; engine ≤ 1.5 MB gzipped, loaded when the workspace opens". "Default 2,000-buyer scenario < 200 ms on a mid-range laptop". "1M buyers, exact engine ≤ 10 s on an Apple M1/M2-class laptop, with bounded memory". "Any scenario, flow engine ≤ 2 s" (owned by P5's perf test). Never raise a budget to make a test pass. If a budget fails, find the cause; if it cannot be fixed inside the task, stop and report the number.
- **Accessibility bar (Ruling P3a-4):** no WCAG A/AA violation of any impact (tags `wcag2a`, `wcag2aa`, `wcag21a`, `wcag21aa`, plus `wcag22aa` on the workspace), one `h1` per page, and only `.react-flow__attribution` excluded. Never exclude Failcraft markup.
- **Names:**
  - Site: `SITE_URL = https://failcraft.vercel.app`.
  - Repo: `REPO_URL = https://github.com/failcraft/failcraft`, still the placeholder (Rulings R12/P4-2).
  - Workflows and GoReleaser templates never hard-code the GitHub owner. They use `${{ github.repository }}`, `${{ github.repository_owner }}` and GoReleaser's git-remote detection.
  - The Go module path is `github.com/chinmay29hub/failcraft/...`. Do not change it (see "Owner decisions").
- **Workflow security (code-security skill, GitHub Actions):**
  - Every `uses:` is pinned to a full 40-hex commit SHA with a `# vX.Y.Z` comment.
  - Top-level `permissions:` is `contents: read` or `{}`. Jobs widen permissions only for what they need.
  - No `pull_request_target`. Never interpolate `${{ github.event.* }}` text into `run:` scripts; pass it through `env:`.
- **Licences:** new dependencies must be OSI-licensed. Check each one with `npm view <pkg> license` or the module's LICENSE file, and record the result.
- **Shared files** (`Makefile`, `.gitignore`, `CONTRIBUTING.md`, `README.md`, `DESIGN.md`, `.github/workflows/ci.yml`, `apps/web/package.json`, `pnpm-lock.yaml`): re-read right before editing, make a minimal `Edit`, and never rewrite the file. Change the lockfile only through `pnpm add` or `pnpm install`, and never run two pnpm commands at once. Builds and e2e share `apps/web/.next` and `apps/web/out`, so no two tasks build or run e2e at the same time.
- **Honesty (§4):** the site never claims an unreleased CLI is installable (Task 13's release note component), and no modelled number is ever presented as a benchmark.

## Review Focus

1. **A hostile or odd `engine_version` in a share link** (`../../x`, `0.1.0/../../evil`, `<img>`, 300 characters, a version that exists as a folder but contains a different engine). Expected: no request outside `/engine/<semver>/`, no auto-run, and an offer to re-run with the current engine. Tests: `engineAvailable rejects non-semver versions without a request` and `an impostor engine folder is treated as unavailable` (Task 10, unit and e2e).
2. **CSP silently breaking the app.** Trigger: an inline script Next or Fumadocs inserts at runtime, the wasm worker, docs search, `/embed/`, or the workspace run path. Expected: zero `securitypolicyviolation` events on every page type in all three browsers, including a full workspace run. Test: `csp.spec.ts` (Task 6).
3. **Tampered or partial downloads** (the install script's archive, an archived engine file). Expected: refuse, name the file and both hashes, and install or write nothing. Tests: `refuses a tampered archive and installs nothing` (Task 1); `restore refuses a tampered file and writes nothing for that version` (Task 2).
4. **A release missing a piece** (an empty or tag-only services ref, unbuilt CLI assets, an engine version without frozen goldens). Expected: the release fails before anything is published. Tests: `TestLoadRejectsTagOnlyReleaseRef` (Task 3); the GoReleaser before-hook and the `release.yml` frozen-goldens step, both checked in `scripts/release.test.mjs` (Task 12).
5. **An unsupported machine running the install script** (native Windows/MSYS, FreeBSD, 32-bit ARM). Expected: a clear message pointing to WSL2 or the release zip, exit 1, nothing installed. Test: `rejects an unsupported OS` and `rejects an unsupported CPU` (Task 1).

Also pinned:

- Preview deployments must not be indexed (`preview adds X-Robots-Tag noindex`, Task 11).
- A page added later must not escape the gates (`every page type is budgeted`, Task 7; `the audit covers every sitemap page`, Task 8).
- A released engine whose goldens drift must fail CI (`frozen_violations_flags_a_changed_hash`, Task 4).

## Planner decisions

- **L1. CSP as a build-time meta tag with script hashes** (no `'unsafe-inline'` or `'unsafe-eval'` for scripts). `style-src` keeps `'unsafe-inline'`, because React style attributes need it and hashing attributes is impractical. The policy also covers the CLI's local UI over `http://127.0.0.1`, so it has no `upgrade-insecure-requests`. `frame-ancestors` goes in the Vercel header (L2). *Ruling candidate.*
- **L2. Vercel via Build Output API from CI** (resolves R7). The script writes the routes itself, with no new dependency. Preview builds add `X-Robots-Tag: noindex`. Vercel's Git auto-build stays disconnected (owner checklist), because it would build without Rust.
- **L3. Engine archive = two release assets per engine version plus a checked-in sha256 manifest.**
  - No tarball, so Node's standard library can verify the files.
  - The workspace probes at runtime (HEAD), so there is no generated list. The CLI's embedded UI therefore treats every older version as unavailable, which is correct.
- **L4. Frozen goldens end the P2a-34 pre-release exception at the first release.** The owner runs `make freeze-goldens` before tagging, and `release.yml` refuses to release an engine version that has no frozen goldens. *Ruling candidate* (P2a residual: "revisit at P11 release policy").
- **L5. The services image ref is injected at release through `-ldflags`** (`images.servicesRef`). `images.json` in git keeps `dev_ref`. `Load()` accepts only `ghcr.io/<owner>/failcraft-services@sha256:<64 hex>`.
- **L6. Homebrew cask, not formula** (`brews` is deprecated since GoReleaser v2.10). The binary is not notarized, so the cask removes the quarantine attribute through `install_steps`. Apple notarization is an owner decision.
- **L7. Archive names carry no version** (`failcraft_<os>_<arch>.tar.gz`), so `releases/latest/download/…` URLs are stable for the install script and the docs.
- **L8. "`go install` from the repo" (§8.7) means building from a clone after `make cli-assets`.** The embedded assets are generated and gitignored. A plain `go install <module>@<version>` builds a binary whose commands name the missing make target (P6a behaviour, unchanged). The docs say so. *Ruling candidate.*
- **L9. "Docs versioned with releases" (§11) means each docs page states the release it describes and links to the docs source at that tag.** Old releases' docs are read on GitHub; there is no multi-version hosting. *Ruling candidate.*
- **L10. Analytics (§8.6, "owner may veto")** uses cookieless `@vercel/analytics`. It is compiled in only when `NEXT_PUBLIC_FAILCRAFT_ANALYTICS=1`, which only the production deploy job sets. The CLI build never sets it. Vetoing it means deleting one line in `deploy.yml`.
- **L11. Perf budgets get one calibration knob,** `FAILCRAFT_PERF_SLACK` (default `1`). It multiplies every wall-clock budget, so the nightly runner (slower than an M1) uses `2` while local runs keep the spec numbers.
- **L12. Skipped (YAGNI; add when asked):** SBOMs, Apple notarization, JSON-LD structured data, multi-version docs hosting, a Windows install script (Windows users use WSL2 per §5, or the zip), and the Java runtime (§12: later).

## Assumed contracts

| # | Assumption | Status on 2026-11-30 | Used by | If it does not hold |
|---|---|---|---|---|
| A1 | P3b and P10 are complete in `apps/web`. `lib/workspace/load.ts` still exports `LoadResult {doc, designId?, run?, autoRun, notice?}` and `LoadDeps`, and `fromShare` compares `p.engine_version` with `ENGINE_VERSION`. `components/workspace/workspace.tsx` renders `notice` and passes `client: getEngineClient` to the run controller. `share-dialog.tsx` encodes `engine_version` | P3a landed; P3b/P10 planned | 6–11 | Step 0 of Task 10 re-reads these files and adapts call sites only |
| A2 | P10's `/embed/` exists, is `noindex`, is not in the sitemap, and is already in `a11y.spec.ts`/`budget.spec.ts` | planned | 6–9, 11 | Tasks 7–9 add it to their unlinked-page list |
| A3 | The Go lane (P6b, P6c, P8, P9) is complete. `images.json` still has `failcraft-services` with an empty `ref` and `dev_ref: "failcraft-services:dev"`. `Table.Resolve` returning `dev == false` makes `up` pull the ref (as for every pinned image). `services/Dockerfile` builds every service binary into one image | P6a landed; others planned | 3, 12 | Task 3 Step 0 reads `up.go`; if the non-dev path does not pull, it stops and reports |
| A4 | P6a Task 17 put `go-test`/`go-lint` into `make ci` and Go setup into `ci.yml` | pending | 12 | Task 12 pins whatever steps exist and does not add Go steps |
| A5 | P2b, P2d, P5 and P3b added their perf tests to `sims/flashsale/model/tests/perf.rs`, each as `assert!(el < Duration…)` | planned | 5 | Task 5 wraps whatever asserts exist |
| A6 | Engine version still `0.1.0` (no release yet). `apps/web/lib/engine-version.generated.ts` holds `export const ENGINE_VERSION = "<v>";` | true | 2, 10 | none |
| A7 | The CLI's commands are whatever `failcraft --help` prints at execution time (P7 adds `calibrate`, P8 `--target k8s`) | planned | 13 | Docs list only commands that exist |

## Owner decisions (not agent tasks; listed in Task 13's final report)

- Name the real repository. `REPO_URL`, `install.sh`'s `FAILCRAFT_REPO` default, the docs and `robots.txt`'s site URL change together. The Go module path must equal the repo path, or `go install` from the module proxy breaks.
- Create the `homebrew-tap` repository and the `HOMEBREW_TAP_TOKEN` secret (a fine-grained token with contents write on the tap only). Create the Vercel project (with Git auto-builds off) and the `VERCEL_*` secrets. Make the GHCR package public after the first push.
- Veto or keep analytics (L10). Decide on Apple notarization (L6).
- Before the first release: run `make freeze-goldens` and commit `testdata/goldens/released/<engine version>/`.
- After each release: paste the printed `engine-entry.json` line into `engine-archive.json`.

---

## File map

```text
install.sh                                        # T1  POSIX installer (release asset)
scripts/install.test.mjs                          # T1
scripts/engine-archive.mjs scripts/engine-archive.test.mjs   # T2
engine-archive.json                               # T2  {"engines": []}
cli/internal/images/images.go images_test.go      # T3
engine/registry/tests/golden.rs                   # T4  frozen-goldens check
packages/engine-wasm/test/perf.test.ts            # T5
sims/flashsale/model/tests/perf.rs                # T5  budget() slack wrapper
.github/workflows/perf.yml                        # T5  nightly, informational
apps/web/scripts/csp.mjs  apps/web/test/csp.test.ts  apps/web/e2e/csp.spec.ts   # T6
apps/web/e2e/budget.spec.ts  apps/web/scripts/lighthouse.mjs                    # T7
apps/web/e2e/a11y.spec.ts  apps/web/e2e/visual.spec.ts (+ snapshots)            # T8
apps/web/e2e/seo.spec.ts                                                        # T9
apps/web/lib/engine.ts  apps/web/lib/workspace/load.ts  apps/web/components/workspace/{workspace,share-dialog}.tsx
apps/web/test/engine.test.ts  apps/web/test/load.test.ts  apps/web/e2e/engine-versions.spec.ts  # T10
apps/web/scripts/vercel-output.mjs  apps/web/test/vercel-output.test.ts  apps/web/app/layout.tsx
.github/workflows/deploy.yml                                                    # T11
.goreleaser.yaml  release-please-config.json  .release-please-manifest.json  version.txt
.github/workflows/{release,codeql}.yml  renovate.json  scripts/release.test.mjs  # T12 (+ ci.yml pins)
README.md  CONTRIBUTING.md  CODE_OF_CONDUCT.md  SECURITY.md  .github/ISSUE_TEMPLATE/*  .github/pull_request_template.md
apps/web/content/docs/{run-locally,add-a-simulation}.mdx  meta.json  apps/web/components/release-note.tsx
apps/web/lib/site.ts  apps/web/next.config.mjs                                  # T13
Makefile  .gitignore                              # T1, T3, T4, T5, T7, T11, T12 (minimal edits)
```

## Parallel groups

Task numbers are ids, not order. A group starts when its "starts when" holds. Tasks inside a group run at the same time only where "with" allows.

| Group | Tasks | Runs with | Starts when |
|---|---|---|---|
| **G0** (now) | 1 ∥ 2 | every other lane: files are disjoint (`install.sh`, `scripts/`, `engine-archive.json`) | now. Only Task 1 edits the `Makefile` in G0 (`scripts-test`); Task 2 runs `node --test scripts/engine-archive.test.mjs` directly |
| **G1** | 3 | Rust and Web lanes | the Go lane (P6b, P6c, P8, P9) is complete and nothing is editing `cli/internal/images` |
| **G2** | 4 ∥ 5 | Web lane, G1 | the Rust lane (P2b, P2c, P2d, P5) is complete and P3b's token perf task has landed. The two tasks edit different `Makefile` targets: apply each edit as one `Edit` right after re-reading |
| **G3a** | 6 | G1, G2 | P3b, P10 and P7's UI tasks are complete in `apps/web`, and `make engine-assets` has been run since G2 |
| **G3b** | 7 ∥ 9 ∥ 10 | G1, G2 | Task 6 is done. Files are disjoint; **builds and e2e are serial** (one `.next`/`out`) |
| **G3c** | 8 | G1 | G3b is done (the audit must see the final UI; its fixes may touch any component) |
| **G3d** | 11 | G1 | Tasks 2, 6 and 8 are done |
| **G4** | 12 | — | Tasks 1–5 and 11 are done (it lints and SHA-checks every workflow, including `perf.yml` and `deploy.yml`) |
| **G5** | 13 | — | Task 12 is done |

Dependency notes:

- Tasks 1 and 2 have no dependency on any unfinished phase and can start immediately.
- Task 3 is the only Go change.
- Tasks 4 and 5 are the only Rust/wasm touches.

---

### Task 1: Install script

**Files:**
- Create: `install.sh` (mode 0755), `scripts/install.test.mjs`
- Modify: `Makefile` (add `scripts-test` to `.PHONY`, the target, and one line `$(MAKE) scripts-test` at the end of `ci:`)

**Interfaces:**
- Consumes: nothing.
- Produces:
  - `install.sh`, configured only through these env vars:
    - `FAILCRAFT_VERSION` (default `latest`; otherwise must match `v<maj>.<min>.<patch>[-pre]`);
    - `FAILCRAFT_INSTALL_DIR` (default `$HOME/.local/bin`);
    - `FAILCRAFT_REPO` (default `failcraft/failcraft`, R12 placeholder);
    - `FAILCRAFT_DOWNLOAD_BASE` (default `https://github.com/$FAILCRAFT_REPO/releases`).
  - URLs: `$BASE/latest/download/<file>` or `$BASE/download/<version>/<file>`.
  - Files: `failcraft_<os>_<arch>.tar.gz` (os `darwin|linux`, arch `amd64|arm64`), `checksums.txt`, `checksums.txt.sigstore.json`. Task 12's GoReleaser names must match.
  - Make target `scripts-test`: `PATH=/opt/homebrew/bin:$$PATH node --test scripts/*.test.mjs`.

- [ ] **Step 1: Write the failing tests** in `scripts/install.test.mjs` (`node:test`, `node:assert/strict`, `node:http`, `node:child_process`; no dependencies).
  - Fixture:
    - A temp release dir holds a fake `failcraft` (`#!/bin/sh\necho "failcraft version test"`), tarred with the system `tar` as `failcraft_<os>_<arch>.tar.gz` for this host. Map `process.platform` darwin→darwin, linux→linux and `process.arch` x64→amd64, arm64→arm64.
    - `checksums.txt` uses GNU format (`<sha256>  <file>`).
    - An `http.createServer` on `127.0.0.1:0` serves the dir under `/download/<v>/` and `/latest/download/`, and records each requested path.
    - Each test runs `sh install.sh` with env `FAILCRAFT_DOWNLOAD_BASE=http://127.0.0.1:<port>`, `FAILCRAFT_INSTALL_DIR=<tmp>/bin`, `HOME=<tmp>`, and `PATH=<tmp>/fakebin:/usr/bin:/bin`.
  - Tests and assertions:
    - `install.sh parses under sh -n`: exit 0.
    - `installs the binary for this machine and verifies its checksum`: exit 0. `<tmp>/bin/failcraft` exists, has mode `& 0o111` ≠ 0, and running it prints `failcraft version test`. stdout contains `cosign not found; verified the SHA-256 checksum only.`
    - `pins a version`: `FAILCRAFT_VERSION=v1.2.3`, so every recorded path starts with `/download/v1.2.3/`.
    - `refuses a malformed version`: `FAILCRAFT_VERSION='v1;rm'` gives exit 1, stderr contains `FAILCRAFT_VERSION`, and zero requests are recorded.
    - `refuses a tampered archive and installs nothing`: with a checksums line whose hash is 64 zeros, exit 1, stderr contains `checksum mismatch` and the archive name, and `<tmp>/bin/failcraft` does not exist.
    - `refuses a missing checksum line`: exit 1, stderr contains `no checksum`.
    - `refuses a plain-http base that is not loopback`: `FAILCRAFT_DOWNLOAD_BASE=http://example.com/r` gives exit 1, stderr contains `https`, and zero requests are recorded.
    - `verifies the cosign bundle when cosign is present`: a fake `<tmp>/fakebin/cosign` writes its argv to a file and exits 0. Install exits 0. The argv contains `verify-blob`, `--bundle`, `--certificate-oidc-issuer` `https://token.actions.githubusercontent.com` and `--certificate-identity-regexp` `^https://github.com/failcraft/failcraft/\.github/workflows/release\.yml@refs/tags/v`.
    - `fails when cosign rejects the bundle`: the fake cosign exits 1, so install exits 1 and nothing is installed.
    - `rejects an unsupported OS`: a fake `uname` prints `SunOS` for `-s`, so exit 1 and stderr contains `unsupported OS: SunOS` and `WSL2`.
    - `rejects an unsupported CPU`: the fake `uname` prints `Linux` for `-s` and `armv7l` for `-m`, so exit 1 and stderr contains `unsupported CPU: armv7l`.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH node --test scripts/install.test.mjs`. Expected: FAIL (`install.sh` missing).
- [ ] **Step 3: Implement `install.sh`.**
  - `#!/bin/sh` and `set -eu`. A `mktemp -d` work dir is removed by `trap … EXIT`.
  - OS map: `Darwin`→`darwin`, `Linux`→`linux`. Anything else gives `unsupported OS: <x>. On Windows, use WSL2 or download the zip from the releases page.`
  - CPU map: `x86_64|amd64`→`amd64`, `arm64|aarch64`→`arm64`.
  - The base must start with `https://`, or with `http://127.0.0.1`, `http://localhost` or `http://[::1]`. Otherwise: `FAILCRAFT_DOWNLOAD_BASE must be https`.
  - Download with `curl -fsSL` (add `--proto '=https' --tlsv1.2` for https bases).
  - Hash with `sha256sum` if present, else `shasum -a 256`. Compare against the archive's exact line in `checksums.txt`.
  - If `cosign` is on `PATH`, run `cosign verify-blob --bundle checksums.txt.sigstore.json --certificate-identity-regexp "^https://github.com/${REPO}/\.github/workflows/release\.yml@refs/tags/v" --certificate-oidc-issuer https://token.actions.githubusercontent.com checksums.txt` before the checksum check.
  - Extract only `failcraft` (`tar -xzf <archive> -C <work> failcraft`). Then `mkdir -p "$DIR"` and `install -m 0755` (fall back to `cp` plus `chmod 755`).
  - Print `Installed failcraft to <path>`. If `$DIR` is not on `PATH`, add `Add <dir> to your PATH.`
  - Every error goes to stderr with exit 1.
- [ ] **Step 4: Run** the same command. Expected: 11 tests pass. Add the `Makefile` target, then run `PATH=/opt/homebrew/bin:$PATH make scripts-test`. Expected: exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 2: Engine archive (pack and restore)

**Files:**
- Create: `scripts/engine-archive.mjs`, `scripts/engine-archive.test.mjs`, `engine-archive.json` (`{ "engines": [] }`)

**Interfaces:**
- Consumes: `apps/web/public/engine/<v>/{worker.js,failcraft_engine_wasm_bg.wasm}` and `apps/web/lib/engine-version.generated.ts` (A6).
- Produces (all exported from `scripts/engine-archive.mjs`; the CLI dispatches on `process.argv[2]`):
  - `ENGINE_FILES = ["worker.js", "failcraft_engine_wasm_bg.wasm"]`.
  - `type Entry = { version: string; base: string; sha256: Record<"worker.js"|"failcraft_engine_wasm_bg.wasm", string> }`.
  - `validateManifest(obj: unknown): Entry[]`. It throws an `Error` naming the entry. Rules:
    - version matches `^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$`;
    - `base` is `https://…/`, or `http://127.0.0.1|localhost|[::1]…/`, and ends with `/`;
    - each sha is 64 lowercase hex characters;
    - versions are unique.
  - `currentVersion(root: string): string` reads the generated TS file with `/ENGINE_VERSION = "([^"]+)"/`.
  - `pack({ root, outDir, base }): Entry`:
    - copies each file to `<outDir>/engine-<v>-<file>`;
    - writes `<outDir>/engine-entry.json`;
    - returns the entry.
  - `restore({ root, manifest, fetchFn = fetch }): Promise<{ restored: string[]; skipped: string[] }>`:
    - skips the current version;
    - skips a version whose files are already present with matching hashes;
    - downloads `base + "engine-<v>-" + file`;
    - verifies, writes to `<dir>.tmp-<pid>`, and renames into `apps/web/public/engine/<v>/` only when both files verify.
  - CLI:
    - `node scripts/engine-archive.mjs pack <outDir> --base <url>` prints the entry JSON on one line.
    - `node scripts/engine-archive.mjs restore` reads `engine-archive.json` and exits 1 on any error, with `engine <v>: <file> sha256 <got> != <want>`.

- [ ] **Step 1: Write the failing tests** (`node:test`; temp `root` dirs with a fake generated TS file and fake engine files):
  - `validateManifest rejects a traversal version`: `{engines:[{version:"../x",…}]}` throws `/version/`.
  - `validateManifest rejects an http base off loopback`: `base:"http://example.com/"` throws `/https/`.
  - `validateManifest rejects a short sha and duplicate versions`: two cases, each throws.
  - `pack writes both files and an entry whose hashes match`: the files exist under `outDir`, and `entry.sha256["worker.js"]` equals the `createHash("sha256")` of the source.
  - `restore downloads, verifies and skips the current version`:
    - setup: a local `http.createServer` on `127.0.0.1:0` serves the packed files of a fake `0.0.9`, and the current version is `0.1.0`;
    - `restored` equals `["0.0.9"]` and `skipped` equals `["0.1.0"]`;
    - both files exist with the right bytes.
  - `restore refuses a tampered file and writes nothing for that version`: the server returns altered wasm bytes. The promise rejects with a message containing `failcraft_engine_wasm_bg.wasm` and `!=`. `public/engine/0.0.9/` does not exist, and no `.tmp-` dir remains.
  - `restore is idempotent`: the second call makes 0 requests and reports `skipped` with `"0.0.9"`.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH node --test scripts/engine-archive.test.mjs`. Expected: FAIL (module missing).
- [ ] **Step 3: Implement** with `node:fs`, `node:crypto` and global `fetch` only. `restore` checks `res.ok` and names the URL on failure.
- [ ] **Step 4: Run** the same command. Expected: 7 tests pass. Then run `PATH=/opt/homebrew/bin:$PATH node scripts/engine-archive.mjs restore`. Expected: exit 0 with nothing restored (the manifest is empty).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 3: Services image pinned by digest

**Files:**
- Modify: `cli/internal/images/images.go`, `cli/internal/images/images_test.go`, `Makefile` (add `services-image-multiarch`)

**Interfaces:**
- Consumes: A3.
- Produces:
  - `var servicesRef string` in package `images`, set only by `-ldflags "-X github.com/chinmay29hub/failcraft/cli/internal/images.servicesRef=<ref>"` (Task 12).
  - `const ServicesImage = "failcraft-services"`.
  - `var servicesRefPattern = regexp.MustCompile(`^ghcr\.io/[a-z0-9][a-z0-9._-]*/failcraft-services@sha256:[0-9a-f]{64}$`)`.
  - `Load()` behaviour: when `servicesRef != ""`, it validates the ref. On failure it returns `images: release services ref %q is not a ghcr.io digest ref`. On success it sets the entry's `Ref` to the value and `Tag` to the part before `@`.
  - Make target `services-image-multiarch`, two single-platform builds with no push and no builder change:
    - `docker buildx build --platform linux/amd64 -t failcraft-services:multiarch-amd64 services`
    - `docker buildx build --platform linux/arm64 -t failcraft-services:multiarch-arm64 services`

- [ ] **Step 0:** Read `cli/cmd/failcraft/up.go` and confirm that `dev == false` pulls the ref (A3). If it does not, stop and report.
- [ ] **Step 1: Write the failing tests.** Each sets `servicesRef` and restores it with `t.Cleanup`.
  - `TestLoadWithoutReleaseRefUsesDevImage`: `Resolve(ServicesImage)` returns `("failcraft-services:dev", true, nil)`.
  - `TestLoadOverlaysReleaseRef`: with ref `ghcr.io/acme/failcraft-services@sha256:` plus 64 `a`s, `Resolve` returns that ref with `dev == false`, and `t[ServicesImage].Tag == "ghcr.io/acme/failcraft-services"`.
  - `TestLoadRejectsTagOnlyReleaseRef`: `ghcr.io/acme/failcraft-services:v1.0.0` makes `Load()` return an error containing `not a ghcr.io digest ref`.
  - `TestLoadRejectsOtherRegistry`: `docker.io/acme/failcraft-services@sha256:` plus 64 `a`s also errors.
- [ ] **Step 2: Run** `cd cli && go test -race ./internal/images/...`. Expected: FAIL (undefined `servicesRef`).
- [ ] **Step 3: Implement** in `images.go`. Leave `images.json` unchanged.
- [ ] **Step 4: Run** `cd cli && go test -race ./internal/images/... && golangci-lint run ./internal/images/...`. Expected: PASS, 0 issues.
  - Then run `make services-image-multiarch`. Expected: two successful builds and no push. If the arm64 build cannot run on this host, record the error. That is not a failure of this task, because the release job builds both platforms with QEMU.
  - Then run `PATH=/opt/homebrew/bin:$PATH make go-test go-lint`. Expected: exit 0.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 4: Frozen goldens for released engine versions

**Files:**
- Modify: `engine/registry/tests/golden.rs`, `Makefile` (add `freeze-goldens`)

**Interfaces:**
- Consumes: the existing golden file format (`{cases:[{name, request, result_hash, output_hash, events_processed, engine_version}]}`).
- Produces:
  - `fn frozen_violations(released: &Path, current: &Path) -> Vec<String>`, a test-file helper. For every case in `released/*.json`, the same file in `current` must have a case with the same `name`, and equal `request`, `result_hash`, `output_hash` and `events_processed`. Each mismatch or missing case yields `"<file>: <case>: <field> changed"` or `"<file>: <case>: missing"`. New cases and new files are allowed.
  - Test `released_goldens_are_frozen`:
    - dir: `testdata/goldens/released/<env!("CARGO_PKG_VERSION")>/`;
    - passes when the dir is absent;
    - otherwise asserts `frozen_violations(...)` is empty, with the message `engine <v> is released: bump the engine version (CONTRIBUTING: Goldens and the engine version)` plus the list.
  - Make target `freeze-goldens`:
    - `v=$$(awk -F'"' '/^version = / {print $$2; exit}' Cargo.toml); test ! -e testdata/goldens/released/$$v || { echo "goldens for $$v are already frozen"; exit 1; }; mkdir -p testdata/goldens/released/$$v && cp testdata/goldens/*.json testdata/goldens/released/$$v/`.
  - The owner runs `freeze-goldens`; agents never do.

- [ ] **Step 0:** Check that every golden reader skips subdirectories: `golden.rs`, `packages/engine-wasm/test/determinism.test.ts`, `apps/web/e2e/determinism.spec.ts` and any P5/P2b reader. Each must filter on files ending in `.json` at the top level only. If one would read `released/`, fix that reader in this task, in the same minimal way.
- [ ] **Step 1: Write the failing tests** in `golden.rs`. Fixtures live in `std::env::temp_dir().join(format!("fc-frozen-{}-{name}", std::process::id()))`, built from one real golden file copied and edited with `serde_json`:
  - `frozen_violations_flags_a_changed_hash`: altering `result_hash` of the first case gives exactly one violation, ending in `result_hash changed`.
  - `frozen_violations_flags_a_removed_case`: one violation, ending in `missing`.
  - `frozen_violations_allows_new_cases`: adding a case to `current` gives zero violations.
  - `released_goldens_are_frozen` (as above).
- [ ] **Step 2: Run** `cargo test --locked -p failcraft-registry --test golden frozen`. Expected: FAIL (`frozen_violations` not found).
- [ ] **Step 3: Implement** the helper and the test, and add the `Makefile` target.
- [ ] **Step 4: Run** `cargo test --locked -p failcraft-registry --test golden && cargo fmt --check && cargo clippy --locked -p failcraft-registry --all-targets -- -D warnings`. Expected: PASS, and the existing golden cases are unchanged. Do not run `make freeze-goldens`.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 5: Engine performance budgets

**Files:**
- Create: `packages/engine-wasm/test/perf.test.ts`, `.github/workflows/perf.yml`
- Modify: `sims/flashsale/model/tests/perf.rs`, `Makefile` (`perf:` gains the wasm line)

**Interfaces:**
- Consumes: `Runner`, `initSync` and `engine_info` from `../pkg/failcraft_engine_wasm.js` (as `determinism.test.ts` uses them); the golden case `preset-04-conditional-update-seed42` in `testdata/goldens/flashsale-presets.json`.
- Produces:
  - Env `FAILCRAFT_PERF=1` enables the wasm perf tests (`describe.skipIf(!process.env.FAILCRAFT_PERF)`).
  - Env `FAILCRAFT_PERF_SLACK` (a float, default `1`) multiplies every wall-clock budget, in TS and in Rust.
  - Rust helper in `perf.rs`: `fn budget(d: std::time::Duration) -> std::time::Duration`, which reads the env var and returns `d.mul_f64(slack)`.
  - `make perf`:
    - `cargo test --release --locked -p failcraft-sim-flashsale --test perf -- --ignored --nocapture`
    - `$(MAKE) wasm`
    - `FAILCRAFT_PERF=1 pnpm --filter @failcraft/engine-wasm exec vitest run test/perf.test.ts`

- [ ] **Step 1: Write the failing tests** in `perf.test.ts`:
  - `default 2,000-buyer scenario runs in under 200 ms`:
    - setup: `initSync` once; run the golden request 5 times, timing from `new Runner(json)` until a `done` update (step size `100_000`);
    - `expect(median).toBeLessThan(200 * SLACK)`;
    - the summary's `result_hash` equals the golden's, so the timed run is the real one;
    - print the 5 times.
  - `1M buyers on the exact engine run in at most 10 s with bounded memory`:
    - request: `structuredClone` of the golden request, with `params.scenario.buyers.count = 1_000_000`, `params.scenario.skus[0].stock = 250_000`, `params.scenario.buyers.arrival.window_ms = 60_000`, `duration_ms = 120_000` and `options.bucket_ms = 1000`;
    - `elapsed ≤ 10_000 * SLACK`;
    - `summary.events_processed > 1_000_000`;
    - `memory.buffer.byteLength ≤ 1024 * 1024 * 1024`, where `memory` is the `initSync` return's `memory` (wasm memory only grows, so this is the peak);
    - vitest timeout `120_000`;
    - print the elapsed time and memory in MiB.
    - If the engine refuses 1M buyers through validation, stop and report the message: the spec requires 1M.
  - In `perf.rs`, wrap every existing wall-clock assertion's bound in `budget(…)`. Do not change any bound value.
- [ ] **Step 2: Run** `make wasm && FAILCRAFT_PERF=1 PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-wasm exec vitest run test/perf.test.ts`. Expected: the tests run and report times. Record whether each passes. A budget failure here is a real finding: stop and report the numbers. Do not raise a budget.
- [ ] **Step 3:** Add `perf.yml`:
  - triggers: `schedule: cron "17 3 * * *"` and `workflow_dispatch`;
  - permissions: `contents: read`;
  - steps: the same toolchain setup as `ci.yml`, SHA-pinned, then `FAILCRAFT_PERF_SLACK=2 make perf`;
  - `timeout-minutes: 60`.
  - It is informational, never a required check (state this in a top comment).
- [ ] **Step 4: Run** `PATH=/opt/homebrew/bin:$PATH make perf` and `cargo test --locked -p failcraft-registry --test golden`. Expected: PASS, with every perf line printed (paste them into the report), and goldens unchanged. Also run `PATH=/opt/homebrew/bin:$PATH pnpm --filter @failcraft/engine-wasm test`. Expected: PASS (the perf tests are skipped without the env var).
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 6: Content-Security-Policy

**Files:**
- Create: `apps/web/scripts/csp.mjs`, `apps/web/test/csp.test.ts`, `apps/web/e2e/csp.spec.ts`
- Modify: `apps/web/package.json` (`"build": "next build && node scripts/csp.mjs"`), `DESIGN.md` (one line under the Embed or Security notes: "CSP is injected at build; inline scripts need no code change, but runtime-inserted inline scripts are blocked")

**Interfaces:**
- Consumes: the exported `apps/web/out/**/*.html`.
- Produces (exported from `csp.mjs`; `node scripts/csp.mjs [outDir=out]` rewrites every `.html` file under `outDir`):
  - `CSP_BASE`, exactly: `default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; font-src 'self'; connect-src 'self'; worker-src 'self'; object-src 'none'; base-uri 'self'; form-action 'self'`.
  - `inlineScriptHashes(html: string): string[]`: `'sha256-<base64>'` of the exact text of every `<script>` without a `src` attribute, in document order, de-duplicated.
  - `cspFor(html: string): string`: `CSP_BASE + "; script-src 'self' " + hashes.join(" ")`.
  - `injectCsp(html: string): string`: inserts `<meta http-equiv="Content-Security-Policy" content="…">` immediately after the opening `<head…>` tag, and replaces an existing CSP meta (idempotent).

- [ ] **Step 1: Write the failing unit tests** (`test/csp.test.ts`):
  - `hashes inline scripts and ignores external ones`: for `<head><script>a</script><script src="/x.js"></script></head>`, `inlineScriptHashes` equals `["'sha256-ypeBEsobvcr6wjGzmiPcTaeG7/gUfE5yuYB3ha/uSLs='"]`.
  - `the policy never allows inline or eval scripts`: `cspFor(html)` matches `/script-src 'self' 'sha256-/` and does not contain `'unsafe-inline'` inside the `script-src` directive, nor `'unsafe-eval'`. It contains `frame-ancestors` 0 times.
  - `injectCsp puts the meta first in head and is idempotent`: `injectCsp(injectCsp(h)) === injectCsp(h)`, and the meta's index is lower than the first `<script`.
- [ ] **Step 2: Write the failing e2e** `e2e/csp.spec.ts` (all three browsers):
  - `addInitScript` records `securitypolicyviolation` events as `${e.violatedDirective} ${e.blockedURI}` in `window.__csp`.
  - `test("no CSP violations on <path>")` for `/`, `/scenarios/`, the first story, `/docs/` (also type into docs search and wait for results), the first box, `/no-such-page/` and `/embed/#preset=01-naive-rmw`. After `networkidle`, `window.__csp` equals `[]`.
  - `test("a full workspace run causes no CSP violations")`: `runAndWait(page)` on `naive` (from `e2e/helpers.ts`), then `[]`.
  - `test("every exported page carries the CSP meta")` (chromium only): walk `out/**/*.html`. Every file contains `http-equiv="Content-Security-Policy"`.
- [ ] **Step 3: Run** `… exec vitest run test/csp.test.ts`. Expected: FAIL (module missing).
- [ ] **Step 4: Implement** `csp.mjs` and the build script change.
- [ ] **Step 5: Run** `… test`, `… build`, `… e2e csp`. Expected: PASS in chromium, firefox and webkit.
  - If a violation comes from a script that Next or Fumadocs inserts at runtime, do not add `'unsafe-inline'`. Find the feature that inserts it. Prefer removing or replacing it, and report it.
  - If a library needs `eval` (for example Zod's JIT), confirm it falls back without `eval` and that the page works. Never add `'unsafe-eval'`.
- [ ] **Step 6: Run** the full `… e2e`. Expected: every existing spec still passes. Then `… typecheck` and `… lint`.
- [ ] **Step 7:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 7: Site budgets for every page and the engine, plus Lighthouse

**Files:**
- Modify: `apps/web/e2e/budget.spec.ts`, `Makefile` (add `lighthouse`)
- Create: `apps/web/scripts/lighthouse.mjs`

**Interfaces:**
- Consumes: `ENGINE_VERSION` from `../lib/engine-version.generated`.
- Produces:
  - `budget.spec.ts`:
    - `BUDGET = 300 * 1024` (unchanged) and `ENGINE_BUDGET = 1.5 * 1024 * 1024`;
    - `exportedPages(out: string): string[]` lists every `index.html` under `out/` as a path ending in `/`, sorted, excluding `/lab/…`, plus `/404.html`.
  - `lighthouse.mjs`:
    - `node scripts/lighthouse.mjs <baseUrl> <outDir>` audits `/`, the first story, `/docs/`, the first box and `/sim/flashsale/`;
    - Lighthouse runs via `npx -y lighthouse@13.6.0 <url> --preset=desktop --only-categories=performance,accessibility,best-practices,seo --quiet --chrome-flags="--headless=new" --output=json --output-path=<outDir>/lh-<n>.json`, with `CHROME_PATH` from Playwright's chromium if it is unset;
    - it asserts `{performance: 0.9, accessibility: 0.95, "best-practices": 0.95, seo: 0.9}`, prints a score table, and exits 1 listing each miss. On localhost the SEO canonical points off-domain, so `canonical` audit failures are listed but never counted.
  - Make target `lighthouse`: serves `apps/web/out` on 4173 in the background, runs the script with `tmp/lighthouse`, then stops the server. It is not part of `make ci`.

- [ ] **Step 1: Write the failing tests** (replace the hand-written `paths` list):
  - `for (const path of exportedPages(out)) test(\`initial JS on ${path} is within the budget\`)`: same body as today. For `/404.html`, read that file instead of `<path>index.html`.
  - `test("every page type is budgeted")`: `exportedPages(out)` contains `/`, `/scenarios/`, `/sim/flashsale/`, `/docs/`, `/docs/boxes/`, `/embed/`, `/stories/${stories()[0].slug}/` and `/404.html`, and contains no path starting with `/lab/`.
  - `test("the engine is within its budget")`: the gzipped sizes of `out/engine/${ENGINE_VERSION}/worker.js` plus `failcraft_engine_wasm_bg.wasm` sum to `≤ ENGINE_BUDGET`. The message lists each size.
- [ ] **Step 2: Run** `… build && … e2e budget`. Expected: the new tests run. Record any page over budget as a real defect.
- [ ] **Step 3: Fix** any failure at its source (dynamic import, or drop the heavy feature). Never raise a budget. Then write `lighthouse.mjs` and the target.
- [ ] **Step 4: Run** `… e2e budget` (PASS), then `PATH=/opt/homebrew/bin:$PATH make lighthouse`. Expected: exit 0 with the score table; paste it into the report. If the workspace page misses a threshold, report it with the top three opportunities from the JSON. That is a finding, not a reason to lower the threshold.
- [ ] **Step 5:** Update `CONTRIBUTING.md`'s commands table: the `lighthouse` row, and the budget sentence, which is now true ("every exported page" and "the engine"). Re-read the file first.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 8: Accessibility audit, reflow and visual baselines

**Files:**
- Modify: `apps/web/e2e/a11y.spec.ts`, `apps/web/e2e/visual.spec.ts`, `apps/web/e2e/visual.spec.ts-snapshots/*` (new baselines), and any UI files the audit requires fixing

**Interfaces:**
- Consumes: `out/sitemap.xml`; `naive`/`runAndWait` from `e2e/helpers.ts`.
- Produces:
  - `sitemapPaths(): string[]` in `e2e/content.ts` reads `out/sitemap.xml` and returns pathnames, sorted. Task 9 reuses it.
  - `UNLINKED = ["/no-such-page/", "/embed/#preset=01-naive-rmw"]`.

- [ ] **Step 1: Write the failing tests:**
  - Replace the fixed `paths` with `[...sitemapPaths(), ...UNLINKED]`, keeping the same axe body (unchanged tags, one `h1`).
  - `test("the audit covers every sitemap page")`: the list length is `sitemapPaths().length + 2`, and it contains `/sim/flashsale/` and `/docs/boxes/`.
  - `test.describe("reflow at 320px")` (WCAG 1.4.10), viewport `{ width: 320, height: 640 }`: for `/`, `/scenarios/`, the first story, `/docs/` and the first box, `await page.evaluate(() => document.documentElement.scrollWidth)` is `≤ 320`.
  - `visual.spec.ts` gains `test("site page <name> matches the approved look at <w>")` for `home /`, `scenarios /scenarios/`, `story /stories/<first>/`, `docs /docs/` and `box /docs/boxes/<first>/`, each at 1280×800 and 375×812. Each uses the same skip guard (`FAILCRAFT_VISUAL` and chromium), `reducedMotion: "reduce"`, `fullPage: true` and `maxDiffPixelRatio: 0.01`.
- [ ] **Step 2: Run** `… build && … e2e a11y`. Expected: new failures, if any, are real defects; record each.
- [ ] **Step 3: Audit and fix.**
  - Run the installed **web-design-guidelines** skill on `apps/web/app`, `apps/web/components` and `sims/flashsale/ui/src`.
  - Check spec §8.6's list by hand on the workspace: keyboard-operable, visible focus, status text not colour alone, reduced motion.
  - Fix every axe, reflow and guideline finding at its source, following `DESIGN.md` tokens.
  - In the report, list anything deliberately left, with the reason.
- [ ] **Step 4: Run** `… e2e a11y` (PASS). Then run `PATH=/opt/homebrew/bin:$PATH make visual-update`, open every new PNG, compare it with `DESIGN.md` and the mockup, and then run `make visual`. Expected: PASS. Baselines are per platform and stay out of `make ci` (CONTRIBUTING already says so).
- [ ] **Step 5: Run** the full `… e2e`, `… test`, `… typecheck` and `… lint`. Expected: PASS.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 9: SEO completeness

**Files:**
- Modify: `apps/web/e2e/seo.spec.ts`, and metadata sources only if a test exposes a defect (`lib/seo.ts`, page `generateMetadata`)

**Interfaces:**
- Consumes: `sitemapPaths()` (Task 8, `e2e/content.ts`; if Task 8 has not landed, Task 9 adds it with that exact signature and Task 8 reuses it), and `SITE_URL`.
- Produces: tests only.

- [ ] **Step 1: Write the failing tests** (chromium only; plain `request.get` and HTML regexes, as in `crawl.spec.ts`):
  - `test("every sitemap page is indexable and canonical")`. For each path:
    - status is 200;
    - exactly one `<title>`;
    - `<link rel="canonical" href="${SITE_URL}${path}">`;
    - no `<meta name="robots"` containing `noindex`;
    - `meta[name=description]` content length is between 50 and 160;
    - `og:title` and `og:image` are present.
    - Collect all problems and `expect(problems).toEqual([])`.
  - `test("titles and descriptions are unique across the sitemap")`: no two sitemap pages share a `<title>`, and none share a description. The failure message lists the duplicate groups.
  - `test("unlinked pages are not indexed")`: `/embed/` and `/no-such-page/` carry `noindex`, and neither appears in `sitemap.xml`.
- [ ] **Step 2: Run** `… build && … e2e seo`. Expected: any failure is a real defect.
- [ ] **Step 3: Fix** at the source:
  - A description longer than 160 characters: truncate it in the metadata code at a word boundary, ending with `…`.
  - A description that is too short, or a duplicate: fix it if the text is written in code (a page's metadata). If it comes from a content file, report the file (content is owned by its writers) and do not edit the content files.
- [ ] **Step 4: Run** `… e2e seo crawl` and `… test`. Expected: PASS.
- [ ] **Step 5:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 10: Replay share links on their own engine version

**Files:**
- Modify: `apps/web/lib/engine.ts`, `apps/web/lib/workspace/load.ts`, `apps/web/components/workspace/workspace.tsx`, `apps/web/components/workspace/share-dialog.tsx`, the workspace store file that holds `notice` (Step 0 names it)
- Create/extend: `apps/web/test/engine.test.ts`, `apps/web/test/load.test.ts`, `apps/web/e2e/engine-versions.spec.ts`

**Interfaces:**
- Consumes: A1; `ENGINE_VERSION`.
- Produces:
  - `ENGINE_VERSION_PATTERN = /^\d+\.\d+\.\d+(-[0-9A-Za-z.]+)?$/` (the same rule as Task 2).
  - `getEngineClient(version: string = ENGINE_VERSION): EngineClient`, with one cached client per version, replaced after a crash.
  - `engineAvailable(version: string, fetchFn: typeof fetch = fetch): Promise<boolean>`:
    1. Return false, without a request, if the version fails the pattern.
    2. Return true if it equals `ENGINE_VERSION`.
    3. Otherwise return `(await fetchFn(\`/engine/${version}/worker.js\`, { method: "HEAD" })).ok`, with false on any throw.
  - `LoadDeps` gains `engineAvailable(version: string): Promise<boolean>`.
  - `LoadResult` gains `engineVersion?: string`, and `notice` gains `action?: "rerun-current"`.
  - Store state `engineVersion: string` (default `ENGINE_VERSION`) with action `setEngineVersion(v: string)`.
  - Exact notice copy:
    - Archived engine: `This link was made with engine ${v}. It replays on that engine, so the results match the original.`
    - Unavailable engine: `This link was made with engine ${v}, which this site no longer has. Re-run it with the current engine (${ENGINE_VERSION}); results may differ.`
    - Button label: `Re-run with the current engine`.

- [ ] **Step 0:** Re-read the A1 files as landed (P3b/P10 may have changed them), and name the store file in the report.
- [ ] **Step 1: Write the failing unit tests:**
  - `engine.test.ts`:
    - `engineAvailable rejects non-semver versions without a request`: for each of `"../x"`, `"0.1.0/../../evil"`, `"<img>"` and `"9".repeat(300)`, the result is false and a `vi.fn()` fetch has 0 calls.
    - `engineAvailable is true for the current version without a request`.
    - `engineAvailable probes archived versions`: a fetch returning `{ ok: true }` gives true; `{ ok: false }` gives false; a rejecting fetch gives false.
    - `getEngineClient caches one client per version`: stub `globalThis.Worker` with a class recording URLs. Two calls with `"0.0.9"` and one default call give URLs `["/engine/0.0.9/worker.js", "/engine/<ENGINE_VERSION>/worker.js"]`.
  - `load.test.ts`:
    - `a link from an archived engine replays on it`: `engineAvailable` resolves true, so `engineVersion === "0.0.9"`, `autoRun` is true, and the notice text is the archived copy.
    - `a link from an unavailable engine offers a re-run and does not auto-run`: false gives `autoRun === false`, `notice.action === "rerun-current"` and the unavailable copy, with `engineVersion` undefined.
    - `a link from the current engine has no notice`.
- [ ] **Step 2: Run** `… exec vitest run test/engine.test.ts test/load.test.ts`. Expected: FAIL (new names missing).
- [ ] **Step 3: Implement.**
  - The load code stores `engineVersion` (or `ENGINE_VERSION` when absent).
  - The run controller's `client` dep becomes `() => getEngineClient(store.getState().engineVersion)`.
  - `checkEngine` must also refuse when `info.engine_version !== store.getState().engineVersion`. It then sets the unavailable notice with the action, resets `engineVersion` to `ENGINE_VERSION`, and does not run.
  - The notice renders the button when `action` is set. Clicking it sets `engineVersion` to `ENGINE_VERSION`, clears the notice and starts a run.
  - The share dialog encodes the active `engineVersion`.
- [ ] **Step 4: Write the e2e** `engine-versions.spec.ts` (all browsers). It builds share fragments the way `share-dialog` does. Import `encodeShare` from `../lib/workspace/share` and encode `{ v: 1, engine_version, doc }`, using the naive preset doc that `e2e/helpers.ts` uses (Node 26 has `CompressionStream`). If `share.ts` cannot load under Playwright's Node loader, add `shareFragment(page, engineVersion)` to `e2e/helpers.ts`; it calls the same function through `page.evaluate` on the workspace page.
  - `test("a link from a missing engine offers a re-run")`:
    - `engine_version: "0.0.1"` shows the unavailable notice;
    - the results region shows no run;
    - clicking `Re-run with the current engine` completes a run (`runAndWait` semantics), and the notice disappears.
  - `test("an impostor engine folder is treated as unavailable")`:
    - `beforeAll` copies `out/engine/<ENGINE_VERSION>/` to `out/engine/9.9.9/`, and `afterAll` removes it;
    - a link with `9.9.9` ends with the unavailable notice (the worker reports `<ENGINE_VERSION>`, not 9.9.9) and no results from 9.9.9.
- [ ] **Step 5: Run** `… test`, `… build`, `… e2e engine-versions workspace share`. Expected: PASS. Then `… typecheck` and `… lint`.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 11: Vercel static deploy and production-only analytics

**Files:**
- Create: `apps/web/scripts/vercel-output.mjs`, `apps/web/test/vercel-output.test.ts`, `.github/workflows/deploy.yml`
- Modify: `apps/web/app/layout.tsx`, `apps/web/e2e/budget.spec.ts` (one test), `apps/web/package.json` (`pnpm add @vercel/analytics`; record its licence), `.gitignore` (`apps/web/.vercel/`)

**Interfaces:**
- Consumes: `apps/web/out` (built with Task 6's CSP), `scripts/engine-archive.mjs restore` (Task 2).
- Produces (exported from `vercel-output.mjs`):
  - `vercelConfig({ preview }: { preview: boolean }): { version: 3; routes: Route[] }`. The routes, in order:
    1. `{ src: "^/((?:[^/]+/)*[^/.]+)$", status: 308, headers: { Location: "/$1/" } }`
    2. `{ src: "^/(.*)$", headers: { "X-Content-Type-Options": "nosniff", "Referrer-Policy": "strict-origin-when-cross-origin", "Permissions-Policy": "camera=(), microphone=(), geolocation=(), payment=(), usb=()", "Strict-Transport-Security": "max-age=63072000" }, continue: true }`
    3. `{ src: "^/(?!embed/).*$", headers: { "Content-Security-Policy": "frame-ancestors 'none'", "X-Frame-Options": "DENY" }, continue: true }`
    4. `{ src: "^/(?:_next/static|engine)/.*$", headers: { "Cache-Control": "public, max-age=31536000, immutable" }, continue: true }`
    5. preview only: `{ src: "^/(.*)$", headers: { "X-Robots-Tag": "noindex" }, continue: true }`
    6. `{ handle: "filesystem" }`
    7. `{ src: "^/.*$", dest: "/404.html", status: 404 }`
  - `writeOutput({ outDir, destDir, preview }): void` replaces `destDir`, copies `outDir` to `destDir/static/`, and writes `destDir/config.json`.
  - CLI: `node scripts/vercel-output.mjs [--preview]`, from `out/` to `.vercel/output/`.
  - Analytics: `layout.tsx` renders `<Analytics />` from `@vercel/analytics/next` only when `process.env.NEXT_PUBLIC_FAILCRAFT_ANALYTICS === "1"`.

- [ ] **Step 1: Write the failing tests** (`test/vercel-output.test.ts`). A local helper `apply(config, path)` walks the routes in order: it compiles `src` as a `RegExp`, merges `headers` on a match, stops on a matching route that has a `status` and no `continue`, and returns `{ status, headers }`.
  - `"/docs" redirects to "/docs/" with 308` (also `/stories/x` → `/stories/x/`).
  - `files are not redirected`: `/og.png`, `/engine/0.1.0/worker.js` and `/sitemap.xml` give no 308.
  - `pages deny framing and /embed/ allows it`: `/` and `/docs/` have `X-Frame-Options: DENY` and `frame-ancestors 'none'`. `/embed/` has neither.
  - `engine and _next/static assets are immutable, pages are not`.
  - `preview adds X-Robots-Tag noindex, production does not`.
  - `no route sets COOP or COEP` (§8.4).
  - `writeOutput copies the export and writes config.json`: with a temp `outDir` holding `index.html` and `404.html`, `destDir/static/index.html` exists, and `JSON.parse(config.json).version === 3`.
  - `the default build ships no analytics` (in an e2e file, `e2e/budget.spec.ts` is fine, chromium only): no file under `out/` contains `_vercel/insights` or `@vercel/analytics`.
- [ ] **Step 2: Run** `… exec vitest run test/vercel-output.test.ts`. Expected: FAIL.
- [ ] **Step 3: Implement** the script and the analytics flag.
- [ ] **Step 4: Write `deploy.yml`** (never run here):
  - triggers: `push: branches: [main]` and `pull_request`;
  - `concurrency: deploy-${{ github.ref }}` with `cancel-in-progress: true`;
  - top-level `permissions: contents: read`;
  - one job; on `pull_request` it runs only when `github.event.pull_request.head.repo.full_name == github.repository` (no secrets for forks).
  - Steps, all SHA-pinned:
    1. Checkout with `persist-credentials: false`.
    2. The Rust, wasm-bindgen, pnpm and node setup copied from `ci.yml`.
    3. `pnpm install --frozen-lockfile`.
    4. `make engine-assets`.
    5. `node scripts/engine-archive.mjs restore`.
    6. `pnpm --filter @failcraft/web build`, with env `NEXT_PUBLIC_FAILCRAFT_ANALYTICS: ${{ github.event_name == 'push' && '1' || '' }}`.
    7. `node scripts/vercel-output.mjs` (with `--preview` on pull requests), with `working-directory: apps/web`.
    8. `npx vercel@<exact pinned version> deploy --prebuilt --token "$VERCEL_TOKEN"` (adding `--prod` on push), with env `VERCEL_TOKEN`, `VERCEL_ORG_ID` and `VERCEL_PROJECT_ID` from secrets.
    9. Append the deployment URL to `$GITHUB_STEP_SUMMARY`.
- [ ] **Step 5: Run:**
  - `… test`, `… build` and `… e2e budget csp`. Expected: PASS.
  - `cd apps/web && PATH=/opt/homebrew/bin:$PATH node scripts/vercel-output.mjs --preview && ls .vercel/output/static/index.html .vercel/output/config.json`. Expected: both files listed.
  - `go run github.com/rhysd/actionlint/cmd/actionlint@<pinned> .github/workflows/deploy.yml`. Expected: no output, exit 0.
  - Never run `vercel`.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 12: Release pipeline (GoReleaser, Homebrew cask, cosign, GHCR, release-please) and supply chain

**Files:**
- Create: `.goreleaser.yaml`, `release-please-config.json`, `.release-please-manifest.json` (`{ ".": "0.0.0" }`), `version.txt` (`0.0.0`), `.github/workflows/release.yml`, `.github/workflows/codeql.yml`, `renovate.json`, `scripts/release.test.mjs`
- Modify:
  - `.github/workflows/ci.yml`: SHA-pin every `uses:` and keep the version as a comment. No other change.
  - `Makefile`: add `release-check` and `release-snapshot`, plus `GORELEASER_VERSION ?= v2.20.3` and `ACTIONLINT_VERSION ?= <pinned>`.
  - `.gitignore`: add `/dist/` and `/dist-engine/`.

**Interfaces:**
- Consumes:
  - `install.sh` names (Task 1);
  - `node scripts/engine-archive.mjs pack` (Task 2);
  - the `images.servicesRef` ldflag (Task 3);
  - `testdata/goldens/released/<v>/` (Task 4);
  - every workflow from Tasks 5 and 11.
- Produces:
  - `.goreleaser.yaml` (`version: 2`, `project_name: failcraft`):
    - `before.hooks`:
      - `sh -c 'test -f cli/internal/assets/dist/engine.wasm && test -d cli/internal/assets/dist/web || { echo "run make cli-assets first"; exit 1; }'`
      - `sh -c '[ "{{ .IsSnapshot }}" = "true" ] || [ -n "$FAILCRAFT_SERVICES_REF" ] || { echo "FAILCRAFT_SERVICES_REF is required for a release"; exit 1; }'`
    - `builds`: id `failcraft`, `dir: cli`, `main: ./cmd/failcraft`, `binary: failcraft`, env `CGO_ENABLED=0`, goos darwin/linux/windows, goarch amd64/arm64, `flags: [-trimpath]`, `mod_timestamp: "{{ .CommitTimestamp }}"`, ldflags `-s -w -X main.version={{ .Version }} -X github.com/chinmay29hub/failcraft/cli/internal/images.servicesRef={{ envOrDefault "FAILCRAFT_SERVICES_REF" "" }}`.
    - `archives`: `name_template: "{{ .ProjectName }}_{{ .Os }}_{{ .Arch }}"`, `formats: [tar.gz]`, override windows `formats: [zip]`, `files: [LICENSE, README.md]`.
    - `checksum`: `name_template: checksums.txt`.
    - `signs`: exactly the cosign `sign-blob --bundle=${signature}` block from the GoReleaser docs (`artifacts: checksum`, signature `${artifact}.sigstore.json`).
    - `release`: `mode: keep-existing`, `extra_files: [{glob: ./install.sh}, {glob: ./dist-engine/*}]`.
    - `changelog`: `disable: true`.
    - `homebrew_casks`:
      - `name: failcraft`;
      - repository owner `{{ envOrDefault "GITHUB_REPOSITORY_OWNER" "failcraft" }}`, name `homebrew-tap`, token `{{ envOrDefault "HOMEBREW_TAP_TOKEN" "" }}`;
      - `homepage: https://failcraft.vercel.app`, `license: Apache-2.0`, a one-line description from the README;
      - `hooks.post.install_steps` running `/usr/bin/xattr -dr com.apple.quarantine {{ .StagedPath }}/failcraft` inside `on_macos`.
    - `snapshot.version_template: "{{ incpatch .Version }}-snapshot"`.
  - `release-please-config.json`: `packages["."] = { "release-type": "simple", "package-name": "failcraft", "changelog-path": "CHANGELOG.md", "include-component-in-tag": false, "bump-minor-pre-major": true }`.
  - `release.yml`:
    - trigger: `push: branches: [main]`; top-level `permissions: {}`.
    - Job `release-please` (contents write, pull-requests write) runs `googleapis/release-please-action`, with outputs `release_created` and `tag_name`.
    - Job `services-image` (`needs` release-please, `if` release_created; contents read, packages write, id-token write):
      1. Checkout at the tag.
      2. setup-qemu and setup-buildx.
      3. login-action to `ghcr.io` with `GITHUB_TOKEN`.
      4. A step that lowercases the owner into `$GITHUB_ENV`.
      5. build-push-action with `context: services`, `platforms: linux/amd64,linux/arm64`, `push: true`, tag `ghcr.io/<owner>/failcraft-services:<tag>`, labels `org.opencontainers.image.source=${{ github.server_url }}/${{ github.repository }}` and `org.opencontainers.image.licenses=Apache-2.0`.
      6. cosign-installer, then `cosign sign --yes ghcr.io/<owner>/failcraft-services@<digest>`.
      - Output `ref = ghcr.io/<owner>/failcraft-services@<digest>`.
    - Job `goreleaser` (`needs` both; contents write, id-token write):
      1. Checkout at the tag with `fetch-depth: 0`.
      2. Step `engine version is frozen`: `test -d "testdata/goldens/released/$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)"`.
      3. Rust targets (`wasm32-unknown-unknown`, `wasm32-wasip1`), wasm-bindgen, pnpm/node and setup-go.
      4. `make cli-assets`.
      5. `node scripts/engine-archive.mjs pack dist-engine --base "https://github.com/${GITHUB_REPOSITORY}/releases/download/${TAG}/"`, with `TAG` passed via `env`.
      6. cosign-installer.
      7. `goreleaser/goreleaser-action` (`version: v2.20.3`, `args: release --clean`), with env `GITHUB_TOKEN`, `HOMEBREW_TAP_TOKEN` and `FAILCRAFT_SERVICES_REF: ${{ needs.services-image.outputs.ref }}`.
  - `codeql.yml`: `push` to main, `pull_request` and a weekly schedule. Matrix languages: `go` (autobuild), `javascript-typescript` and `actions` (build-mode none), plus `rust` (build-mode none) if the pinned CodeQL action supports it (check its docs; otherwise drop it and note). Permissions `security-events: write` and `contents: read` on the job only.
  - `renovate.json`: `extends: ["config:recommended", "helpers:pinGitHubActionDigests", ":semanticCommits"]`, plus a `packageRules` entry `{ "matchManagers": ["dockerfile"], "pinDigests": true }`. Note in the report that `cli/internal/images/images.json` stays updated by the repo's own pin tool.
  - Make targets:
    - `release-check`: `scripts-test`, then actionlint on `.github/workflows/*.yml`, then `goreleaser check`.
    - `release-snapshot`: `cli-assets`, then `node scripts/engine-archive.mjs pack dist-engine --base https://example.invalid/`, then `goreleaser release --snapshot --clean --skip=publish,sign`.

- [ ] **Step 1: Write the failing tests** in `scripts/release.test.mjs` (stdlib only; read files as text and check with regexes):
  - `every workflow action is pinned to a full commit SHA`: every `uses:` line in `.github/workflows/*.yml`, except `./…`, matches `/@[0-9a-f]{40}(\s+#.*)?$/`. The failure lists file:line.
  - `no workflow uses pull_request_target`.
  - `top-level permissions are read-only or empty`: each workflow has a column-0 `permissions:` followed by `contents: read` or `{}`.
  - `only the release jobs can mint OIDC tokens`: `id-token: write` occurs exactly 2 times in `release.yml` and 0 times elsewhere.
  - `no workflow interpolates event text into run scripts`: no line of a `run:` block contains `${{ github.event.`.
  - `goreleaser archive names match install.sh`: `.goreleaser.yaml` contains `name_template: "{{ .ProjectName }}_{{ .Os }}_{{ .Arch }}"`, and `install.sh` contains `failcraft_${os}_${arch}.tar.gz` (match whatever variable names Task 1 used, as long as the shape is the same).
  - `the cosign identity matches the release workflow file`: `install.sh` names `release\.yml`, and `.github/workflows/release.yml` exists.
  - `releases refuse unfrozen engines and missing services refs`: `release.yml` contains `testdata/goldens/released/`, and `.goreleaser.yaml` contains `FAILCRAFT_SERVICES_REF is required for a release`.
- [ ] **Step 2: Run** `PATH=/opt/homebrew/bin:$PATH node --test scripts/release.test.mjs`. Expected: FAIL (files missing; `ci.yml` unpinned).
- [ ] **Step 3: Implement** the files above. Resolve each action's SHA from its release tag on GitHub (read-only web lookup), and write the version as a comment.
- [ ] **Step 4: Run** `PATH=/opt/homebrew/bin:$PATH make release-check`. Expected: the script tests pass, actionlint prints nothing, and `goreleaser check` reports the config valid. A deprecation warning is a failure: fix it.
- [ ] **Step 5: Run** `PATH=/opt/homebrew/bin:$PATH make release-snapshot`. Expected:
  - `dist/` holds `failcraft_{darwin,linux}_{amd64,arm64}.tar.gz`, `failcraft_windows_{amd64,arm64}.zip`, `checksums.txt` and `homebrew/Casks/failcraft.rb`;
  - no `.sigstore.json` (signing skipped);
  - nothing is published.
  - Then run the host binary from `dist/`:
    - `--version` prints `failcraft version <x.y.z>-snapshot`;
    - `FAILCRAFT_HOME=$(mktemp -d) <bin> list` prints `01-naive-rmw`, which proves the assets are embedded.
  - Paste the `ls dist` output and both command outputs.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

### Task 13: Docs polish and project files

**Files:**
- Create: `CODE_OF_CONDUCT.md`, `SECURITY.md`, `.github/ISSUE_TEMPLATE/{bug.yml,feature.yml,story.yml,config.yml}`, `.github/pull_request_template.md`, `apps/web/content/docs/add-a-simulation.mdx`, `apps/web/components/release-note.tsx`, `apps/web/test/release.test.ts`
- Modify: `README.md`, `CONTRIBUTING.md`, `apps/web/content/docs/run-locally.mdx`, `apps/web/content/docs/meta.json`, `apps/web/lib/site.ts`, `apps/web/next.config.mjs`, the docs layout or MDX components map (register `ReleaseNote`), `apps/web/e2e/docs.spec.ts`

**Interfaces:**
- Consumes: `version.txt` (Task 12), `ENGINE_VERSION`, `REPO_URL`, the actual `failcraft --help` output (A7), and the Task 1/2/4/11/12 names.
- Produces:
  - `next.config.mjs` sets `env.FAILCRAFT_RELEASE` from `readFileSync(<root>/version.txt).trim()`.
  - `lib/site.ts`:
    - `export const RELEASE_VERSION = process.env.FAILCRAFT_RELEASE ?? "0.0.0"`;
    - `export function releaseLabel(v: string): string` returns `"unreleased"` for `0.0.0`, else `` `v${v}` ``;
    - `export const isReleased = (v: string): boolean => v !== "0.0.0"`.
  - `<ReleaseNote />`, used in MDX:
    - when unreleased, it renders a callout titled `Not released yet` with the body `The failcraft CLI has no release yet. Build it from source with make cli.`;
    - when released, it renders `Latest release: v<x>` linking to `${REPO_URL}/releases/tag/v<x>`.
  - Docs footer line on every `/docs/…` page: `Docs for Failcraft <releaseLabel> · engine <ENGINE_VERSION>`. When released, it links to `${REPO_URL}/tree/v<x>/apps/web/content/docs`.

- [ ] **Step 1: Write the failing tests:**
  - `test/release.test.ts`: `releaseLabel("0.0.0") === "unreleased"`, `releaseLabel("1.2.3") === "v1.2.3"`, `isReleased("0.0.0") === false`.
  - `docs.spec.ts`:
    - `test("run-locally states the release status")`: `/docs/run-locally/` shows `Not released yet` (`version.txt` is `0.0.0`) and a heading `Install`.
    - `test("docs pages state the release they describe")`: `/docs/concepts/` contains `Docs for Failcraft unreleased · engine ${ENGINE_VERSION}`.
    - `test("add-a-simulation is in the docs nav")`: the sidebar has a link `Add a simulation` to `/docs/add-a-simulation/`.
  - `scripts/release.test.mjs` gains `test("every repo URL literal matches lib/site.ts")`. Every `https://github.com/<x>/failcraft` in `README.md`, `CONTRIBUTING.md`, `SECURITY.md`, `install.sh` (its `FAILCRAFT_REPO` default) and `apps/web/content/docs/*.mdx` equals the `REPO_URL` parsed from `apps/web/lib/site.ts`. Go files are excluded (module path; see Owner decisions).
- [ ] **Step 2: Run** `… exec vitest run test/release.test.ts` and `node --test scripts/release.test.mjs`. Expected: FAIL.
- [ ] **Step 3: Write the content.**
  - **`run-locally.mdx`:**
    - Sections in order: `<ReleaseNote />`; `## Install` (Homebrew `brew install --cask <owner>/tap/failcraft`; the install script `curl -fsSL ${REPO_URL}/releases/latest/download/install.sh | sh`; manual download with the `cosign verify-blob` and `sha256sum --check --ignore-missing checksums.txt` commands; Windows through WSL2 or the zip; from source, `make cli`, per L8); `## Quick start` (only commands `failcraft --help` lists); the existing `## Targets` and `## Safety`; `## Run the site from source`.
    - Replace "uses an existing local cluster" with "creates and uses its own kind cluster, and never touches any other cluster" (P8 K3).
    - Remove the "In development" callout and the "Command names may change" line only when `failcraft --help` shows the commands this page lists.
  - **`add-a-simulation.mdx`:** the steps as landed:
    1. schema types in `schema/`, then `make schema`;
    2. the model crate under `sims/<name>/model`;
    3. a registry row in `engine/registry`;
    4. goldens via `make goldens`;
    5. a UI package under `sims/<name>/ui`;
    6. content folders with their READMEs;
    7. docs.
    - It links to CONTRIBUTING for details. Add `add-a-simulation` to `meta.json` after `run-locally`.
  - **README:** one-paragraph pitch (spec §1), the live site URL, an Install section (same three methods), a quick start, "Run the site from source", a pointer to CONTRIBUTING, Apache-2.0, and the not-affiliated sentence.
  - **CONTRIBUTING:** re-read it first.
    - Prerequisites: Docker is now needed for real mode.
    - Commands table rows: `perf`, `lighthouse`, `scripts-test`, `release-check`, `release-snapshot`, `services-image-multiarch`, `freeze-goldens` (owner only).
    - "Goldens and the engine version": add the frozen rule (L4). After `make freeze-goldens` for a version, any change to its golden hashes fails CI until the engine version is bumped. Before the first release the P2a-34 exception applied.
    - New "Releasing" section: the release-please PR, `make freeze-goldens` before merging it, what `release.yml` does, the post-release `engine-archive.json` entry, and secrets by name.
    - New "Add a smart box" section (spec §11): schema variant, model, capability-matrix row, box doc under `sims/flashsale/content/boxes/` per its README, goldens.
    - Repo map rows for every new file in this plan.
  - **`CODE_OF_CONDUCT.md`:** Contributor Covenant 2.1, verbatim from contributor-covenant.org. The enforcement contact is `${REPO_URL}/security/advisories/new` until the owner names an email (owner decision).
  - **`SECURITY.md`:**
    - supported versions: the latest release;
    - reporting through GitHub private vulnerability reporting;
    - scope: CLI local API, targets guard, release integrity;
    - how to verify a release (the cosign command with `--certificate-identity-regexp` for `release.yml`).
  - **Issue templates** (GitHub issue forms):
    - bug: version, OS, steps, expected/actual;
    - feature;
    - story: incident name, primary sources (required), what the preset should show, plus a checkbox "facts only, no logos";
    - `config.yml`: `blank_issues_enabled: false`, plus a security contact link.
  - **PR template:** a checklist with `make ci` passing, "goldens unchanged, or engine version bumped with a reason", "content follows the READMEs", and "no new non-OSI dependency".
- [ ] **Step 4: Run** `… test`, `… build`, `… e2e docs crawl seo a11y`, `PATH=/opt/homebrew/bin:$PATH make scripts-test` and `… lint`. Expected: PASS. The crawl and the sitemap pick up `/docs/add-a-simulation/` automatically.
- [ ] **Step 5: Final verification** (this task's report is the phase report):
  - Run `PATH=/opt/homebrew/bin:$PATH make ci`, `make release-check`, `make perf` and `make lighthouse`.
  - Expected: all exit 0. Paste the summaries.
  - List the Owner decisions section verbatim at the end of the report.
- [ ] **Step 6:** Do not stage or commit (the owner commits manually). List the changed files with `git status --short --untracked-files=all` in the report.

---

## Owner verification (not an agent task)

- On the first push: `ci.yml`, `codeql.yml` and `perf.yml` (via `workflow_dispatch`) run green.
- A PR from a branch of the main repo produces a Vercel preview whose responses carry `X-Robots-Tag: noindex`. On it, `/embed/` loads inside an `<iframe>` on another origin, and `/` does not.
- The first real release:
  1. Merge the release-please PR, after `make freeze-goldens` has been committed.
  2. Check that the GHCR image is signed: `cosign verify ghcr.io/<owner>/failcraft-services@<digest> --certificate-identity-regexp '^https://github.com/<owner>/<repo>/\.github/workflows/release\.yml@refs/tags/v' --certificate-oidc-issuer https://token.actions.githubusercontent.com`.
  3. On a clean Mac, run `brew install --cask <owner>/tap/failcraft`, then `failcraft doctor`.
  4. Check that `curl -fsSL …/install.sh | sh` works on Linux.
  5. Paste `dist-engine/engine-entry.json` into `engine-archive.json`.

## Self-review

- **Spec coverage:**
  - §8.4 budgets: Tasks 5 and 7 (flow ≤ 2 s stays P5's test, wrapped by Task 5's slack; canvas 60 fps stays P3b's).
  - §8.4 versioned engine builds and "re-run with the current engine": Tasks 2, 4 and 10, plus the deploy restore in Task 11.
  - §8.6 static export, analytics, accessibility: Tasks 6, 8 and 11.
  - §8.7 distribution (GoReleaser, Homebrew tap, install script, `go install` per L8): Tasks 1, 12 and 13.
  - §9 accessibility checks, visual regression, performance budgets: Tasks 5, 7 and 8.
  - §10 images by digest, Renovate, CodeQL, signed releases, strict CSP, embeds sandbox-friendly: Tasks 3, 6, 11 and 12.
  - §11 Vercel previews, release-please, GoReleaser + Homebrew, docs versioned with releases (L9), code of conduct, issue templates, how to add a simulation or box: Tasks 11, 12 and 13.
  - Ledger carry-overs: R7 (Task 11), R12/P4-2 (the repo-URL test, Task 13), the P2a residual on the golden policy (Task 4, L4), and P4's deferred CSP, analytics, visual and versioned-docs items (Tasks 6, 8, 11 and 13).
  - R11 is moot (R13 moved to Node 26).
- **Not in P11:** the Java runtime (§12, "later"), notarization, SBOMs and JSON-LD (L12).
- **Types:** these names are used identically wherever they appear: `ENGINE_VERSION_PATTERN` (Tasks 2 and 10 share the regex), `Entry`/`validateManifest`/`restore`/`pack`, `servicesRef`/`ServicesImage`, `frozen_violations`, `budget()`/`FAILCRAFT_PERF_SLACK`, `CSP_BASE`/`cspFor`/`injectCsp`, `exportedPages`/`ENGINE_BUDGET`, `sitemapPaths` (Tasks 8 and 9), `engineAvailable`/`getEngineClient(version)`/`engineVersion`/`action: "rerun-current"`, `vercelConfig`/`writeOutput`, and `RELEASE_VERSION`/`releaseLabel`/`isReleased`.
- **Proportion:** most of the plan is decisions, exact values and test assertions. Code blocks are limited to exact config values and the CSP base policy, which the spec does not determine.
