# syntax=docker/dockerfile:1
# The proxy's code benchmark: in this container opencode solves tasks against
# the proxy's OpenAI endpoint, Python checks the result. The coding agent may
# run commands here; the container holds nothing but the runner.

# The repo task (tasks/pc-force-endpoints): this repo before a real feature,
# its crates vendored and its tests prebuilt, so a run needs no internet.
# prepare_repo_task.py also checks that the feature's own change scores full
# marks and the untouched checkout does not; otherwise the build fails.
FROM rust:1.97-bookworm AS repo-task
RUN apt-get update \
    && apt-get install -y --no-install-recommends python3 \
    && rm -rf /var/lib/apt/lists/*
ARG REPO_URL=https://github.com/FaunKr/Strata-Home-Proxy.git
RUN git clone --quiet --filter=blob:none "$REPO_URL" /src
COPY runner.py prepare_repo_task.py /build/
COPY tasks/pc-force-endpoints/repo.json /build/tasks/pc-force-endpoints/
RUN python3 /build/prepare_repo_task.py /build/tasks/pc-force-endpoints /src /opt/code-bench \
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
    OPENCODE_DISABLE_MODELS_FETCH=1 \
    OPENCODE_DISABLE_AUTOUPDATE=1
EXPOSE 8096
CMD ["python3", "/app/runner.py"]
