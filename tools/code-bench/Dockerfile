# syntax=docker/dockerfile:1
# The proxy's code benchmark: in this container opencode solves tasks against
# the proxy's OpenAI endpoint, Python checks the result. The coding agent may
# run commands here; the container holds nothing but the runner.

# The repo tasks (tasks/pc-force-endpoints, tasks/strata-tool-call-counters,
# tasks/toml-recursion-limit): each project before a real change, its crates
# vendored and its tests prebuilt, so a run needs no internet.
# prepare_repo_task.py clones the URL repo.json names and checks that the
# change's own commit range scores full marks and the untouched checkout does
# not; otherwise the build fails. The prebuilt targets carry no debug info,
# which keeps the image smaller; a run builds with the same settings.
FROM rust:1.97-bookworm AS repo-task
RUN apt-get update \
    && apt-get install -y --no-install-recommends python3 ca-certificates \
    && rm -rf /var/lib/apt/lists/*
# `cargo clippy` measures the repo tasks' warnings; the image's rustup profile
# is minimal, so the component has to come in before the toolchain is copied.
RUN rustup component add clippy
COPY runner.py prepare_repo_task.py pip-version /build/
# One COPY per task: a COPY of several folders copies their contents, not the
# folders. Each task's repo.json names its URL, commit range, hidden files and
# counted tests.
COPY tasks/pc-force-endpoints/repo.json /build/tasks/pc-force-endpoints/
COPY tasks/strata-tool-call-counters/repo.json /build/tasks/strata-tool-call-counters/
COPY tasks/toml-recursion-limit/repo.json /build/tasks/toml-recursion-limit/
RUN python3 /build/prepare_repo_task.py /build/tasks/pc-force-endpoints - /opt/code-bench \
    && python3 /build/prepare_repo_task.py /build/tasks/strata-tool-call-counters - /opt/code-bench \
    && python3 /build/prepare_repo_task.py /build/tasks/toml-recursion-limit - /opt/code-bench \
    && rm -rf /build \
    && cp -a "$(rustc --print sysroot)" /opt/rust

# Python 3.13 for the pip repo task's lock and its venv: bookworm's own 3.11
# does not satisfy the filelock lock's environment, and the venv created at
# build time has to keep working in this stage.
FROM node:22-bookworm-slim AS node
FROM python:3.13-slim-bookworm
# Node 22 from its own image: the final image already has it for opencode and
# the npm repo task's tests. Its runtime needs libstdc++6, installed below.
COPY --from=node /usr/local/bin/node /usr/local/bin/node
COPY --from=node /usr/local/lib/node_modules /usr/local/lib/node_modules
# Node's own headers, for a package that builds a native addon against them.
COPY --from=node /usr/local/include/node /usr/local/include/node
RUN ln -s ../lib/node_modules/npm/bin/npm-cli.js /usr/local/bin/npm \
    && ln -s ../lib/node_modules/npm/bin/npx-cli.js /usr/local/bin/npx
# git for the repo task's diff, gcc as the linker for Rust, libstdc++ for
# node, tzdata for the new-repo cron task's zone names. Python, pip and venv
# come from the base image; the linters and the runner use them.
RUN apt-get update \
    && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
        ca-certificates iptables libstdc++6 git gcc libc6-dev tzdata \
    && rm -rf /var/lib/apt/lists/*
COPY --from=repo-task /opt/rust /opt/rust
COPY --from=repo-task /opt/code-bench /opt/code-bench
ENV PATH=/opt/rust/bin:$PATH
# A fixed version: the JSON events of `opencode run` are not a stable format.
ARG OPENCODE_VERSION=1.19.3
RUN npm install -g "opencode-ai@${OPENCODE_VERSION}" && npm cache clean --force \
    && opencode --version
# The runner runs as root to set up the coding agent's firewall and to start
# it as a user of its own; opencode and the tests run as `agent`.

RUN useradd --create-home agent
# Set before the build's checks: they run the new-repo task's tests as `agent`,
# as a real run does, not as root.
ENV AGENT_USER=agent
COPY runner.py prepare_new_repo_task.py /app/
COPY pytest-version /build/
# One pytest version for the image, CI, cloud sessions and local runs:
# scripts/pytest-version.sh reads the same file.
RUN version=$(sed -n '1p' /build/pytest-version) \
    && python3 -m pip install --quiet --disable-pip-version-check --break-system-packages "pytest==$version" \
    && python3 -c "import pytest, sys; sys.exit(pytest.__version__ != '$version')"
# The linters every task's change is measured with, at the versions
# tools/code-bench/lint-versions pins (scripts/lint-versions.sh reads the same
# file, and scripts/lint-versions.test.sh checks each pin is read here). They
# run as `agent`, on the task folders only.
COPY lint-versions /build/lint-versions
RUN ruff=$(sed -n 's/^ruff=//p' /build/lint-versions) \
    && python3 -m pip install --quiet --disable-pip-version-check --break-system-packages "ruff==$ruff" \
    && ruff --version
# ESLint's recommended rules and tsc in a folder of their own: the config
# imports @eslint/js, which resolves next to it; a project's own config is
# never read.
COPY eslint.config.mjs /opt/code-bench/eslint.config.mjs
RUN eslint=$(sed -n 's/^eslint=//p' /build/lint-versions) \
    && eslint_js=$(sed -n 's/^eslint-js=//p' /build/lint-versions) \
    && typescript=$(sed -n 's/^typescript=//p' /build/lint-versions) \
    && printf '{"private": true, "dependencies": {"eslint": "%s", "@eslint/js": "%s", "typescript": "%s"}}\n' \
        "$eslint" "$eslint_js" "$typescript" > /opt/code-bench/package.json \
    && cd /opt/code-bench && npm install --no-audit --no-fund \
    && /opt/code-bench/node_modules/.bin/eslint --version \
    && /opt/code-bench/node_modules/.bin/tsc --version
ENV ESLINT_BIN=/opt/code-bench/node_modules/.bin/eslint \
    TSC_BIN=/opt/code-bench/node_modules/.bin/tsc \
    ESLINT_CONFIG=/opt/code-bench/eslint.config.mjs
# The new-repo TypeScript task's build command is `tsc -p .`, as a project of
# its own would write it: the compiler the linters already installed is on
# PATH for `agent` and the hidden tests, at no second version.
RUN ln -s /opt/code-bench/node_modules/.bin/tsc /usr/local/bin/tsc \
    && tsc --version
# The two repo tasks written in Python and TypeScript (tasks/filelock,
# tasks/ky). Their dependencies are installed here, after the linters they
# are measured with. The checks run as `agent`, as a real run's do: the copy
# each one works in is handed to the agent (AGENT_USER=agent, set above), and
# the checks need no network because a run copies the checkout with its
# `.venv` or `node_modules`. The venv and node_modules stay in the image:
# about 50 MB and 180 MB.
COPY prepare_repo_task.py pip-version /app/
COPY tasks/filelock/repo.json /build/tasks/filelock/
COPY tasks/ky/repo.json /build/tasks/ky/
RUN python3 /app/prepare_repo_task.py /build/tasks/filelock - /opt/code-bench \
    && python3 /app/prepare_repo_task.py /build/tasks/ky - /opt/code-bench \
    && rm -rf /build
# The new-repo tasks: their hidden tests go into the image beside the runner,
# which checks that each reference passes every one of them and an empty
# folder passes fewer; otherwise the build fails. The build's own copies of
# the hidden tests and the references go afterwards: the agent must not read
# the reference solutions, and reads the hidden tests only as the runner.
# Their builds run as `agent`, as a run's do: Python, Node's `tsc` and the
# Rust toolchain build them in this image.
# One COPY per folder: a COPY of several folders copies their contents.
COPY tasks/bookmarks/hidden /build/tasks/bookmarks/hidden/
COPY tasks/bookmarks/reference /build/tasks/bookmarks/reference/
COPY tasks/access-log/hidden /build/tasks/access-log/hidden/
COPY tasks/access-log/reference /build/tasks/access-log/reference/
COPY tasks/cache-proxy/hidden /build/tasks/cache-proxy/hidden/
COPY tasks/cache-proxy/reference /build/tasks/cache-proxy/reference/
COPY tasks/cron/hidden /build/tasks/cron/hidden/
COPY tasks/cron/reference /build/tasks/cron/reference/
RUN python3 /app/prepare_new_repo_task.py /build/tasks/bookmarks /opt/code-bench \
    && python3 /app/prepare_new_repo_task.py /build/tasks/access-log /opt/code-bench \
    && python3 /app/prepare_new_repo_task.py /build/tasks/cache-proxy /opt/code-bench \
    && python3 /app/prepare_new_repo_task.py /build/tasks/cron /opt/code-bench \
    && rm -rf /build
WORKDIR /app
ENV LISTEN_ADDR=0.0.0.0:8096 \
    PROXY_URL=http://host.docker.internal:8080 \
    RELAY_ADDR=127.0.0.1:8097 \
    REGISTRY_ADDR=127.0.0.1:8098 \
    OPENCODE_DISABLE_MODELS_FETCH=1 \
    OPENCODE_DISABLE_AUTOUPDATE=1
EXPOSE 8096
CMD ["python3", "/app/runner.py"]
