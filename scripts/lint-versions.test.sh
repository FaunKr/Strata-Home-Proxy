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
# The pip a pip repo task's venv is upgraded to: one pin, read by
# prepare_repo_task.py, so the image and a local run agree.
pip_version=$(sed -n '1p' tools/code-bench/pip-version)
[[ $pip_version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "pip has no version in pip-version: '$pip_version'"
grep -q 'pip-version' tools/code-bench/prepare_repo_task.py ||
  fail "prepare_repo_task.py does not read pip-version"
if grep -nE '^PIP_VERSION = "[0-9]' tools/code-bench/prepare_repo_task.py; then
  fail "prepare_repo_task.py writes a pip version of its own"
fi
grep -q 'COPY .*pip-version' "$dockerfile" ||
  fail "the Dockerfile does not copy pip-version where prepare_repo_task.py reads it"
# The new-repo tasks build with the image's own toolchains: the TypeScript
# one with the tsc the linters brought, the cron one with the zones tzdata
# names.
grep -q 'ln -s /opt/code-bench/node_modules/.bin/tsc /usr/local/bin/tsc' "$dockerfile" ||
  fail "the Dockerfile does not put tsc on PATH for the TypeScript task"
# Only the apt-get install instruction counts: a comment that names tzdata
# must not keep this green once the package line drops it.
tz_install=$(awk '/apt-get install/ {install = 1}
                  install {print}
                  install && !/\\$/ {install = 0}' "$dockerfile")
grep -qw tzdata <<<"$tz_install" ||
  fail "the Dockerfile does not carry the cron task's time zones"

((failures == 0))
