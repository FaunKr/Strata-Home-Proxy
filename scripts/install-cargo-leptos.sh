#!/usr/bin/env bash
# Installs the cargo-leptos release the Dockerfile pins, checked against its
# sha256, into ~/.cargo/bin, unless that version is there. The version
# lives in the Dockerfile only. Used by the session start and the CI job ui.
# Linux x86_64 takes the release the Dockerfile pins. macOS takes the same
# version's darwin builds; their checksums are the release's own .sha256
# sidecars and live here, as the Dockerfile pins only the Linux asset: when
# the version in the Dockerfile moves, the sums below move with it (a stale
# sum fails the check loudly). Any other platform stops with a message.
set -euo pipefail
cd "$(dirname "$0")/.."

url=$(sed -n 's|.*\(https://github.com/leptos-rs/cargo-leptos/[^ ]*\.tar\.gz\).*|\1|p' Dockerfile)
version=$(sed -n 's|.*/download/v\([^/]*\)/.*|\1|p' <<<"$url")
if [[ $(cargo leptos --version 2>/dev/null) == "cargo-leptos $version" ]]; then
  exit 0
fi
platform=$(uname -s)-$(uname -m)
case $platform in
  Linux-x86_64)
    sum=$(grep -B1 "$url" Dockerfile | sed -n 's/.*--checksum=sha256:\([0-9a-f]*\).*/\1/p')
    ;;
  Darwin-arm64|Darwin-aarch64)
    url="https://github.com/leptos-rs/cargo-leptos/releases/download/v$version/cargo-leptos-aarch64-apple-darwin.tar.gz"
    sum=0d2eb14f1bfe0a8d9a45ae64b4e00a73a1aafe8e123b635981a4acf7c7cc7ab1
    ;;
  Darwin-x86_64)
    url="https://github.com/leptos-rs/cargo-leptos/releases/download/v$version/cargo-leptos-x86_64-apple-darwin.tar.gz"
    sum=179e0ad0bc2a1628a552330243155136a3c97e0c7eac03ade51b8f24c1c152b3
    ;;
  *)
    echo "no cargo-leptos build for $platform" >&2
    exit 1
    ;;
esac
tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
curl -fsSL -o "$tmp" "$url"
# macOS's base system has shasum, not GNU's sha256sum, and the sha256sum
# shims some Macs carry reject -c as well: there the check runs with shasum.
if [[ $platform == Darwin-* ]]; then
  echo "$sum  $tmp" | shasum -a 256 -c --quiet
else
  echo "$sum  $tmp" | sha256sum -c --quiet
fi
mkdir -p "$HOME/.cargo/bin"
tar xzf "$tmp" -C "$HOME/.cargo/bin" --strip-components=1
