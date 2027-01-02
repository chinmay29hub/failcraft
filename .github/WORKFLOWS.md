# .github/ - CI, deployment and community files

> This file is `WORKFLOWS.md`, not `README.md`, on purpose: GitHub shows `.github/README.md` as the repository's front page instead of the root `README.md`.

## Workflows (`workflows/`)

| File                                  | Triggers                                                                   | What                                                                                                                                                               |
| ------------------------------------- | -------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `ci.yml` job `ci`                     | pull request (fast `check` job), push to `main` and manual (full `ci` job) | Rust 1.99.1 + wasm targets, wasm-bindgen-cli at the `Cargo.lock` version, pnpm, Node from `.nvmrc`, Playwright browsers, Go, golangci-lint v2.15.0, then `make ci` |
| `real-infra.yml` job `real-mode`      | manual only                                                                | `make cli-assets services-image go-integration nightly-real`: calibrates, runs the real suite, publishes the accuracy summary and history                          |
| `real-infra.yml` job `catalogue-real` | manual only                                                                | Runs the catalogue conformance cases and the distributed SQL swaps on real containers (includes the heavy Kafka, Vitess, TiDB, Yugabyte, CockroachDB designs)      |
| `release.yml`                         | publishing a GitHub release                                                | Builds and signs the services image and the CLI binaries, updates the Homebrew tap, attaches all to your release (never on push)                                   |
| `k8s.yml`                             | manual only                                                                | `make k8s-it` on a real kind cluster (owner-only live suite)                                                                                                       |

## Community files

| Path                                                                   | What                                                                                                                                                                                                                                                                                                                                                                        |
| ---------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `ISSUE_TEMPLATE/bug_report.yml`, `feature_request.yml`, `scenario.yml` | Issue forms. `config.yml` turns off blank issues and points security reports to a private advisory                                                                                                                                                                                                                                                                          |
| `PULL_REQUEST_TEMPLATE.md`                                             | Checklist for contributors (checks run, tests, engine and golden changes, docs)                                                                                                                                                                                                                                                                                             |
| `assets/`                                                              | Images the root `README.md` shows: `failing-run.gif` (a recording of the `/embed/` player on preset 01), `workspace-failing.png` and `logo.svg`. `social-preview.png` (1280×640) is the repository's social card: upload it under Settings, General, Social preview, because GitHub does not read it from the repo. Recapture them when the workspace UI changes noticeably |

`SECURITY.md`, `CODE_OF_CONDUCT.md` and `CHANGELOG.md` live in the repository root so GitHub links them from the Security, Community and Releases pages.

## Gotchas

- Permissions are read-only (`contents: read`); checkouts do not persist credentials.
- Keep the Rust version in step with `rust-toolchain.toml` and the Go version with `cli/go.mod`.
- On pull requests `ci.yml` runs the fast `check` job (fmt, clippy, `pnpm lint`, the content tests, `make scripts-test`) so contributors get feedback in minutes; the full `make ci` job runs on push to `main` and manual dispatch, because it takes ~36 min. Reproduce locally with `make ci` before opening a pull request.
