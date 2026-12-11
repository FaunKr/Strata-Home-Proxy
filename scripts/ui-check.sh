#!/usr/bin/env bash
# Checks the web UI in a real browser: builds it with cargo-leptos, starts the
# proxy with an empty DATA_DIR, a fake Messsteckdose (scripts/fake-shelly.js)
# and a fake awake PC (scripts/fake-pc.js) and runs scripts/ui-check.js against
# every area,
# at 1280 px light and 390 px dark. SHOTS=1 also saves JPEG screenshots to
# target/ui-check/. Needs cargo-leptos, Node and Playwright with Chromium.
set -euo pipefail
cd "$(dirname "$0")/.."
target_dir=${CARGO_TARGET_DIR:-target}
# shellcheck source=scripts/free-space.sh
source scripts/free-space.sh

# Cloud sessions have Playwright here; elsewhere: npm install -g playwright.
npm_root=$(npm root -g 2>/dev/null || true)
export NODE_PATH="${NODE_PATH:+$NODE_PATH:}/opt/node-tools/node_modules:$npm_root"
if ! node -e 'require("playwright")' 2>/dev/null; then
  echo "Playwright missing: npm install -g playwright && npx playwright install chromium" >&2
  exit 2
fi

# Under the load of a check or test run the page waits time out, and the
# failures look like flakes in areas the change does not touch. A script that
# ran before this one in the same command line has ended and does not count.
if busy=$(pgrep -f '^([^ ]*/)?bash [^ ]*scripts/(check|repeat-test|side-by-side)\.sh( |$)|^([^ ]*/)?cargo-nextest '); then
  echo "A check or test run is going on; run ui-check.sh after it:" >&2
  # shellcheck disable=SC2086 # one pid per word.
  ps -o pid=,args= -p "$(echo $busy | tr ' ' ,)" >&2
  exit 2
fi

data="$(mktemp -d)"
trap 'rm -rf "$data"' EXIT
# A finished code benchmark, as the proxy keeps it, and an extended one.
cp scripts/ui-check-code-bench.json "$data/code-bench.json"
cp scripts/ui-check-extended-code-bench.json "$data/code-bench-extended.json"
# An earlier speed benchmark of an installed model, and one of a model no
# longer installed.
cp scripts/ui-check-speed-benchmarks.json "$data/speed-benchmarks.json"
# A history from an earlier run, imported at the start, so the history shows
# bars and energy: asleep for two days, then awake until the proxy stopped.
now=$(date +%s)
printf '{"ts":%d,"kind":"pc_seen_asleep"}\n{"ts":%d,"kind":"pc_seen_awake"}\n{"ts":%d,"kind":"proxy_stopped"}\n' \
  $((now - 3 * 86400)) $((now - 86400)) $((now - 3600)) >"$data/events.jsonl"
# A newer PC service in the image than scripts/fake-pc.js reports, with a
# changelog of four versions, so the PC service card lists what it brings.
printf 'MZ strata-pc-agent-version:0.3.1\n' >"$data/strata-pc-agent.exe"
cargo leptos build --project admin-ui >"$data/build.log" 2>&1 || { cat "$data/build.log"; exit 1; }

port="${UI_CHECK_PORT:-18099}"
plug_port=$((port - 1))
pc_port=$((port - 2))
node scripts/fake-shelly.js "$plug_port" &
plug=$!
node scripts/fake-pc.js "$pc_port" &
pc=$!
trap 'kill $plug $pc 2>/dev/null; rm -rf "$data"' EXIT
LISTEN_ADDR="127.0.0.1:$port" DATA_DIR="$data" LEPTOS_SITE_ROOT=target/site \
  SHELLY_URL="127.0.0.1:$plug_port" CODE_BENCH_URL="http://127.0.0.1:$pc_port" \
  STRATA_URL="http://127.0.0.1:$pc_port" PC_AGENT_URL="http://127.0.0.1:$pc_port" PC_MAC=10:20:30:40:50:60 \
  SLEEP_SETTLE_SECS=2 PC_AGENT_EXE="$data/strata-pc-agent.exe" PC_AGENT_CHANGELOG=scripts/ui-check-changelog.md \
  target/debug/strata-nas-proxy >"$data/proxy.log" 2>&1 &
proxy=$!
trap 'kill $proxy $plug $pc 2>/dev/null; rm -rf "$data"' EXIT

for _ in $(seq 50); do
  curl -fs -o /dev/null "http://127.0.0.1:$port/admin" && break
  sleep 0.2
done

mkdir -p target/ui-check
# The proxy's log goes with the data directory; a failure shows its end,
# then the failed checks again, so `tail` of the output finds them.
if ! BASE="http://127.0.0.1:$port" PROGRAM="$data/strata-pc-agent.exe" FAKE_PC="http://127.0.0.1:$pc_port" OUT=target/ui-check \
  node scripts/ui-check.js | tee "$data/checks.log"; then
  echo "--- proxy.log" >&2
  tail -n 200 "$data/proxy.log" >&2
  echo "--- failed checks"
  # Each FAIL line with the indented lines of its issues.
  awk '/^FAIL/ { on = 1; print; next } on && /^     / { print; next } { on = 0 }' "$data/checks.log"
  echo "ui-check.sh: FAILED"
  exit 1
fi
echo "ui-check.sh: PASSED"
