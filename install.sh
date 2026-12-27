#!/bin/sh
# Failcraft installer. Config (env only): FAILCRAFT_VERSION, FAILCRAFT_INSTALL_DIR,
# FAILCRAFT_REPO, FAILCRAFT_DOWNLOAD_BASE. See README for usage.
set -eu

VERSION=${FAILCRAFT_VERSION:-latest}
DIR=${FAILCRAFT_INSTALL_DIR:-$HOME/.local/bin}
REPO=${FAILCRAFT_REPO:-chinmay29hub/failcraft}
BASE=${FAILCRAFT_DOWNLOAD_BASE:-https://github.com/$REPO/releases}
BASE=${BASE%/}

fail() {
  echo "install.sh: $*" >&2
  exit 1
}

if [ "$VERSION" != latest ] &&
  ! printf '%s\n' "$VERSION" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.-]+)?$'; then
  fail "FAILCRAFT_VERSION must be 'latest' or look like v1.2.3 (got: $VERSION)"
fi

case "$BASE" in
  *@*) fail "FAILCRAFT_DOWNLOAD_BASE must not contain '@' (userinfo can hide the real host)" ;;
  https://*) CURL_SEC="--proto =https --tlsv1.2" ;;
  http://127.0.0.1 | http://127.0.0.1[:/]* | http://localhost | http://localhost[:/]* | \
    "http://[::1]" | "http://[::1]"[:/]*) CURL_SEC="" ;;
  *) fail "FAILCRAFT_DOWNLOAD_BASE must be https (plain http is allowed only for loopback)" ;;
esac

OS=$(uname -s)
case "$OS" in
  Darwin) OS=darwin ;;
  Linux) OS=linux ;;
  *) fail "unsupported OS: $OS. On Windows, use WSL2 or download the zip from the releases page." ;;
esac

CPU=$(uname -m)
case "$CPU" in
  x86_64 | amd64) CPU=amd64 ;;
  arm64 | aarch64) CPU=arm64 ;;
  *) fail "unsupported CPU: $CPU (supported: amd64, arm64)" ;;
esac

if [ "$VERSION" = latest ]; then
  URL="$BASE/latest/download"
else
  URL="$BASE/download/$VERSION"
fi

ARCHIVE="failcraft_${OS}_${CPU}.tar.gz"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT

fetch() {
  # CURL_SEC is deliberately unquoted: it holds separate flags.
  # shellcheck disable=SC2086
  curl -fsSL $CURL_SEC -o "$WORK/$1" "$URL/$1" || fail "download failed: $URL/$1"
}

fetch "$ARCHIVE"
fetch checksums.txt
fetch checksums.txt.sigstore.json

if command -v cosign >/dev/null 2>&1; then
  cosign verify-blob \
    --bundle "$WORK/checksums.txt.sigstore.json" \
    --certificate-identity-regexp "^https://github.com/${REPO}/\\.github/workflows/release\\.yml@refs/tags/v" \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com \
    "$WORK/checksums.txt" || fail "cosign could not verify checksums.txt"
else
  echo "cosign not found; verified the SHA-256 checksum only."
fi

WANT=$(awk -v f="$ARCHIVE" '$2 == f { print $1 }' "$WORK/checksums.txt")
[ -n "$WANT" ] || fail "no checksum for $ARCHIVE in checksums.txt"

if command -v sha256sum >/dev/null 2>&1; then
  GOT=$(sha256sum "$WORK/$ARCHIVE" | awk '{ print $1 }')
else
  GOT=$(shasum -a 256 "$WORK/$ARCHIVE" | awk '{ print $1 }')
fi
[ "$GOT" = "$WANT" ] || fail "checksum mismatch for $ARCHIVE (expected $WANT, got $GOT)"

tar -xzf "$WORK/$ARCHIVE" -C "$WORK" failcraft || fail "could not extract failcraft from $ARCHIVE"
mkdir -p "$DIR"
install -m 0755 "$WORK/failcraft" "$DIR/failcraft" 2>/dev/null ||
  { cp "$WORK/failcraft" "$DIR/failcraft" && chmod 755 "$DIR/failcraft"; } ||
  fail "could not write $DIR/failcraft"

echo "Installed failcraft to $DIR/failcraft"
case ":$PATH:" in
  *":$DIR:"*) ;;
  *) echo "Add $DIR to your PATH." ;;
esac
