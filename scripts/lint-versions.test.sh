#!/usr/bin/env bash
# Tests scripts/lint-versions.sh: the code-bench image installs its linters at
# the versions tools/code-bench/lint-versions pins, and reads each one from
# there instead of writing a version of its own.
set -euo pipefail
cd "$(dirname "$0")/.."

failures=0
fail() {
  echo "lint-versions: $1" >&2
  failures=$((failures + 1))
}
dockerfile=tools/code-bench/Dockerfile
for tool in ruff eslint eslint-js typescript; do
  version=$(scripts/lint-versions.sh "$tool")
  [[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "$tool has no version: '$version'"
  grep -qx "$tool=$version" tools/code-bench/lint-versions || fail "$tool is not in lint-versions"
  # The image reads each pin from the file.
  grep -q "s/^$tool=//p" "$dockerfile" || fail "the Dockerfile does not read $tool from lint-versions"
done
if scripts/lint-versions.sh no-such-tool 2>/dev/null; then
  fail "an unknown tool has a version"
fi
if grep -nE '(ruff|eslint|typescript)[@=][0-9]' "$dockerfile"; then
  fail "the Dockerfile writes a linter version of its own"
fi

((failures == 0))
