#!/usr/bin/env bash
# Vercel "Ignored Build Step": exit 0 skips the build, exit 1 builds.
# Only the website, the wasm engine and what builds them can change the deployed site.
set -u
base="${VERCEL_GIT_PREVIOUS_SHA:-HEAD^}"
# Vercel clones shallowly. An unreachable base cannot be compared, so build.
git cat-file -e "$base^{commit}" 2>/dev/null || exit 1
cd "$(git rev-parse --show-toplevel)" || exit 1
if git diff --quiet "$base" HEAD -- \
  apps/web packages sims engine schema \
  Cargo.toml Cargo.lock rust-toolchain.toml Makefile \
  package.json pnpm-lock.yaml pnpm-workspace.yaml \
  scripts/vercel-install.sh scripts/vercel-build.sh scripts/vercel-ignore.sh; then
  echo "No website or engine changes since $base: skipping build."
  exit 0
fi
exit 1
