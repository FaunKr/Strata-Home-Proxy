#!/usr/bin/env bash
# Prints the pytest version the code benchmark's new-repo hidden tests run.
# scripts/install-pytest.sh and the code-bench image's Dockerfile read the
# same file, so CI, cloud sessions, local runs and the image agree.
set -euo pipefail
version=$(sed -n '1p' "$(dirname "$0")/../tools/code-bench/pytest-version")
if [[ -z $version ]]; then
  echo "No version in tools/code-bench/pytest-version" >&2
  exit 1
fi
echo "$version"
