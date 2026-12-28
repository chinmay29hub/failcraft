# scripts/ - repo-level Node scripts

Plain Node ESM, no dependencies, tested with the built-in runner.

| File                      | What                                                                                                                                                                                                                                                                                                             |
| ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `engine-archive.mjs`      | `pack <outDir> --base <url>` turns the current engine assets (`worker.js`, `failcraft_engine_wasm_bg.wasm`) into release assets plus a manifest; `restore` downloads archived engines listed in `engine-archive.json` into `apps/web/public/engine/<version>/` so old versioned URLs keep working after a deploy |
| `engine-archive.test.mjs` | Tests for manifest validation, pack and restore (https or loopback URLs only, sha256 checked)                                                                                                                                                                                                                    |
| `install.test.mjs`        | Tests for `install.sh` at the repo root (the CLI installer)                                                                                                                                                                                                                                                      |

Also here, not Node: `vercel-install.sh`, `vercel-build.sh` and `vercel-ignore.sh`, the Install, Build and Ignored Build Step commands that [`apps/web/vercel.json`](../apps/web/vercel.json) points Vercel at. They install the pinned Rust and `wasm-bindgen`, run `make engine-assets`, then build the site. `vercel-ignore.sh` skips the deployment when a push changes nothing that builds the site (CLI, services, docs and the like). See "Deploying on Vercel" in [GUIDE.md](../GUIDE.md).

## Run

```sh
make scripts-test                 # node --test scripts/*.test.mjs (part of make ci)
node scripts/engine-archive.mjs restore     # used by CI after make engine-assets
```

## Gotchas

- `engine-archive.json` (repo root) is `{ "engines": [] }` until a release archives an engine; the policy is that one engine version must never produce two results, so old versions stay reachable.
- Downloads are verified by sha256; non-https, non-loopback URLs are rejected.
- Site-specific scripts (Lighthouse, Vercel output) live in `apps/web/scripts/`, not here.
  | `release-check.mjs` | `check` (make release-check): goldens frozen for the engine version, versions consistent, git-tracked release files, no untracked files. `freeze` (make freeze-goldens, owner only) copies goldens to `testdata/goldens/released/<version>/` |
  | `release.test.mjs` | Tests that workflow actions are SHA-pinned, OIDC is limited to release.yml, archive names match `install.sh`, and the frozen-goldens logic |
