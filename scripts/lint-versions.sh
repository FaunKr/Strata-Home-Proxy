#!/usr/bin/env bash
# Prints the versions of the linters the code benchmark's runner runs on a
# task's change: all of them, `name=version` per line, or the one named.
# tools/code-bench/lint-versions holds them; the code-bench image and CI read
# the same file, so a version is written once.
set -euo pipefail
file="$(dirname "$0")/../tools/code-bench/lint-versions"
if [[ ! -f $file ]]; then
  echo "No $file" >&2
  exit 1
fi
if (($# == 0)); then
  sed -n '/^[a-z][a-z-]*=/p' "$file"
  exit 0
fi
version=$(sed -n "s/^$1=//p" "$file")
if [[ -z $version ]]; then
  echo "No version for $1 in $file" >&2
  exit 1
fi
echo "$version"
