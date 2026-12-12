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
    && apt-get install -y --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
# `cargo clippy` measures the repo tasks' warnings; the image's rustup profile
# is minimal, so the component has to come in before the toolchain is copied.
RUN rustup component add clippy
COPY runner.py prepare_repo_task.py /build/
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

FROM node:22-bookworm-slim
# git for the repo task's diff, gcc as the linker for Rust, pip to install the
# pytest version `pytest-version` pins (Debian's package is another).
RUN apt-get update \
    && apt-get install -y --no-install-recommends python3 python-is-python3 python3-pip ca-certificates iptables \
        git gcc libc6-dev \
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
# A new-repo task (tasks/bookmarks): its hidden tests go into the image beside
# the runner, which checks that the reference passes every one of them and an
# empty folder passes fewer; otherwise the build fails. The build's own copies
# of the hidden tests and the reference go afterwards: the agent must not read
# the reference solution, and reads the hidden tests only as the runner.
# One COPY per folder: a COPY of several folders copies their contents.
COPY tasks/bookmarks/hidden /build/tasks/bookmarks/hidden/
COPY tasks/bookmarks/reference /build/tasks/bookmarks/reference/
RUN python3 /app/prepare_new_repo_task.py /build/tasks/bookmarks /opt/code-bench \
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
