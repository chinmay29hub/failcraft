#!/usr/bin/env bash
# Vercel Build Command (see apps/web/vercel.json): build the engine wasm, then the static site.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
export RUSTUP_HOME="$ROOT/.vercel/cache/rustup" CARGO_HOME="$ROOT/.vercel/cache/cargo"
export PATH="$CARGO_HOME/bin:$PATH"
# Overrides rust-toolchain.toml so rustup does not also fetch clippy, rustfmt and wasip1.
export RUSTUP_TOOLCHAIN=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$ROOT/rust-toolchain.toml")

cd "$ROOT"
# `make wasm` reads target/ by path, so point it at the cached dir instead of setting CARGO_TARGET_DIR.
mkdir -p .vercel/cache/target
[ -e target ] || ln -s .vercel/cache/target target
make engine-assets
# Old engines listed in engine-archive.json, so runs saved on an earlier engine version still open.
node scripts/engine-archive.mjs restore
pnpm --filter @failcraft/web build

# Vercel keeps at most 5 GB of build cache (all plans) and keeps nothing if a build fails, so stop it growing:
# past 3 GB, drop the compiled output and unpacked crate sources. The next build rebuilds them from the lockfile.
used=$(du -sm .vercel/cache | cut -f1)
echo "build cache: ${used} MB"
if [ "$used" -gt 3072 ]; then
  echo "trimming build cache"
  rm -rf .vercel/cache/target/* .vercel/cache/cargo/registry/src
fi
