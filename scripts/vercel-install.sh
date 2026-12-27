#!/usr/bin/env bash
# Vercel Install Command (see apps/web/vercel.json). Vercel's build image has no Rust, and the site
# needs the engine wasm (`make engine-assets`), so install the pinned toolchain and wasm-bindgen first.
# Rust lives under .vercel/cache/, the one path Vercel restores between builds, so only the first
# build pays for the install.
set -euo pipefail

ROOT=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
export RUSTUP_HOME="$ROOT/.vercel/cache/rustup" CARGO_HOME="$ROOT/.vercel/cache/cargo"
export PATH="$CARGO_HOME/bin:$PATH"

RUST=$(sed -n 's/^channel = "\(.*\)"/\1/p' "$ROOT/rust-toolchain.toml")
# Must match the wasm-bindgen crate version in Cargo.lock exactly.
WB=$(awk '/^name = "wasm-bindgen"$/ {f=1; next} f && /^version = / {gsub(/"/,"",$3); print $3; exit}' "$ROOT/Cargo.lock")
[ -n "$RUST" ] && [ -n "$WB" ] || { echo "cannot read Rust or wasm-bindgen version" >&2; exit 1; }

if [ "$(rustc --version 2>/dev/null | cut -d' ' -f2)" != "$RUST" ]; then
  echo "installing Rust $RUST"
  curl --proto '=https' --tlsv1.2 -fsSL https://sh.rustup.rs | sh -s -- -y --no-modify-path --profile minimal \
    --default-toolchain "$RUST" --target wasm32-unknown-unknown
fi

if [ "$(wasm-bindgen --version 2>/dev/null | cut -d' ' -f2)" != "$WB" ]; then
  echo "installing wasm-bindgen-cli $WB"
  if [ "$(uname -m)" = x86_64 ]; then
    # Prebuilt release binary: seconds, where `cargo install` compiles for minutes.
    name="wasm-bindgen-$WB-x86_64-unknown-linux-musl"
    url="https://github.com/wasm-bindgen/wasm-bindgen/releases/download/$WB/$name.tar.gz"
    tmp=$(mktemp -d)
    trap 'rm -rf "$tmp"' EXIT
    curl -fsSL "$url" -o "$tmp/wb.tgz"
    curl -fsSL "$url.sha256sum" -o "$tmp/wb.sha"
    # shortcut: the checksum comes from the same release page, so it catches corruption, not a hijacked release.
    [ "$(sha256sum "$tmp/wb.tgz" | cut -d' ' -f1)" = "$(cut -d' ' -f1 "$tmp/wb.sha")" ] || { echo "wasm-bindgen checksum mismatch" >&2; exit 1; }
    tar -xzf "$tmp/wb.tgz" -C "$tmp"
    install -D "$tmp/$name/wasm-bindgen" "$CARGO_HOME/bin/wasm-bindgen"
  else
    cargo install wasm-bindgen-cli --locked --version "$WB"
  fi
fi

cd "$ROOT"
# Vercel picks pnpm 9 or 10 from lockfileVersion 9.0; pnpm then switches to the packageManager pin (11.x) itself.
pnpm --version
pnpm install --frozen-lockfile
