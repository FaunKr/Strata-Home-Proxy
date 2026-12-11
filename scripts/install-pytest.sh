#!/usr/bin/env bash
# Installs the pytest that the code benchmark's new-repo hidden tests run, at
# one version for CI, cloud sessions and local runs. The runner finds it with
# its own interpreter and hands its path to the isolated test process.
set -euo pipefail
version=$("$(dirname "$0")/pytest-version.sh")
# As root for everyone (CI's code-bench tests as root run with `python3 -I`,
# which leaves out user site-packages), otherwise for the user.
scope=(--user)
[[ $EUID == 0 ]] && scope=()
if ! python3 -m pip install --quiet --disable-pip-version-check "${scope[@]}" "pytest==$version" 2>/dev/null; then
  # Debian and Homebrew pythons mark their packages as managed (PEP 668).
  python3 -m pip install --quiet --disable-pip-version-check "${scope[@]}" --break-system-packages "pytest==$version"
fi
python3 -c "import pytest, sys; sys.exit(pytest.__version__ != '$version')"
echo "pytest $version installed"
