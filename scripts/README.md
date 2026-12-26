# scripts/ - repo-level Node scripts

Plain Node ESM, no dependencies, tested with the built-in runner.

| File                      | What                                                                                                                                                                                                                                                                                                             |
| ------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `engine-archive.mjs`      | `pack <outDir> --base <url>` turns the current engine assets (`worker.js`, `failcraft_engine_wasm_bg.wasm`) into release assets plus a manifest; `restore` downloads archived engines listed in `engine-archive.json` into `apps/web/public/engine/<version>/` so old versioned URLs keep working after a deploy |
| `engine-archive.test.mjs` | Tests for manifest validation, pack and restore (https or loopback URLs only, sha256 checked)                                                                                                                                                                                                                    |
| `install.test.mjs`        | Tests for `install.sh` at the repo root (the CLI installer)                                                                                                                                                                                                                                                      |

## Run

```sh
make scripts-test                 # node --test scripts/*.test.mjs (part of make ci)
node scripts/engine-archive.mjs restore     # used by .github/workflows/deploy.yml after make engine-assets
```

## Gotchas

- `engine-archive.json` (repo root) is `{ "engines": [] }` until a release archives an engine; the policy is that one engine version must never produce two results, so old versions stay reachable.
- Downloads are verified by sha256; non-https, non-loopback URLs are rejected.
- Site-specific scripts (Lighthouse, Vercel output) live in `apps/web/scripts/`, not here.
