# .github/ - CI and deployment

## Workflows (`workflows/`)

| File                          | Triggers                                | What                                                                                                                                                                                       |
| ----------------------------- | --------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `ci.yml` job `ci`             | push, pull_request, manual              | Rust 1.99.1 + wasm targets, wasm-bindgen-cli at the `Cargo.lock` version, pnpm, Node from `.nvmrc`, Playwright browsers, Go, golangci-lint v2.15.0, then `make ci`                         |
| `ci.yml` job `real-mode`      | schedule / manual only                  | `make cli-assets services-image go-integration nightly-real`: calibrates, runs the real suite, publishes the accuracy summary and history                                                  |
| `ci.yml` job `catalogue-real` | schedule / manual only                  | Runs `TestCatalogueConformanceOnRealInfra` via `make e2e-real` when that test exists; today it only prints a notice because it is not written yet                                          |
| `deploy.yml`                  | push to `main`, same-repo pull requests | Builds engine assets, restores archived engines, builds the static site, packages a Vercel prebuilt output and deploys (preview for PRs). Needs `VERCEL_*` secrets; analytics only on push |
| `k8s.yml`                     | manual only                             | `make k8s-it` on a real kind cluster (owner-only live suite)                                                                                                                               |

The nightly `schedule:` cron entries are commented out in all workflows, so the real-mode, catalogue and k8s jobs currently run on manual dispatch only.

## Gotchas

- Permissions are read-only (`contents: read`); checkouts do not persist credentials.
- Keep the Rust version in step with `rust-toolchain.toml` and the Go version with `cli/go.mod`.
- Everything `ci.yml` runs on every push is `make ci`; reproduce locally with the same target.
