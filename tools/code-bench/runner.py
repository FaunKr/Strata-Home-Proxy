#!/usr/bin/env python3
"""The code benchmark's runner, in its own container on the NAS.

The proxy sends a run: an API key of its own, the model, its context (or
null) and the tasks with their hidden tests. For each task opencode works in a fresh folder against
the proxy's OpenAI endpoint; afterwards the hidden tests score what it left.
The proxy asks for the state until the run has ended.

A task is of one of three kinds. A *files* task brings its files and its
hidden Python tests along. A *repo* task names a checkout baked into the
image (REPO_TASKS_DIR, see prepare_repo_task.py): opencode works in a fresh
copy of it, then the task's hidden test files are laid over the copy and the
task's own test tool (cargo, pytest in its venv, or ava in its node_modules)
scores the counted tests, those that fail on the checkout with the hidden
tests laid over and pass with the reference change. A *new-repo* task builds
a project from TASK.md: its hidden pytest tests (NEW_REPO_TASKS_DIR, see
prepare_new_repo_task.py) drive the build and start commands TASK.md names,
black-box over the interface.

  GET  /health               {"opencode": "<version>", "problem": <why runs can't start, or null>}
  POST /runs                 starts a run; 409 while one runs
  GET  /runs/current         the running or last run, 404 before the first
  POST /runs/current/cancel  ends the running task's opencode and the run

Only the standard library: the image needs Python and opencode, and git and
the Rust toolchain for the repo task.
"""

import http.client
import ipaddress
import json
import os
import pwd
import re
import shutil
import socket
import stat
import signal
import subprocess
import sys
import tempfile
import threading
import time
from collections import Counter
from difflib import unified_diff
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote, urlsplit

LISTEN = os.environ.get("LISTEN_ADDR", "0.0.0.0:8096")
# Where opencode reaches the proxy, e.g. http://host.docker.internal:8080.
PROXY_URL = os.environ.get("PROXY_URL", "http://host.docker.internal:8080").rstrip("/")
OPENCODE = os.environ.get("OPENCODE_BIN", "opencode")
PYTHON = os.environ.get("PYTHON_BIN", sys.executable)
CARGO = os.environ.get("CARGO_BIN", "cargo")
# A pip repo task's dependencies live in its own venv; an npm task's in its
# own node_modules. Both are made at image prep (prepare_repo_task.py) inside
# the checkout and copied with it, so a run needs no network.
INSTALL_BY_LANGUAGE = {
    "rust": "cargo",
    "python": "pip",
    "typescript": "npm",
    "javascript": "npm",
}
# Every cargo build of a repo task, at image prep and in a run: no debug info
# and no incremental builds. The prebuilt target is the bigger part of the
# image, and a run and its checkout must build with the same settings, or the
# prebuilt artifacts do not match and everything is built again.
CARGO_BUILD_ENV = {
    "CARGO_TERM_COLOR": "never",
    "CARGO_PROFILE_DEV_DEBUG": "0",
    "CARGO_PROFILE_TEST_DEBUG": "0",
    "CARGO_INCREMENTAL": "0",
}
# The linters every task's change is measured with, at the versions the image
# pins (tools/code-bench/lint-versions): ruff's default rules, clippy's default
# lints and ESLint's recommended rules plus tsc --strict.
RUFF = os.environ.get("RUFF_BIN", "ruff")
ESLINT = os.environ.get("ESLINT_BIN", "eslint")
ESLINT_CONFIG = os.environ.get("ESLINT_CONFIG", "/opt/code-bench/eslint.config.mjs")
TSC = os.environ.get("TSC_BIN", "tsc")
# The repo tasks' checkouts, hidden tests and test lists, made at build time.
REPO_TASKS_DIR = os.environ.get("REPO_TASKS_DIR", "/opt/code-bench/repos")
# The new-repo tasks' hidden tests, made at build time.
NEW_REPO_TASKS_DIR = os.environ.get("NEW_REPO_TASKS_DIR", "/opt/code-bench/new-repos")
WORK_DIR = os.environ.get("WORK_DIR") or tempfile.gettempdir()
# The hidden tests' own limit, after opencode.
TEST_TIMEOUT = int(os.environ.get("TEST_TIMEOUT_SECS", "120"))
# A new-repo task's hidden tests build its project before they run it, so
# they get longer than a files task's tests: the cron task's Rust build is a
# cold release build.
NEW_REPO_TEST_TIMEOUT = int(os.environ.get("NEW_REPO_TEST_TIMEOUT_SECS", "900"))
# A repo task's tests: building and running them, after opencode.
REPO_TEST_TIMEOUT = int(os.environ.get("REPO_TEST_TIMEOUT_SECS", "1200"))
# The linters' limit on a task's change, which builds a repo task too.
LINT_TIMEOUT = int(os.environ.get("LINT_TIMEOUT_SECS", "600"))
DEFAULT_TIMEOUT = 30 * 60
# Files the agent leaves that the page shows, at most this much each.
MAX_FILE_BYTES = 64 * 1024
MAX_OUTPUT_CHARS = 8 * 1024
MAX_DIFF_BYTES = 128 * 1024


class LintError(Exception):
    """A linter that failed or ran out of time: its warnings are incomplete,
    so a checkout's baseline cannot be trusted."""


# The most output opencode asks for per request; it caps a higher limit there.
OUTPUT_LIMIT_MAX = 32000
# What the runner puts into a repo task's checkout, and opencode's notes:
# not part of the change the diff shows.
NOT_IN_DIFF = ("TASK.md", "NOTES.md", "opencode.json")
SCORE_MARK = "CODEBENCH_SCORE "
# The user opencode and the hidden tests run as. Set in the image: the agent
# then reaches only the relay to the proxy's /v1 and its own loopback
# servers (see firewall_rules). Unset, e.g. in the tests, they run as the
# runner.
AGENT_USER = os.environ.get("AGENT_USER") or None
FIREWALL_CHAIN = "CODEBENCH_AGENT"
# Where opencode reaches the proxy: a relay in the runner that passes on the
# OpenAI endpoint (/v1) only, so the agent cannot reach the proxy's web UI.
RELAY_ADDR = os.environ.get("RELAY_ADDR", "127.0.0.1:8097")
# Where an extended task's pip, npm and cargo reach the registry relay. The
# relay fetches from the registries below over HTTPS; every address is fixed
# here, never taken from a request. A test points them at its fake registry.
REGISTRY_ADDR = os.environ.get("REGISTRY_ADDR", "127.0.0.1:8098")
PYPI_URL = os.environ.get("PYPI_URL", "https://pypi.org").rstrip("/")
PYPI_FILES_URL = os.environ.get("PYPI_FILES_URL", "https://files.pythonhosted.org").rstrip("/")
NPM_URL = os.environ.get("NPM_URL", "https://registry.npmjs.org").rstrip("/")
CRATES_INDEX_URL = os.environ.get("CRATES_INDEX_URL", "https://index.crates.io").rstrip("/")
CRATES_DOWNLOAD_URL = os.environ.get("CRATES_DOWNLOAD_URL", "https://static.crates.io/crates").rstrip("/")
# The registry relay's own limits: how long one fetch may take in total, how
# long one socket operation may take, the largest answer it forwards, and how
# many requests may fetch at once (the rest get 503). The deadline is a
# module setting so a test can shorten it.
REGISTRY_TIMEOUT = int(os.environ.get("REGISTRY_TIMEOUT_SECS", "30"))
REGISTRY_DEADLINE = float(os.environ.get("REGISTRY_DEADLINE_SECS", "60"))
REGISTRY_MAX_BYTES = int(os.environ.get("REGISTRY_MAX_BYTES", str(64 * 1024 * 1024)))
REGISTRY_MAX_REQUESTS = int(os.environ.get("REGISTRY_MAX_REQUESTS", "8"))
REGISTRY_SLOTS = threading.BoundedSemaphore(REGISTRY_MAX_REQUESTS)
# How much of an upstream body one read takes; larger answers are streamed in
# these chunks instead of being held whole.
REGISTRY_CHUNK = 64 * 1024
# Docker's own DNS in a user-defined network.
DOCKER_DNS = "127.0.0.11"
# Why runs are refused, e.g. the firewall could not be set.
PROBLEM = None


def package_key(kind, name):
    """A package name as its registry compares it: PEP 503 for PyPI (hyphens,
    underscores and dots alike, lowercased), crates.io lowercased, and npm's
    own spelling, scope included."""
    name = name.strip()
    if kind.startswith("pypi"):
        return re.sub(r"[-_.]+", "-", name).lower()
    if kind.startswith("crates"):
        return name.lower()
    return name


class RegistryState:
    """Whether the registry relay may answer now, and which package names the
    running task refuses. Only one task runs at a time, so the running task
    sets it; without one, or for a task the run body did not mark, the relay
    answers 403 and fetches nothing."""

    def __init__(self):
        self._lock = threading.Lock()
        self._allowed = False
        self._refused = []

    def begin(self, allowed, refused):
        with self._lock:
            self._allowed = allowed
            self._refused = [name.strip() for name in refused]

    def end(self):
        with self._lock:
            self._allowed = False
            self._refused = []

    def allowed(self):
        with self._lock:
            return self._allowed

    def refuses(self, kind, name):
        """Whether the running task refuses the package `name` of `kind`, as
        that registry's own comparison spells both."""
        with self._lock:
            if not self._allowed:
                return False
            key = package_key(kind, name)
            return any(package_key(kind, refused) == key for refused in self._refused)


REGISTRY = RegistryState()


# Runs the hidden tests and prints how many passed on a line of its own, so
# whatever the tested code prints does not count. Started isolated (`-I`),
# with the task folder after the standard library: a file the agent names
# like a standard module does not replace it.
SCORE_SCRIPT = """
import json, os, sys, unittest
sys.path.append(os.getcwd())
suite = unittest.defaultTestLoader.loadTestsFromName("hidden_test")
result = unittest.TextTestRunner(stream=sys.stdout, verbosity=2).run(suite)
# A skipped test did not pass.
failed = (len(result.failures) + len(result.errors) + len(result.skipped)
          + len(result.expectedFailures) + len(result.unexpectedSuccesses))
print("%s" + json.dumps({"passed": result.testsRun - failed, "total": result.testsRun}))
""" % SCORE_MARK

# Asks for intermediate state: what is in the folder when the time runs out
# is scored, and NOTES.md outlives a compaction of the context.
PROMPT = (
    "Solve the task in TASK.md in the current folder. "
    "Write or change the files it asks for in this folder and check them with the tests TASK.md names. "
    "Save a first working version of each file early and save it again after each "
    "improvement: you may be stopped at any time, and what is saved then counts. "
    "Keep your plan, what is done and what comes next in NOTES.md in this folder, "
    "update it as you go, and read it again whenever you have lost track. "
    "Work on your own until the task is done."
)

# Runs a new-repo task's hidden pytest tests and prints how many passed on a
# line of its own. Same isolation as SCORE_SCRIPT: only the standard library
# and pytest, the task folder added by hand.
PYTEST_SCRIPT = """
import json, os, sys
# pytest first, from its own folder: the task folder joins the path only after
# it, so a file the agent named pytest.py is not the one that scores.
if len(sys.argv) > 1 and sys.argv[1]:
    sys.path.append(sys.argv[1])
import pytest

sys.path.append(os.getcwd())

results = {}
collected = []


class Recorder:
    def pytest_collection_modifyitems(self, session, config, items):
        collected.extend(items)

    def pytest_runtest_logreport(self, report):
        # A skipped test did not pass; a failure in teardown counts too.
        if report.failed or report.skipped:
            results[report.nodeid] = report.outcome
        elif report.when == "call" and report.passed:
            results[report.nodeid] = "passed"


pytest.main(
    ["-q", "-rA", "--no-header", "-p", "no:cacheprovider",
     "-c", "hidden/pytest.ini", "hidden"],
    plugins=[Recorder()],
)
passed = sum(1 for outcome in results.values() if outcome == "passed")
print("%s" + json.dumps({"passed": passed, "total": len(collected)}))
""" % SCORE_MARK


# Runs a pip repo task's pytest and exits with its code. Started isolated
# (`-I` implies `-E` and `-P`), so PYTHONPATH and the task folder are not on
# the path at startup: a sitecustomize.py or usercustomize.py the agent wrote
# in its sources is never imported. pytest comes from the checkout's venv,
# which `restore_dependencies` put back as the image's own copy; the task's
# import paths join the path only afterwards, in front of the venv's.
PYTEST_SCORE_SCRIPT = """
import os, sys
import pytest
paths = os.environ.get("CODEBENCH_PYTEST_PATHS")
if paths:
    sys.path[:0] = [path for path in paths.split(os.pathsep) if path]
sys.exit(pytest.main(sys.argv[1:]))
"""

_version = None
_version_lock = threading.Lock()


def opencode_version():
    """opencode's version, asked once: /health is asked every few seconds."""
    global _version
    with _version_lock:
        if _version is None:
            _version = _ask_version()
        return _version


def _ask_version():
    try:
        out = subprocess.run(
            [OPENCODE, "--version"], capture_output=True, text=True, timeout=30
        )
        return out.stdout.strip() or None
    except (OSError, subprocess.TimeoutExpired):
        return None


_pytest_path = None
_pytest_lock = threading.Lock()


def pytest_path():
    """Where pytest lives, asked once: the hidden tests' interpreter runs
    isolated (`-I`), which leaves the user site out, so it gets the path."""
    global _pytest_path
    with _pytest_lock:
        if _pytest_path is None:
            try:
                out = subprocess.run(
                    [
                        PYTHON,
                        "-c",
                        "import os, pytest; print(os.path.dirname(os.path.dirname(pytest.__file__)))",
                    ],
                    capture_output=True,
                    text=True,
                    timeout=30,
                )
                _pytest_path = out.stdout.strip() if out.returncode == 0 else ""
            except (OSError, subprocess.TimeoutExpired):
                _pytest_path = ""
        return _pytest_path


# What the proxy's own page carries; a page without it is someone else's.
PROXY_MARK = b"<title>Strata Proxy</title>"


def proxy_problem():
    """Why PROXY_URL is not the Strata proxy, or None. Asks its web UI's page,
    which never wakes the PC: another service on that address would answer
    the agent's model requests with its own errors."""
    url = urlsplit(PROXY_URL)
    conn_class = http.client.HTTPSConnection if url.scheme == "https" else http.client.HTTPConnection
    conn = conn_class(url.hostname, url.port, timeout=10)
    try:
        conn.request("GET", url.path.rstrip("/") + "/admin")
        resp = conn.getresponse()
        body = resp.read(256 * 1024)
    except OSError as e:
        return f"The proxy at PROXY_URL ({PROXY_URL}) does not answer: {e}."
    finally:
        conn.close()
    if resp.status == 200 and PROXY_MARK in body:
        return None
    sample = body[:200].decode(errors="replace").strip()
    return (
        f"PROXY_URL ({PROXY_URL}) answers, but not as the Strata proxy (HTTP {resp.status}: {sample}). "
        "Set PROXY_URL in the code-bench service to the proxy's address and port (its LISTEN_ADDR)."
    )


def problem():
    """Why runs can't start now, or None."""
    return PROBLEM or proxy_problem()


def token_limit(context):
    """opencode's limits for a model with `context` tokens: it compacts at
    context minus output."""
    return {"context": context, "output": min(OUTPUT_LIMIT_MAX, context // 4)}


def config(model, api_key, context):
    """opencode's settings for one task: the proxy as its only provider."""
    entry = {"name": model, "temperature": False}
    # Without it opencode takes the context as unknown: it never compacts on
    # its own and only does after Strata refused a prompt that did not fit.
    if context is not None:
        entry["limit"] = token_limit(context)
    return {
        "$schema": "https://opencode.ai/config.json",
        "provider": {
            "strata": {
                "npm": "@ai-sdk/openai-compatible",
                "name": "Strata",
                "options": {"baseURL": f"http://{RELAY_ADDR}/v1", "apiKey": api_key},
                # No sampling of opencode's own: Strata then takes the model
                # card's set. A request's temperature 0 wins over it and is
                # greedy, which sends Qwen models into loops.
                "models": {model: entry},
            }
        },
        "permission": {"edit": "allow", "bash": "allow", "webfetch": "deny"},
        "share": "disabled",
        "autoupdate": False,
    }


# The CARGO_HOME the runner gives a task, in its folder, and the relay's
# config there: the runner's, no part of the agent's change.
TASK_CARGO_HOME = "target/cargo-home"
RELAY_CONFIG = f"{TASK_CARGO_HOME}/config.toml"


def registry_env(folder):
    """What points pip, npm and cargo in `folder` at the registry relay. Only
    a task the run body marked gets it; the code benchmark's tasks keep their
    own environment."""
    host, _, _ = REGISTRY_ADDR.rpartition(":")
    base = f"http://{REGISTRY_ADDR}"
    return {
        "PIP_INDEX_URL": f"{base}/simple/",
        "PIP_TRUSTED_HOST": host,
        "NPM_CONFIG_REGISTRY": f"{base}/npm/",
        "CARGO_HOME": os.path.join(folder, TASK_CARGO_HOME),
    }


def configure_registry(folder):
    """Cargo's source replacement for the relay, in the CARGO_HOME of its own
    that `registry_env` names. pip and npm read their relay from the
    environment alone."""
    write(
        folder,
        RELAY_CONFIG,
        "[source.crates-io]\n"
        'replace-with = "registry-relay"\n'
        "\n"
        "[source.registry-relay]\n"
        f'registry = "sparse+http://{REGISTRY_ADDR}/index/"\n',
    )


class Stats:
    """What opencode's JSON events tell about the model's work."""

    def __init__(self):
        self.steps = 0
        self.input_tokens = 0
        self.output_tokens = 0
        # Milliseconds the model spent on the steps.
        self.step_ms = 0
        self._step_started = None
        # What opencode's error event said, e.g. that the model is unknown.
        self.error = None
        # The model's last text to the user: why it stopped, e.g. when it
        # changed nothing.
        self.last_message = None

    def read(self, line):
        try:
            event = json.loads(line)
        except ValueError:
            return
        if not isinstance(event, dict):
            return
        kind = event.get("type")
        at = event.get("timestamp")
        if kind == "error":
            data = (event.get("error") or {}).get("data") or {}
            self.error = str(data.get("message") or event.get("error"))
        elif kind == "text":
            text = (event.get("part") or {}).get("text")
            if isinstance(text, str) and text.strip():
                self.last_message = capped(text.strip())
        elif kind == "step_start":
            self._step_started = at
        elif kind == "step_finish":
            self.steps += 1
            tokens = (event.get("part") or {}).get("tokens") or {}
            self.input_tokens += int(tokens.get("input") or 0)
            self.output_tokens += int(tokens.get("output") or 0) + int(
                tokens.get("reasoning") or 0
            )
            if isinstance(at, (int, float)) and isinstance(self._step_started, (int, float)):
                self.step_ms += max(0, at - self._step_started)
            self._step_started = None

    def output_tps(self):
        if not self.step_ms or not self.output_tokens:
            return None
        return round(self.output_tokens / (self.step_ms / 1000), 1)


def limit_text(secs):
    """A time limit in minutes when it is whole minutes, else in seconds."""
    return f"{secs // 60} min" if secs >= 60 and secs % 60 == 0 else f"{secs} s"


class Run:
    def __init__(self, run_id, model, api_key, tasks, context, extra_prompt=""):
        self.lock = threading.Lock()
        self.id = run_id
        self.model = model
        self.api_key = api_key
        self.context = context
        self.specs = {t["name"]: t for t in tasks}
        # The extended suite's own instruction, after the shared prompt.
        self.prompt = f"{PROMPT} {extra_prompt}".strip() if extra_prompt else PROMPT
        self.state = "running"
        self.error = None
        self.started = int(time.time())
        self.ended = None
        self.cancelled = False
        self.process = None
        self.tasks = [
            {
                "name": t["name"],
                "title": t.get("title", t["name"]),
                "state": "pending",
                "total_secs": None,
                "steps": 0,
                "input_tokens": 0,
                "output_tokens": 0,
                "output_tps": None,
                # The model's last text: why it stopped.
                "last_message": None,
                "passed": 0,
                "total": 0,
                "timed_out": False,
                "files": {},
                "test_output": "",
                "error": None,
                "kind": t["kind"],
                # The change against the checkout (a repo task) or against an
                # empty folder (a files or new-repo task), and tests that
                # passed there and fail after it.
                "diff": None,
                "broken": [],
                # The warnings the change adds, its size in counted lines and
                # the reference's, and the reference change itself.
                "warnings_added": [],
                "lines_changed": 0,
                "reference_lines_changed": 0,
                "reference_diff": None,
            }
            for t in tasks
        ]

    def view(self):
        with self.lock:
            return {
                "id": self.id,
                "model": self.model,
                "state": self.state,
                "error": self.error,
                "started": self.started,
                "ended": self.ended,
                "tasks": [dict(t) for t in self.tasks],
            }

    def cancel(self):
        with self.lock:
            if self.state != "running":
                return False
            self.cancelled = True
            process = self.process
        if process is not None:
            stop(process)
        return True

    def work(self):
        try:
            for i, task in enumerate(self.tasks):
                if self.cancelled:
                    break
                self.task(i, task["name"])
            with self.lock:
                self.state = "cancelled" if self.cancelled else "done"
        except Exception as e:  # noqa: BLE001 - the page shows why
            with self.lock:
                self.state = "failed"
                self.error = str(e)
        finally:
            with self.lock:
                self.ended = int(time.time())
                self.api_key = None

    def update(self, i, **fields):
        with self.lock:
            self.tasks[i].update(fields)

    def task(self, i, name):
        self.update(i, state="running")
        spec = self.specs[name]
        folder = tempfile.mkdtemp(prefix=f"code-bench-{name}-", dir=WORK_DIR)
        REGISTRY.begin(spec["registry"], spec["refused_packages"])
        try:
            if spec["kind"] == "repo":
                copy_checkout(spec["repo"], folder)
            for path, text in spec["files"].items():
                write(folder, path, text)
            write(folder, "opencode.json", json.dumps(config(self.model, self.api_key, self.context)))
            if spec["registry"]:
                configure_registry(folder)
            give_to_agent(folder)
            env = repo_env(repo_task(spec["repo"]), folder) if spec["kind"] == "repo" else {}
            if spec["registry"]:
                env.update(registry_env(folder))
            stats, secs, timed_out, error = self.opencode(i, folder, spec["timeout"], env)
            if self.cancelled:
                self.update(i, state="cancelled")
                return
            # The change and its reference first, then its warnings: the hidden
            # tests go over the folder only afterwards, and add none.
            if spec["kind"] == "repo":
                files, diff = {}, repo_diff(spec["repo"], folder)
                reference = repo_reference(spec["repo"])
                task = repo_task(spec["repo"])
                warned_before = task.get("warnings") or []
                # The language the checkout is written in, from the image, and
                # the packages its test command scores.
                language = task.get("language")
                packages = (
                    cargo_packages(task["command"])
                    if install_kind(task) == "cargo"
                    else None
                )
                checkout = checkout_dir(spec["repo"])
            else:
                files = solution_files(folder, set(spec["files"]))
                diff = new_file_diff(files)
                reference = new_file_diff(spec["reference"])
                warned_before = []
                language = spec.get("language")
                packages = None
                checkout = None
            warnings_added = added_warnings(
                warned_before,
                lint_warnings(folder, language, packages=packages, checkout=checkout),
            )
            # Count from the whole change; only the text the page shows is cut.
            lines_changed = changed_lines(diff)
            reference_lines_changed = changed_lines(reference)
            if spec["kind"] == "repo":
                passed, total, output, broken = score_repo(spec["repo"], folder)
            elif spec["kind"] == "new-repo":
                broken = []
                passed, total, output = score_new_repo(spec["repo"], folder)
            else:
                broken = []
                passed, total, output = score(folder, spec["hidden_test"])
            self.update(
                i,
                state="done",
                total_secs=round(secs, 1),
                steps=stats.steps,
                input_tokens=stats.input_tokens,
                output_tokens=stats.output_tokens,
                output_tps=stats.output_tps(),
                last_message=stats.last_message,
                passed=passed,
                total=total,
                timed_out=timed_out,
                files=files,
                diff=capped(diff),
                broken=broken,
                warnings_added=warnings_added,
                lines_changed=lines_changed,
                reference_lines_changed=reference_lines_changed,
                reference_diff=capped(reference),
                test_output=output,
                error=error,
            )
        finally:
            REGISTRY.end()
            shutil.rmtree(folder, ignore_errors=True)

    def opencode(self, i, folder, timeout, task_env):
        """Lets opencode work on the task; its stats, the time, whether it
        ran out of time, and why it ended otherwise."""
        env = agent_env(
            dict(
                os.environ,
                OPENCODE_DISABLE_MODELS_FETCH="1",
                OPENCODE_DISABLE_AUTOUPDATE="1",
                # No internet for the agent: nothing to download them from.
                OPENCODE_DISABLE_LSP_DOWNLOAD="1",
                **task_env,
            )
        )
        env.pop("OPENCODE_CONFIG", None)
        # opencode takes its project folder, and so its opencode.json, from PWD.
        env["PWD"] = folder
        args = [
            OPENCODE, "run", "--pure", "--format", "json",
            "--model", f"strata/{self.model}",
            "--title", f"code bench {self.tasks[i]['name']}",
            self.prompt,
        ]
        stats = Stats()
        started = time.monotonic()
        process = subprocess.Popen(
            args,
            cwd=folder,
            env=env,
            stdin=subprocess.DEVNULL,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
            **as_agent(),
        )
        with self.lock:
            self.process = process
            cancelled = self.cancelled
        if cancelled:
            stop(process)
        timed_out = threading.Event()
        finished = threading.Event()

        def deadline():
            # opencode may have ended while something it started still holds
            # its output open; that counts as running out of time too.
            if not finished.is_set():
                timed_out.set()
                stop(process)

        def reap():
            # What the agent started in the background ends with opencode, so
            # it neither outlives the task nor keeps its output open.
            process.wait()
            kill_group(process.pid)

        threading.Thread(target=reap, daemon=True).start()

        timer = threading.Timer(timeout, deadline)
        timer.start()
        errors = []
        reader = threading.Thread(target=lambda: errors.extend(process.stderr), daemon=True)
        reader.start()
        try:
            for line in process.stdout:
                stats.read(line)
                self.update(
                    i,
                    steps=stats.steps,
                    input_tokens=stats.input_tokens,
                    output_tokens=stats.output_tokens,
                    total_secs=round(time.monotonic() - started, 1),
                )
            code = process.wait()
            finished.set()
        finally:
            timer.cancel()
            kill_group(process.pid)
            reader.join(timeout=5)
            with self.lock:
                self.process = None
        error = stats.error
        if timed_out.is_set():
            error = f"stopped after {limit_text(timeout)}"
        elif code != 0 and not self.cancelled and not error:
            tail = "".join(errors)[-500:].strip()
            error = f"opencode ended with code {code}" + (f": {tail}" if tail else "")
        return stats, time.monotonic() - started, timed_out.is_set(), error


def agent():
    """The agent's user entry, or None when it runs as the runner."""
    return pwd.getpwnam(AGENT_USER) if AGENT_USER else None


def as_agent():
    """Popen arguments that start a process as the agent."""
    user = agent()
    if user is None:
        return {}
    return {"user": user.pw_uid, "group": user.pw_gid, "extra_groups": []}


def agent_env(env):
    user = agent()
    if user is not None:
        env["HOME"] = user.pw_dir
        env["USER"] = env["LOGNAME"] = user.pw_name
    return env


def give_to_agent(folder):
    """Hands the task folder to the agent, so it can work in it."""
    user = agent()
    if user is None:
        return
    for root, dirs, names in os.walk(folder):
        os.chown(root, user.pw_uid, user.pw_gid)
        for name in dirs + names:
            os.chown(os.path.join(root, name), user.pw_uid, user.pw_gid, follow_symlinks=False)


def give_dirs_to_agent(folder):
    """Hands the folders of `folder` to the agent, the files staying as they
    are: a test tool that writes a cache beside itself runs, while the files
    that score the task belong to root."""
    user = agent()
    if user is None:
        return
    os.chown(folder, user.pw_uid, user.pw_gid)
    for root, dirs, _ in os.walk(folder):
        for name in dirs:
            os.chown(os.path.join(root, name), user.pw_uid, user.pw_gid, follow_symlinks=False)


def firewall_rules(uid, relay_ip, relay_port, api_port):
    """iptables commands that let the agent reach the relay to the proxy's
    /v1, Docker's DNS and servers on loopback (a task's own tests start them),
    and nothing else: not the runner's API, the proxy, the NAS, the home
    network or the internet, from which a public task's solution could be
    fetched. The registry relay sits on loopback, which this already admits
    for the tests' own servers; its barriers are the run body's marker and the
    relay's own checks, not a rule of its own."""
    chain = ["iptables", "-w"]
    return [
        chain + ["-N", FIREWALL_CHAIN],
        chain + ["-F", FIREWALL_CHAIN],
        chain + ["-A", FIREWALL_CHAIN, "-d", DOCKER_DNS, "-p", "udp", "--dport", "53", "-j", "ACCEPT"],
        chain + ["-A", FIREWALL_CHAIN, "-d", DOCKER_DNS, "-p", "tcp", "--dport", "53", "-j", "ACCEPT"],
        chain + ["-A", FIREWALL_CHAIN, "-d", relay_ip, "-p", "tcp", "--dport", str(relay_port), "-j", "ACCEPT"],
        # The runner's API listens on every address, the container's own
        # included, which loopback carries too.
        chain + ["-A", FIREWALL_CHAIN, "-p", "tcp", "--dport", str(api_port), "-j", "REJECT"],
        chain + ["-A", FIREWALL_CHAIN, "-o", "lo", "-j", "ACCEPT"],
        chain + ["-A", FIREWALL_CHAIN, "-j", "REJECT"],
        chain + ["-A", "OUTPUT", "-m", "owner", "--uid-owner", str(uid), "-j", FIREWALL_CHAIN],
    ]


def address(setting):
    """The IPv4 address and port a relay address setting such as RELAY_ADDR
    names; ValueError naming the setting when it does not resolve."""
    value = globals()[setting]
    host, _, port = value.rpartition(":")
    try:
        ip = socket.gethostbyname(host)
    except OSError as e:
        raise ValueError(f"{setting} ({value}) does not resolve: {e}") from e
    try:
        return ipaddress.ip_address(ip), int(port)
    except ValueError as e:
        raise ValueError(f"{setting} ({value}) is not an address and port: {e}") from e


def set_firewall():
    """Sets the agent's firewall; why it failed, or None."""
    user = agent()
    if user is None:
        return None
    try:
        relay_ip, relay_port = address("RELAY_ADDR")
    except ValueError as e:
        return f"The relay address is wrong: {e}"
    api_port = int(LISTEN.rpartition(":")[2])
    for rule in firewall_rules(user.pw_uid, str(relay_ip), relay_port, api_port):
        # A restarted container may have the chain already.
        if rule[2] == "-N" and run_quietly(rule[:2] + ["-L", FIREWALL_CHAIN]):
            continue
        if rule[2] == "-A" and rule[3] == "OUTPUT" and run_quietly(rule[:2] + ["-C"] + rule[3:]):
            continue
        if not run_quietly(rule):
            return (
                "The code-bench container cannot set its firewall for the agent. "
                "It needs the NET_ADMIN capability (cap_add in docker-compose.yml)."
            )
    # No IPv6 for the agent: the rules above are IPv4 only.
    no_ipv6 = ["OUTPUT", "-m", "owner", "--uid-owner", str(user.pw_uid), "-j", "REJECT"]
    if not run_quietly(["ip6tables", "-w", "-C"] + no_ipv6):
        run_quietly(["ip6tables", "-w", "-A"] + no_ipv6)
    return None


def run_quietly(args):
    try:
        return subprocess.run(args, capture_output=True, timeout=30).returncode == 0
    except (OSError, subprocess.TimeoutExpired):
        return False


def stop(process):
    """Ends opencode and whatever it started."""
    try:
        os.killpg(process.pid, signal.SIGTERM)
    except (ProcessLookupError, PermissionError):
        pass
    try:
        process.wait(timeout=5)
    except subprocess.TimeoutExpired:
        pass
    kill_group(process.pid)


def kill_group(pid):
    """Kills what is left of opencode's process group."""
    try:
        os.killpg(pid, signal.SIGKILL)
    except (ProcessLookupError, PermissionError):
        pass


def write(folder, path, text):
    """Writes a file the runner puts in a task folder. What the agent left
    under that name goes first, and links are never followed, not even for
    the folders on the way: the runner may be root, the folder is the
    agent's."""
    parts = [p for p in path.split("/") if p not in ("", ".")]
    if not parts or ".." in parts:
        raise OSError(f"bad path {path!r}")
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        for part in parts[:-1]:
            sub = _open_dir(fd, part)
            os.close(fd)
            fd = sub
        _remove(fd, parts[-1])
        out = os.open(parts[-1], os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o644, dir_fd=fd)
    finally:
        os.close(fd)
    with os.fdopen(out, "w", encoding="utf-8") as f:
        f.write(text)


def _open_dir(parent, name):
    """The folder `name` in `parent`, made anew when something else is there."""
    try:
        return os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)
    except FileNotFoundError:
        pass
    except OSError:
        # A link or a file in the folder's place.
        _remove(parent, name)
    os.mkdir(name, 0o755, dir_fd=parent)
    return os.open(name, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW, dir_fd=parent)


def clear_folder(folder, name):
    """Removes what the agent left under `name` in the task folder, links
    never followed: the hidden tests go into a folder of our own."""
    fd = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
    try:
        _remove(fd, name)
    finally:
        os.close(fd)


def _remove(parent, name):
    """Removes whatever is at `name` in `parent`, without following links."""
    try:
        st = os.stat(name, dir_fd=parent, follow_symlinks=False)
    except FileNotFoundError:
        return
    if stat.S_ISDIR(st.st_mode):
        shutil.rmtree(name, dir_fd=parent)
    else:
        os.unlink(name, dir_fd=parent)


def solution_files(folder, given):
    """The files the agent left, apart from those it was given, the runner's
    own TASK.md, NOTES.md and opencode.json, and those of generated folders,
    which are no part of the change. The task's language picks the linters
    that read them."""
    files = {}
    for root, dirs, names in os.walk(folder):
        dirs[:] = [
            d for d in dirs if not d.startswith(".") and d not in GENERATED_DIRS
        ]
        for name in sorted(names):
            path = os.path.relpath(os.path.join(root, name), folder)
            full = os.path.join(root, name)
            # A link could point at any file in the container.
            if path in given or path in NOT_IN_DIFF or os.path.islink(full):
                continue
            try:
                fd = os.open(full, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
            except OSError:
                continue
            with os.fdopen(fd, "rb") as f:
                if not os.path.isfile(full):
                    continue
                data = f.read(MAX_FILE_BYTES + 1)
            text = data[:MAX_FILE_BYTES].decode("utf-8", "replace")
            if len(data) > MAX_FILE_BYTES:
                text += "\n… (cut)"
            files[path] = text
    return files


# Folders whose files are generated: what they hold never counts as the
# change, nor as its warnings.
GENERATED_DIRS = {
    ".git", ".venv", "venv", "__pycache__", "node_modules", "target", "dist",
    "build", "vendor", "site-packages", ".pytest_cache", ".mypy_cache",
    ".ruff_cache",
}
# A task's changed files that are no part of a change: its lock and generated
# files, and its tests. The reference's size leaves them out too.
LOCK_FILES = {
    "Cargo.lock", "package-lock.json", "npm-shrinkwrap.json", "pnpm-lock.yaml",
    "yarn.lock", "poetry.lock", "Pipfile.lock", "uv.lock", "composer.lock",
    "Gemfile.lock",
}
TEST_DIRS = {"test", "tests", "testing", "__tests__", "spec", "specs"}
TEST_NAMES = (
    "_test.py", "_test.rs", "_test.go", "_test.rb", "_test.js", "_test.ts",
    ".test.js", ".test.ts", ".test.jsx", ".test.tsx", ".spec.js", ".spec.ts",
    ".spec.jsx", ".spec.tsx",
)


def counted_path(path):
    """Whether a changed file counts towards a change's size: test, lock and
    generated files do not."""
    parts = path.split("/")
    name = parts[-1]
    if any(part in GENERATED_DIRS for part in parts[:-1]):
        return False
    if name in LOCK_FILES or name.endswith((".lock", ".pyc", ".min.js", ".min.css", ".snap")):
        return False
    if any(part in TEST_DIRS for part in parts[:-1]):
        return False
    return not (name == "conftest.py" or name.startswith("test_") or name.endswith(TEST_NAMES))


def capped(text):
    """`text` cut to what the page shows."""
    if len(text.encode()) > MAX_DIFF_BYTES:
        return text.encode()[:MAX_DIFF_BYTES].decode("utf-8", "replace") + "\n… (cut)"
    return text


def new_file_diff(files):
    """`files` as a change against an empty folder, in git's shape: a `files`
    or new-repo task's whole project is the change, and so is a reference
    solution."""
    parts = []
    for path in sorted(files):
        lines = files[path].splitlines(keepends=True)
        if lines and not lines[-1].endswith("\n"):
            lines[-1] += "\n"
        body = "".join(unified_diff([], lines, fromfile="/dev/null", tofile=f"b/{path}"))
        if body:
            parts.append(f"diff --git a/{path} b/{path}\nnew file mode 100644\n{body}")
    return "".join(parts)


def _diff_path(line):
    """The path of a `diff --git a/X b/X` line, without its a/ prefix."""
    name = line[len("diff --git "):]
    return name[2:].split(" b/", 1)[0] if name.startswith("a/") else None


def changed_lines(diff):
    """Lines a diff adds and removes, leaving out test, lock and generated
    files: how large a change is against its reference. The path comes from
    `diff --git`, which keeps a deleted file's name; `+++` is /dev/null then,
    so `---` is the fallback."""
    total, path, in_hunk = 0, None, False
    for line in diff.splitlines():
        if in_hunk and line[:1] in ("+", "-"):
            if path is not None and counted_path(path):
                total += 1
        elif line.startswith("diff --git "):
            path, in_hunk = _diff_path(line), False
        elif line.startswith("--- ") and path is None:
            name = line[4:]
            if name != "/dev/null":
                path = name.removeprefix("a/")
        elif line.startswith("+++ ") and path is None:
            name = line[4:]
            if name != "/dev/null":
                path = name.removeprefix("b/")
        elif line.startswith("@@"):
            in_hunk = True
    return total


def cargo_packages(command):
    """The packages a cargo test command scores, from its -p/--package
    flags."""
    packages = []
    for i, arg in enumerate(command):
        if arg in ("-p", "--package") and i + 1 < len(command):
            packages.append(command[i + 1])
        elif arg.startswith("--package="):
            packages.append(arg.split("=", 1)[1])
    return packages


def _relative(folder, path):
    """`path` under `folder`, with forward slashes: as a tool names it when it
    is relative already, and relative to the folder when it is absolute. Both
    sides are resolved first: on macOS the folder sits under the /var ->
    /private/var link while the tools name the resolved path."""
    if not path:
        return "?"
    if not os.path.isabs(path):
        return path.replace(os.sep, "/")
    relative = os.path.relpath(os.path.realpath(path), os.path.realpath(folder))
    return path if relative.startswith("..") else relative.replace(os.sep, "/")


def _sources(folder, endings, checkout=None):
    """The files under `folder` with one of `endings`, leaving out generated
    folders, links and, for a repo task, what its `checkout` in the image
    ignores (a build's output, such as ky's distribution/), as relative paths
    with forward slashes."""
    paths = []
    for root, dirs, names in os.walk(folder):
        dirs[:] = sorted(d for d in dirs if d not in GENERATED_DIRS and not d.startswith("."))
        for name in sorted(names):
            full = os.path.join(root, name)
            if not name.endswith(endings) or os.path.islink(full):
                continue
            paths.append(os.path.relpath(full, folder).replace(os.sep, "/"))
    return _not_ignored(checkout, paths) if checkout else paths


def _not_ignored(checkout, paths):
    """`paths` without those that `checkout`, the repo task's starting tree in
    the image, ignores: its own .gitignore files and .git, root's, never
    the ones in the agent's folder, which the agent could extend to hide its
    files from the lint. A tracked file stays. All of them when git cannot
    tell."""
    if not paths:
        return paths
    result = subprocess.run(
        GIT + ["-c", f"safe.directory={checkout}", "-c", f"core.excludesFile={os.devnull}",
               "check-ignore", "--stdin", "-z"],
        cwd=checkout,
        env=dict(os.environ, **GIT_ENV),
        input="\0".join(paths) + "\0",
        capture_output=True,
        text=True,
        timeout=LINT_TIMEOUT,
    )
    # 1: none of them is ignored; anything else but 0 is git's own error.
    if result.returncode not in (0, 1):
        return paths
    ignored = set(result.stdout.split("\0"))
    return [p for p in paths if p not in ignored]


def _json_part(output, start, end):
    """The JSON array in a tool's output, which may be surrounded by lines of
    its own; empty when there is none."""
    first, last = output.find(start), output.rfind(end)
    return output[first:last + 1] if 0 <= first < last else "[]"


def _json_list(output):
    """The JSON array a tool printed, or none when its output holds no
    array."""
    try:
        found = json.loads(_json_part(output, "[", "]"))
    except ValueError:
        return []
    return found if isinstance(found, list) else []


def _ruff_warnings(folder, strict=False, checkout=None):
    """ruff's warnings on the task's Python files, by its default rules and
    isolated from the task's own pyproject.toml or ruff.toml."""
    paths = _sources(folder, (".py",), checkout)
    if not paths:
        return []
    output, code = run_as_agent(
        [RUFF, "--isolated", "check", "--no-cache", "--output-format=json", "--", *paths],
        folder,
        LINT_TIMEOUT,
    )
    if strict and code is None:
        raise LintError(f"ruff timed out: {output.strip()[-1000:]}")
    found = _json_list(output)
    return [
        f"{_relative(folder, item.get('filename'))}: {item.get('code') or 'ruff'} {item.get('message')}"
        for item in found
        if isinstance(item, dict) and item.get("message")
    ]


def _eslint_warnings(folder, strict=False, checkout=None):
    """ESLint's warnings on the task's JavaScript files, by its recommended
    rules."""
    paths = _sources(folder, (".js", ".mjs", ".cjs"), checkout)
    if not paths:
        return []
    output, code = run_as_agent(
        [ESLINT, "--no-config-lookup", "--config", ESLINT_CONFIG, "--format", "json", "--", *paths],
        folder,
        LINT_TIMEOUT,
    )
    if strict and code is None:
        raise LintError(f"ESLint timed out: {output.strip()[-1000:]}")
    found = _json_list(output)
    warnings = []
    for file in found:
        if not isinstance(file, dict):
            continue
        for message in file.get("messages") or []:
            if message.get("message"):
                warnings.append(
                    f"{_relative(folder, file.get('filePath'))}: "
                    f"{message.get('ruleId') or 'eslint'} {message['message']}"
                )
    return warnings


TSC_DIAGNOSTIC = re.compile(
    r"^(?P<path>.+?)\(\d+,\d+\): (?:error|warning) (?P<code>TS\d+): (?P<message>.*)$"
)


def _tsc_warnings(folder, strict=False, checkout=None):
    """tsc's diagnostics on the task's TypeScript project, under --strict and
    without writing anything."""
    paths = _sources(folder, (".ts", ".tsx"), checkout)
    project = os.path.isfile(os.path.join(folder, "tsconfig.json"))
    if not paths and not project:
        return []
    args = [TSC, "--noEmit", "--strict", "--pretty", "false"]
    args += ["-p", "."] if project else paths
    output, code = run_as_agent(args, folder, LINT_TIMEOUT)
    if strict and code is None:
        raise LintError(f"tsc timed out: {output.strip()[-1000:]}")
    warnings = []
    for line in output.splitlines():
        found = TSC_DIAGNOSTIC.match(line.strip())
        if found:
            warnings.append(
                f"{found.group('path')}: {found.group('code')} {found.group('message')}"
            )
    return warnings


def _clippy_warnings(folder, packages=None, strict=False):
    """clippy's warnings on the task's Rust project or only on `packages`, by
    its default lints."""
    if not os.path.isfile(os.path.join(folder, "Cargo.toml")) and not _sources(folder, (".rs",)):
        return []
    args = [CARGO, "clippy", "--message-format=json"]
    for package in packages or []:
        args += ["-p", package]
    output, code = run_as_agent(args, folder, LINT_TIMEOUT, cargo_env(folder))
    if strict and (code is None or code != 0):
        why = "timed out" if code is None else f"exited with code {code}"
        raise LintError(f"cargo clippy {why}: {output.strip()[-1000:]}")
    warnings = []
    for line in output.splitlines():
        line = line.strip()
        if not line.startswith("{"):
            continue
        try:
            event = json.loads(line)
        except ValueError:
            continue
        message = event.get("message") if event.get("reason") == "compiler-message" else None
        if not isinstance(message, dict) or message.get("level") != "warning":
            continue
        spans = message.get("spans") or []
        path = _relative(folder, spans[0].get("file_name")) if spans else "cargo"
        code = (message.get("code") or {}).get("code") or "clippy"
        warnings.append(f"{path}: {code} {message.get('message')}")
    return warnings


def lint_warnings(folder, language=None, packages=None, strict=False, checkout=None):
    """The linter and compiler warnings on what is in the folder, by the
    tasks' pinned rules, as texts without line numbers and sorted. A task
    names its language; without one, every language in the folder counts. A
    repo task passes the packages its test command scores and its checkout in
    the image, whose ignored files are left out; `strict` makes a lint that
    fails or times out an error instead of an empty list."""
    if language == "python":
        return sorted(_ruff_warnings(folder, strict, checkout))
    if language == "rust":
        return sorted(_clippy_warnings(folder, packages, strict))
    if language == "javascript":
        return sorted(_eslint_warnings(folder, strict, checkout))
    if language == "typescript":
        return sorted(
            _eslint_warnings(folder, strict, checkout) + _tsc_warnings(folder, strict, checkout)
        )
    if language is not None:
        return []
    return sorted(
        _ruff_warnings(folder, strict, checkout) + _eslint_warnings(folder, strict, checkout)
        + _tsc_warnings(folder, strict, checkout) + _clippy_warnings(folder, packages, strict)
    )


def added_warnings(before, after):
    """The warnings `after` has beyond `before`, compared as texts without
    line numbers: what a change adds to a repository that warned already."""
    left = Counter(before)
    added = []
    for text in after:
        if left[text] > 0:
            left[text] -= 1
        else:
            added.append(text)
    return added



def score(folder, hidden_test):
    """How many hidden tests pass, out of how many, and their output."""
    try:
        write(folder, "hidden_test.py", hidden_test)
        write(folder, "_codebench_score.py", SCORE_SCRIPT)
        give_to_agent(folder)
    except OSError as e:
        return 0, total_tests(hidden_test), f"The hidden tests could not be put in place: {e}"
    # Its own process group: what the tested code starts ends with it.
    process = subprocess.Popen(
        [PYTHON, "-I", "_codebench_score.py"],
        cwd=folder,
        env=agent_env(dict(os.environ)),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        start_new_session=True,
        **as_agent(),
    )
    try:
        output, errors = process.communicate(timeout=TEST_TIMEOUT)
    except subprocess.TimeoutExpired:
        kill_group(process.pid)
        output, _ = process.communicate()
        return 0, total_tests(hidden_test), (output or "") + f"\nThe tests took longer than {TEST_TIMEOUT} s."
    finally:
        kill_group(process.pid)
    passed, total = 0, total_tests(hidden_test)
    # Only stdout carries the mark; the score script prints it last.
    for line in output.splitlines():
        if line.startswith(SCORE_MARK):
            try:
                result = json.loads(line[len(SCORE_MARK):])
                # Code that does not import counts as one failed test there.
                passed = int(result["passed"])
                total = max(int(result["total"]), total)
            except (ValueError, KeyError, TypeError):
                pass
    shown = "\n".join(l for l in (output + errors).splitlines() if not l.startswith(SCORE_MARK))
    return passed, total, shown[-MAX_OUTPUT_CHARS:]


def total_tests(hidden_test):
    """The number of tests, for code that does not even import."""
    return sum(1 for l in hidden_test.splitlines() if l.strip().startswith("def test_"))


def new_repo_hidden(name):
    """A new-repo task's hidden test files, by path under `hidden/`."""
    root = os.path.join(NEW_REPO_TASKS_DIR, name, "hidden")
    files = {}
    for dirpath, _, names in os.walk(root):
        for file in names:
            full = os.path.join(dirpath, file)
            if file.endswith(".pyc"):
                continue
            with open(full, encoding="utf-8") as f:
                files[os.path.relpath(full, root).replace(os.sep, "/")] = f.read()
    return files


def score_new_repo(name, folder):
    """How many of a new-repo task's hidden pytest tests pass, out of how
    many, and their output."""
    hidden = new_repo_hidden(name)
    try:
        # A folder of our own: nothing the agent left there, no config of its
        # own, so pytest reads only the hidden tests.
        clear_folder(folder, "hidden")
        for path, text in hidden.items():
            write(folder, "hidden/" + path, text)
        write(folder, "hidden/pytest.ini", "[pytest]\n")
        write(folder, "_codebench_pytest.py", PYTEST_SCRIPT)
        give_to_agent(folder)
    except OSError as e:
        return 0, pytest_count(hidden), f"The hidden tests could not be put in place: {e}"
    output, code = run_as_agent(
        [PYTHON, "-I", "_codebench_pytest.py", pytest_path()],
        folder,
        NEW_REPO_TEST_TIMEOUT,
    )
    if code is None:
        output += f"\nThe tests took longer than {limit_text(NEW_REPO_TEST_TIMEOUT)}."
    passed, total = 0, pytest_count(hidden)
    # Only the score line counts, printed last; the tests print their own.
    for line in output.splitlines():
        if line.startswith(SCORE_MARK):
            try:
                result = json.loads(line[len(SCORE_MARK):])
                passed = int(result["passed"])
                total = max(int(result["total"]), total)
            except (ValueError, KeyError, TypeError):
                pass
    shown = "\n".join(l for l in output.splitlines() if not l.startswith(SCORE_MARK))
    return passed, total, shown[-MAX_OUTPUT_CHARS:]


def pytest_count(hidden):
    """The number of tests, for code that does not even import."""
    return sum(
        1
        for text in hidden.values()
        for line in text.splitlines()
        if line.startswith("def test_")
    )


def repo_task(repo):
    """A repo task's test command and lists (see prepare_repo_task.py)."""
    with open(os.path.join(REPO_TASKS_DIR, repo, "task.json"), encoding="utf-8") as f:
        return json.load(f)


def repo_reference(repo):
    """A repo task's reference change, as prepare_repo_task.py left it: the
    range's own change, for the size against the agent's change."""
    try:
        with open(os.path.join(REPO_TASKS_DIR, repo, "reference.diff"), encoding="utf-8") as f:
            return f.read()
    except OSError:
        return ""


def checkout_dir(repo):
    """The repo task's starting tree in the image, root's."""
    return os.path.join(REPO_TASKS_DIR, repo, "checkout")


def copy_checkout(repo, folder):
    """Fills the task folder with a copy of the repo task's checkout, its
    prebuilt target folder included; times stay, so cargo builds on it."""
    source = checkout_dir(repo)
    subprocess.run(["cp", "-a", source + "/.", folder], check=True, capture_output=True, timeout=600)


def cargo_env(folder):
    """cargo's settings for a repo task: a CARGO_HOME of the task's own in its
    target folder (ignored by git, gone with the folder), so nothing an agent
    leaves there reaches the next run, and the build settings the image
    prebuilt with, so its artifacts match."""
    return {
        "CARGO_HOME": os.path.join(folder, TASK_CARGO_HOME),
        "CARGO_TERM_COLOR": "never",
        **CARGO_BUILD_ENV,
    }


def install_kind(task):
    """How a repo task's dependencies were installed: `cargo`, `pip` or
    `npm`. A task names it; without a name, its language picks it."""
    return task.get("install") or INSTALL_BY_LANGUAGE.get(task.get("language") or "")


def venv_env(folder):
    """A pip repo task's venv active, its binaries first: what its tests and
    opencode get."""
    venv = os.path.join(folder, ".venv")
    return {
        "VIRTUAL_ENV": venv,
        "PATH": os.path.join(venv, "bin") + os.pathsep + os.environ.get("PATH", ""),
    }


def python_paths(folder, task):
    """A pip repo task's own import paths in `folder`, where the tests read
    the agent's source rather than the copy installed in the venv."""
    return [os.path.join(folder, path) for path in task.get("pythonpath") or []]


def python_env(folder, task):
    """What a pip repo task's commands get when the agent runs them: its venv
    first, and the project's own import paths."""
    env = venv_env(folder)
    paths = python_paths(folder, task)
    existing = os.environ.get("PYTHONPATH")
    if existing:
        paths.append(existing)
    if paths:
        env["PYTHONPATH"] = os.pathsep.join(paths)
    return env


def node_env(folder):
    """What an npm repo task's tests and opencode get: its own binaries
    first, so `ava` and `npx` find the prepared node_modules."""
    return {
        "PATH": os.path.join(folder, "node_modules", ".bin")
        + os.pathsep
        + os.environ.get("PATH", "")
    }


def repo_env(task, folder):
    """The environment of a repo task's own test tool."""
    kind = install_kind(task)
    if kind == "cargo":
        return cargo_env(folder)
    if kind == "pip":
        return python_env(folder, task)
    if kind == "npm":
        return node_env(folder)
    return {}


def repo_command(task, folder, command):
    """The full argv of a repo task's test command and its environment: cargo
    for Rust, the checkout's own venv for pip (pytest, started isolated with
    the task's import paths added after startup) and its node_modules for npm
    (`ava`)."""
    kind = install_kind(task)
    if kind == "cargo":
        return [CARGO, *command], cargo_env(folder)
    if kind == "pip":
        python = os.path.join(folder, ".venv", "bin", "python")
        env = venv_env(folder)
        paths = python_paths(folder, task)
        if paths:
            env["CODEBENCH_PYTEST_PATHS"] = os.pathsep.join(paths)
        return [python, "-I", "-c", PYTEST_SCORE_SCRIPT, *command], env
    if kind == "npm":
        ava = os.path.join(folder, "node_modules", ".bin", "ava")
        return [ava, *command], node_env(folder)
    raise ValueError(f"unknown install kind {kind!r}")


# The installed dependency folder a repo task's tests read, by install kind.
DEPENDENCY_COPY = {"pip": ".venv", "npm": "node_modules"}


def restore_dependencies(repo, folder):
    """Puts the image's own copy of a pip task's `.venv` or an npm task's
    `node_modules` in place of the agent's, just before the score: the agent
    owns its folder, so a patched `pytest`/`ava` there would decide the score.
    The dependencies come from the checkout under REPO_TASKS_DIR, which the
    agent can not write; their folders are handed to the agent so a tool that
    writes a cache beside itself still runs, while its files stay root's."""
    name = DEPENDENCY_COPY.get(install_kind(repo_task(repo)))
    if name is None:
        return
    source = os.path.join(REPO_TASKS_DIR, repo, "checkout", name)
    target = os.path.join(folder, name)
    if os.path.isdir(target) and not os.path.islink(target):
        shutil.rmtree(target)
    elif os.path.lexists(target):
        os.unlink(target)
    subprocess.run(["cp", "-a", source, target], check=True, capture_output=True, timeout=600)
    give_dirs_to_agent(target)


def run_as_agent(args, folder, timeout, env=None):
    """Runs a command in the task folder as the agent, in a process group of
    its own; its output, its exit code (None when it ran out of time)."""
    merged = dict(os.environ, **(env or {}))
    if REGISTRY.allowed():
        merged.update(registry_env(folder))
    process = subprocess.Popen(
        args,
        cwd=folder,
        env=agent_env(merged),
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
        start_new_session=True,
        **as_agent(),
    )
    try:
        output, _ = process.communicate(timeout=timeout)
        return output, process.returncode
    except subprocess.TimeoutExpired:
        kill_group(process.pid)
        output, _ = process.communicate()
        return output or "", None
    finally:
        kill_group(process.pid)


# git as the agent, without the hooks or settings of anyone else: the folder
# is the agent's, so is what its .git says.
GIT = ["git", "-c", "core.hooksPath=/dev/null", "-c", "core.fsmonitor=false"]
GIT_ENV = {"GIT_CONFIG_NOSYSTEM": "1", "GIT_CONFIG_GLOBAL": os.devnull, "GIT_TERMINAL_PROMPT": "0"}


def repo_diff(repo, folder):
    """The agent's change against the checkout, before the hidden tests are
    laid over it; also what it committed itself."""
    base = repo_task(repo)["base"]
    excludes = [f":(exclude){p}" for p in NOT_IN_DIFF]
    out, code = run_as_agent(GIT + ["add", "-A", "--", "."] + excludes, folder, 120, GIT_ENV)
    if code != 0:
        return f"(no diff: git add failed: {out.strip()[-500:]})"
    # The relay's cargo config is the runner's, also in a checkout whose
    # .gitignore does not name target/ (filelock). Only that file: what the
    # agent writes beside it stays in the diff. Left out of the diff only:
    # git add refuses a pathspec that names an ignored path, as target/ is in
    # most checkouts.
    excludes.append(f":(exclude){RELAY_CONFIG}")
    out, code = run_as_agent(
        GIT + ["diff", "--cached", "--no-color", "--no-ext-diff", "--no-textconv", base, "--", "."] + excludes,
        folder,
        120,
        GIT_ENV,
    )
    if code != 0:
        return f"(no diff: git diff failed: {out.strip()[-500:]})"
    return out


def hidden_files(repo):
    """The task's hidden test files, by path in the checkout."""
    root = os.path.join(REPO_TASKS_DIR, repo, "hidden")
    files = {}
    for dirpath, _, names in os.walk(root):
        for name in names:
            full = os.path.join(dirpath, name)
            with open(full, encoding="utf-8") as f:
                files[os.path.relpath(full, root)] = f.read()
    return files


PYTEST_RESULT = re.compile(
    r"^(?P<name>\S+::.+?) (?P<outcome>PASSED|FAILED|ERROR|SKIPPED|XFAIL|XPASS)\b"
)
AVA_RESULT = re.compile(r"^(?P<status>not ok|ok) \d+ - (?P<title>.*)$")


def pytest_results(output):
    """Each test's outcome in pytest's verbose output, as its node id
    (`tests/test_x.py::test_y[param]`)."""
    results = {}
    for line in output.splitlines():
        found = PYTEST_RESULT.match(line.strip())
        if found:
            results[found.group("name")] = (
                "ok" if found.group("outcome") == "PASSED" else found.group("outcome")
            )
    return results


def _ava_title(line):
    """The test title of one TAP test line, without a trailing SKIP reason."""
    found = AVA_RESULT.match(line)
    if not found:
        return None
    title = found.group("title").strip()
    for marker in (" # SKIP", " # TODO"):
        if marker in title:
            title = title.split(marker, 1)[0].rstrip()
    return title


def ava_results(output):
    """Each test's outcome in ava's TAP output, as the title it prints
    (`file › test`), so tests of one file group together."""
    results = {}
    for line in output.splitlines():
        title = _ava_title(line)
        if title is None:
            continue
        if " # SKIP" in line:
            results[title] = "SKIPPED"
        else:
            results[title] = "ok" if line.startswith("ok ") else "FAILED"
    return results


def parse_repo_results(kind, output):
    """The test outcomes in a repo task's output, by its install kind."""
    if kind == "cargo":
        return cargo_results(output)
    if kind == "pip":
        return pytest_results(output)
    if kind == "npm":
        return ava_results(output)
    return {}


def result_group(name):
    """The file or test binary a result belongs to: cargo's `binary`, pytest's
    test file, ava's file title. A test that passed before stays out when its
    group did not run with the hidden tests over it."""
    if " › " in name:
        return name.split(" › ", 1)[0]
    return name.split("::", 1)[0]


def cargo_results(output):
    """Each test's outcome in cargo test's output, as `<test binary>::<test>`."""
    results = {}
    binary = None
    for line in output.splitlines():
        line = line.strip()
        running = re.match(r"Running .*\((?:.*[/\\])?([^/\\)]+?)(?:-[0-9a-f]{8,})?(?:\.exe)?\)$", line)
        if running:
            binary = running.group(1)
            continue
        doc = re.match(r"Doc-tests (\S+)$", line)
        if doc:
            binary = "doc-" + doc.group(1)
            continue
        test = re.match(r"test (.+?) \.\.\. (ok|FAILED|ignored)", line)
        if test and binary:
            results[f"{binary}::{test.group(1)}"] = test.group(2)
    return results


def shown_output(output, results, counted, kind="cargo"):
    """The test tool's output without the passed tests the score doesn't
    count."""
    passed_others = {k for k, v in results.items() if v == "ok" and k not in counted}
    # cargo names a test by binary and name; only its own name is in the line.
    passed_cargo = {k.split("::", 1)[1] for k in passed_others if "::" in k}
    keep = []
    for line in output.splitlines():
        if kind == "cargo":
            test = re.match(r"test (.+?) \.\.\. ok$", line.strip())
            if test and test.group(1) in passed_cargo:
                continue
        elif kind == "pip":
            found = PYTEST_RESULT.match(line.strip())
            if found and found.group("outcome") == "PASSED" and found.group("name") in passed_others:
                continue
        elif kind == "npm":
            title = _ava_title(line)
            if title in passed_others and line.startswith("ok "):
                continue
        keep.append(line)
    return "\n".join(keep)[-MAX_OUTPUT_CHARS:]


def run_repo_tests(task, folder, command=None):
    """Each test's outcome of a repo task's test command in `folder`, and the
    tool's output; no result when they do not build or cannot be put in
    place."""
    argv, env = repo_command(task, folder, command or task["command"])
    output, code = run_as_agent(argv, folder, REPO_TEST_TIMEOUT, env)
    if code is None:
        output += f"\nThe tests took longer than {limit_text(REPO_TEST_TIMEOUT)}."
    return parse_repo_results(install_kind(task), output), output


def score_repo(repo, folder):
    """How many of the counted tests pass, out of how many, the test tool's
    output and the tests that passed on the checkout and fail now."""
    task = repo_task(repo)
    # The tool that scores comes from the image, not from the agent's folder:
    # a patched pytest or ava there decides nothing.
    restore_dependencies(repo, folder)
    counted = list(task["counted"])
    results, output = repo_results(repo, folder)
    if not results:
        # Nothing ran: it does not build. The compiler's or collection's
        # errors explain why.
        return 0, len(counted), output[-MAX_OUTPUT_CHARS:], []
    passed, total, broken = repo_score(task, results)
    return passed, total, shown_output(output, results, set(counted), install_kind(task)), broken


def repo_results(repo, folder, command=None, spec=None, hidden=True):
    """Each test's outcome with the task's hidden test files laid over the
    folder, as a run is scored, and the test tool's output; no result when
    they do not build or cannot be put in place. `spec` is the task's
    repo.json during image prep, before task.json exists."""
    task = spec or repo_task(repo)
    if hidden:
        try:
            for path, text in hidden_files(repo).items():
                write(folder, path, text)
        except OSError as e:
            return {}, f"The hidden tests could not be put in place: {e}"
    return run_repo_tests(task, folder, command)



def repo_score(task, results):
    """How many of a repo task's counted tests `results` pass, out of how
    many, and the tests that passed on the checkout and fail now."""
    counted = list(task["counted"])
    passed = sum(1 for name in counted if results.get(name) == "ok")
    broken = sorted(
        name for name in task["passing_before"] if name not in counted and results.get(name) != "ok"
    )
    return passed, len(counted), broken


def files_map(value):
    """A task's files from the run body, checked: relative paths only, as
    `write` puts them into the folder."""
    if not isinstance(value, dict):
        raise ValueError(f"bad files {value!r}")
    files = {}
    for path, text in value.items():
        parts = [p for p in str(path).split("/") if p not in ("", ".")]
        if not parts or ".." in parts or str(path).startswith("/"):
            raise ValueError(f"bad path {path!r}")
        files["/".join(parts)] = str(text)
    return files


def refused_packages(value):
    """The package names a task's registry relay refuses, checked: a list of
    non-empty names."""
    if value is None:
        return []
    if not isinstance(value, list):
        raise ValueError(f"bad refused_packages {value!r}")
    names = []
    for name in value:
        if not isinstance(name, str) or not name.strip():
            raise ValueError(f"bad refused package {name!r}")
        names.append(name.strip())
    return names


def task_spec(t, timeout):
    """A task of the proxy's run body, checked."""
    kind = str(t.get("kind") or "files")
    registry = t.get("registry", False)
    if not isinstance(registry, bool):
        raise ValueError(f"bad registry marker {registry!r}")
    spec = {
        "name": str(t["name"]),
        "title": str(t.get("title") or t["name"]),
        "kind": kind,
        "files": files_map(t["files"]),
        "timeout": int(t.get("timeout_secs") or timeout),
        # The task's language picks its linters; without one, every language
        # found in the folder counts. A repo task's own file names it.
        "language": t.get("language"),
        # Only a task the run body marks may use the registry relay, and it
        # names the packages the relay refuses.
        "registry": registry,
        "refused_packages": refused_packages(t.get("refused_packages")),
    }
    if spec["language"] is not None:
        spec["language"] = str(spec["language"])
        if spec["language"] not in ("python", "rust", "typescript", "javascript"):
            raise ValueError(f"unknown language {spec['language']!r}")
    if kind == "files":
        spec["hidden_test"] = str(t["hidden_test"])
        # The reference solution the proxy sends with the task, for the size
        # and the diff; a task without one reports none.
        spec["reference"] = files_map(t.get("reference") or {})
    elif kind == "repo":
        spec["repo"] = str(t["repo"])
        if not spec["repo"] or "/" in spec["repo"] or spec["repo"].startswith("."):
            raise ValueError(f"bad repo task name {spec['repo']!r}")
        if not os.path.isfile(os.path.join(REPO_TASKS_DIR, spec["repo"], "task.json")):
            raise ValueError(f"this image has no repo task {spec['repo']!r}")
    elif kind == "new-repo":
        spec["repo"] = str(t["repo"])
        if not spec["repo"] or "/" in spec["repo"] or spec["repo"].startswith("."):
            raise ValueError(f"bad new-repo task name {spec['repo']!r}")
        if not os.path.isdir(os.path.join(NEW_REPO_TASKS_DIR, spec["repo"], "hidden")):
            raise ValueError(f"this image has no new-repo task {spec['repo']!r}")
        spec["reference"] = files_map(t.get("reference") or {})
    else:
        raise ValueError(f"unknown kind of task {kind!r}")
    return spec


def run_context(value):
    """The model's context from the proxy's run body, checked: a positive
    whole number, or None when the proxy did not know it."""
    if value is None:
        return None
    if isinstance(value, bool) or not isinstance(value, int) or value <= 0:
        raise ValueError(f"bad context {value!r}")
    return value


class Runner:
    def __init__(self):
        self.lock = threading.Lock()
        self.run = None
        self.next_id = 1

    def start(self, body):
        try:
            model = str(body["model"])
            api_key = str(body["api_key"])
            # The run's limit is the default for tasks without one of their own.
            timeout = int(body.get("timeout_secs") or DEFAULT_TIMEOUT)
            tasks = [task_spec(t, timeout) for t in body["tasks"]]
            context = run_context(body.get("context"))
            # The extended suite's own instruction for the model, if any.
            extra_prompt = str(body.get("prompt") or "").strip()
            if len(extra_prompt) > 2000:
                raise ValueError("the prompt is too long")
        except (KeyError, TypeError, ValueError, AttributeError) as e:
            return 400, {"reason": f"bad run: {e}"}
        if not tasks or not model or "/" in model:
            return 400, {"reason": "bad run: no tasks or no model"}
        reason = problem()
        if reason:
            return 503, {"reason": reason}
        with self.lock:
            if self.run is not None and self.run.view()["state"] == "running":
                return 409, {"reason": "A code benchmark is running already."}
            run = Run(self.next_id, model, api_key, tasks, context, extra_prompt)
            self.next_id += 1
            self.run = run
        threading.Thread(target=run.work, daemon=True).start()
        return 202, run.view()


RUNNER = Runner()


# The shape of a package's name within one relay path segment, and the names
# crates.io and PyPI compare: PyPI's archives carry the project before the
# version, crates.io is lowercase.
NAME = re.compile(r"^[A-Za-z0-9][A-Za-z0-9._+~-]*$")
CRATE = re.compile(r"^[a-z0-9][a-z0-9_-]*$")
PYPI_ARCHIVE = re.compile(r"\.(?:whl|tar\.gz|tar\.bz2|tar\.xz|tgz|zip|egg)(?:\.metadata)?$")
PYPI_VERSIONED = re.compile(r"^(.+?)-\d")


def segment(raw):
    """One relay path segment, percent-decoded; None when it is empty, a dot
    segment, or an encoded slash (which would make one segment two)."""
    text = unquote(raw)
    if text in ("", ".", "..") or "/" in text or "\\" in text or "%" in text:
        return None
    return text


def pypi_project(filename):
    """The project a PyPI file belongs to, from its file name: the name before
    the version. None for a file that is no package archive."""
    if not PYPI_ARCHIVE.search(filename):
        return None
    found = PYPI_VERSIONED.match(filename)
    if found is None:
        return None
    project = found.group(1)
    return project if NAME.match(project) else None


def npm_name(rest):
    """The package npm path segments name: `name`, `@scope/name`, or the
    `@scope%2fname` npm's client sends for a scoped packument. None for
    anything else; the scope separator is the only encoded slash allowed."""
    if len(rest) == 1:
        decoded = unquote(rest[0])
        if "/" in decoded:
            parts = decoded.split("/")
            if len(parts) != 2:
                return None
            rest = parts
    parts = [segment(part) for part in rest]
    if any(part is None for part in parts):
        return None
    if len(parts) == 1 and NAME.match(parts[0]):
        return parts[0]
    if (
        len(parts) == 2
        and parts[0].startswith("@")
        and NAME.match(parts[0][1:])
        and NAME.match(parts[1])
    ):
        return parts[0] + "/" + parts[1]
    return None


def crates_index_prefix(name):
    """The folders crates.io's sparse index puts a lowercased crate name in."""
    if len(name) == 1:
        return ["1"]
    if len(name) == 2:
        return ["2"]
    if len(name) == 3:
        return ["3", name[0]]
    return [name[:2], name[2:4]]


def registry_route(path):
    """The upstream URL, the registry kind and the package name of a registry
    relay path; (None, None, None) when the path is not that registry's
    canonical shape. Every segment is percent-decoded first, and an empty, `.`
    or `..` segment or an encoded slash is refused here, before any upstream
    call. The package name comes from the normalised path, and a file, tarball
    or download path maps back to its project, so a task's own package is
    refused wherever it is asked for. The upstream comes from the
    configuration above, never from the request."""
    trailing = path.endswith("/")
    raw = path.split("/")[1:]
    if raw and not raw[-1]:
        raw = raw[:-1]
    if not raw or any(part == "" for part in raw):
        return None, None, None
    prefix, rest = raw[0], raw[1:]

    if prefix == "simple":
        # PyPI's simple index: one project page, with its trailing slash.
        name = segment(rest[0]) if len(rest) == 1 and trailing else None
        if name is None:
            return None, None, None
        return PYPI_URL + "/simple/" + name + "/", "pypi", name

    if prefix == "files":
        # PyPI's files live under /packages, and the file name names the
        # project it belongs to.
        names = [segment(part) for part in rest]
        if len(names) < 2 or names[0] != "packages" or any(n is None for n in names):
            return None, None, None
        project = pypi_project(names[-1])
        if project is None:
            return None, None, None
        return PYPI_FILES_URL + "/" + "/".join(names), "pypi-file", project

    if prefix == "npm":
        if trailing:
            return None, None, None
        if "-" in rest:
            # A tarball: the package is every segment before `/-/`, and the
            # file is that package's own tarball.
            cut = rest.index("-")
            if cut == 0 or cut != len(rest) - 2 or rest.count("-") != 1:
                return None, None, None
            name = npm_name(rest[:cut])
            filename = segment(rest[cut + 1])
            if name is None or filename is None:
                return None, None, None
            last = name.rsplit("/", 1)[-1]
            if not filename.endswith(".tgz") or not filename.startswith(last + "-"):
                return None, None, None
            return NPM_URL + "/" + name + "/-/" + filename, "npm", name
        name = npm_name(rest)
        if name is None:
            return None, None, None
        return NPM_URL + "/" + name, "npm", name

    if prefix == "index":
        # crates.io's sparse index: config.json, or a crate at exactly the
        # folders its lowercased name hashes to.
        if rest == ["config.json"] and not trailing:
            return CRATES_INDEX_URL + "/config.json", "crates-index", ""
        name = segment(rest[-1]) if rest and not trailing else None
        if name is None:
            return None, None, None
        lowered = name.lower()
        if not CRATE.match(lowered) or rest[:-1] != crates_index_prefix(lowered):
            return None, None, None
        return CRATES_INDEX_URL + "/" + "/".join(rest), "crates-index", lowered

    if prefix == "crates":
        # crates.io's download: one crate's own archive, named after it.
        if trailing or len(rest) != 2:
            return None, None, None
        name, filename = segment(rest[0]), segment(rest[1])
        if (
            name is None
            or filename is None
            or not CRATE.match(name.lower())
            or not filename.startswith(name + "-")
            or not re.match(r"^.+-[0-9].*\.crate$", filename)
        ):
            return None, None, None
        return CRATES_DOWNLOAD_URL + "/" + name + "/" + filename, "crates-download", name.lower()

    return None, None, None


def rewrite_registry(kind, text):
    """`text` with the registries' file and tarball URLs pointing back at the
    relay. The public URLs are rewritten too, since a test's fake registry
    answers with the real ones."""
    base = f"http://{REGISTRY_ADDR}"
    if kind == "pypi":
        pairs = [(PYPI_FILES_URL, base + "/files"), ("https://files.pythonhosted.org", base + "/files")]
    elif kind == "npm":
        pairs = [(NPM_URL, base + "/npm"), ("https://registry.npmjs.org", base + "/npm")]
    elif kind == "crates-index":
        pairs = [
            (CRATES_DOWNLOAD_URL, base + "/crates"),
            ("https://static.crates.io/crates", base + "/crates"),
        ]
    else:
        return text
    for old, new in pairs:
        if old and old != new:
            text = text.replace(old, new)
    return text


def textual(content_type):
    """Whether an answer may carry registry URLs to rewrite."""
    content_type = (content_type or "").lower()
    return any(word in content_type for word in ("text/", "json", "html", "xml"))


class RegistryDeadline(Exception):
    """A registry fetch ran out of its total wall-clock time."""


def registry_deadline_text():
    return f"The registry upstream did not answer within {REGISTRY_DEADLINE:g} seconds."


class RegistryTooLarge(Exception):
    """A registry answer is larger than the relay forwards."""


class RegistryRelay(BaseHTTPRequestHandler):
    """Mirrors PyPI, npm and crates.io over plain HTTP for an extended task's
    pip, npm and cargo. It fetches from the fixed registries above over HTTPS
    and rewrites their file and tarball URLs to itself. A task the run body did
    not mark, a path outside its registry's canonical shape and a package its
    task refuses get 403 or 404 and no upstream call; over the request cap it
    answers 503. Every fetch has a total wall-clock deadline, and a body that
    needs no rewriting is streamed in chunks."""

    def registry(self):
        if not REGISTRY.allowed():
            self.plain(
                403,
                "The registry relay is only available in extended code benchmark tasks.\n",
            )
            return
        split = urlsplit(self.path)
        target, kind, package = registry_route(split.path)
        if target is None:
            self.plain(404, "not found\n")
            return
        if package and REGISTRY.refuses(kind, package):
            self.plain(
                403, f'The package "{package}" is not available in this benchmark.\n'
            )
            return
        if not REGISTRY_SLOTS.acquire(blocking=False):
            self.plain(
                503, "The registry relay has too many requests at once; try again.\n"
            )
            return
        try:
            self.fetch(target, split.query, kind)
        finally:
            REGISTRY_SLOTS.release()

    def fetch(self, target, query, kind):
        if query:
            target += "?" + query
        url = urlsplit(target)
        conn_class = (
            http.client.HTTPSConnection if url.scheme == "https" else http.client.HTTPConnection
        )
        deadline = time.monotonic() + REGISTRY_DEADLINE
        conn = None
        # A body the relay rewrites is read whole; everything else is passed
        # on in chunks as it arrives. A HEAD on a rewritten body needs it too:
        # only its length changes.
        rewrite = kind in ("pypi", "npm", "crates-index")
        method = "GET" if rewrite and self.command == "HEAD" else self.command
        sent = False
        try:
            conn = conn_class(url.hostname, url.port, timeout=self.left(deadline))
            path = url.path or "/"
            if url.query:
                path += "?" + url.query
            # Range is not passed on: the relay serves whole objects, so no
            # partial answer and no Content-Range reaches a client.
            conn.request(
                method, path, headers={"Accept": self.headers.get("accept") or "*/*"}
            )
            # http.client drops `conn.sock` for a close-delimited answer, so
            # keep the socket itself for the deadline's read timeouts.
            sock = conn.sock
            resp = conn.getresponse()
            content_type = resp.getheader("content-type") or "application/octet-stream"
            if rewrite and textual(content_type):
                data = b"".join(self.chunks(resp, sock, deadline))
                data = rewrite_registry(kind, data.decode("utf-8", "replace")).encode()
                self.answer(resp, content_type, str(len(data)))
                sent = True
                if self.command != "HEAD":
                    self.wfile.write(data)
                return
            if self.command == "HEAD":
                # A HEAD gets the upstream's own length, with no body read.
                length = resp.getheader("content-length")
                self.answer(resp, content_type, length)
                sent = True
                return
            self.answer(resp, content_type, resp.getheader("content-length"))
            sent = True
            for chunk in self.chunks(resp, sock, deadline):
                self.wfile.write(chunk)
        except RegistryDeadline:
            if not sent:
                self.plain(504, registry_deadline_text() + "\n")
        except RegistryTooLarge:
            if not sent:
                self.plain(
                    502, f"The registry answer is larger than {REGISTRY_MAX_BYTES} bytes.\n"
                )
        except OSError as e:
            if not sent:
                if time.monotonic() >= deadline:
                    self.plain(504, registry_deadline_text() + "\n")
                else:
                    self.plain(502, f"The registry upstream does not answer: {e}\n")
        finally:
            if conn is not None:
                conn.close()

    def left(self, deadline):
        """What one socket operation may take: the per-operation limit, cut
        short by what is left of the fetch's deadline."""
        left = deadline - time.monotonic()
        if left <= 0:
            raise RegistryDeadline()
        return min(REGISTRY_TIMEOUT, left)

    def chunks(self, resp, sock, deadline):
        """The upstream's body in chunks as it arrives; stops at the fetch's
        deadline or when the answer outgrows the relay's cap."""
        total = 0
        while True:
            # A closed response has let its socket go already.
            if sock is not None and not resp.isclosed():
                sock.settimeout(self.left(deadline))
            try:
                chunk = resp.read1(REGISTRY_CHUNK)
            except TimeoutError as e:
                if time.monotonic() >= deadline:
                    raise RegistryDeadline() from e
                raise
            if not chunk:
                return
            total += len(chunk)
            if total > REGISTRY_MAX_BYTES:
                raise RegistryTooLarge()
            yield chunk

    def answer(self, resp, content_type, length):
        self.send_response(resp.status, resp.reason)
        self.send_header("content-type", content_type)
        if length is not None:
            self.send_header("content-length", str(length))
        for name in ("etag", "last-modified"):
            value = resp.getheader(name)
            if value:
                self.send_header(name, value)
        self.end_headers()

    def plain(self, code, text):
        data = text.encode()
        self.send_response(code)
        self.send_header("content-type", "text/plain; charset=utf-8")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        if self.command != "HEAD":
            self.wfile.write(data)

    do_GET = do_HEAD = registry

    def log_message(self, fmt, *args):
        pass


class Relay(BaseHTTPRequestHandler):
    """Passes opencode's requests to the proxy's OpenAI endpoint (/v1) and
    nothing else, streaming the answer."""

    def relay(self):
        if not self.path.startswith("/v1/"):
            self.send_error(403, "only /v1 is relayed")
            return
        length = int(self.headers.get("content-length") or 0)
        body = self.rfile.read(length) if length else None
        url = urlsplit(PROXY_URL)
        conn_class = http.client.HTTPSConnection if url.scheme == "https" else http.client.HTTPConnection
        conn = conn_class(url.hostname, url.port, timeout=DEFAULT_TIMEOUT)
        headers = {
            k: v for k, v in self.headers.items() if k.lower() not in ("host", "connection", "content-length")
        }
        try:
            conn.request(self.command, url.path.rstrip("/") + self.path, body=body, headers=headers)
            resp = conn.getresponse()
        except OSError as e:
            self.send_error(502, f"proxy unreachable: {e}")
            return
        # HTTP/1.0: the answer ends when the connection closes, so a stream
        # passes through as it comes.
        self.send_response(resp.status, resp.reason)
        for k, v in resp.getheaders():
            if k.lower() not in ("transfer-encoding", "connection", "content-length"):
                self.send_header(k, v)
        self.end_headers()
        try:
            while chunk := resp.read1(64 * 1024):
                self.wfile.write(chunk)
                self.wfile.flush()
        except OSError:
            pass
        finally:
            conn.close()

    do_GET = do_POST = relay

    def log_message(self, fmt, *args):
        pass


def serve_relay():
    host, _, port = RELAY_ADDR.rpartition(":")
    server = ThreadingHTTPServer((host, int(port)), Relay)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


def serve_registry():
    host, _, port = REGISTRY_ADDR.rpartition(":")
    server = ThreadingHTTPServer((host, int(port)), RegistryRelay)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    return server


class Handler(BaseHTTPRequestHandler):
    def answer(self, code, body):
        data = json.dumps(body).encode()
        self.send_response(code)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_GET(self):
        if self.path == "/health":
            self.answer(200, {"opencode": opencode_version(), "problem": problem()})
        elif self.path == "/runs/current":
            run = RUNNER.run
            if run is None:
                self.answer(404, {"reason": "No run yet."})
            else:
                self.answer(200, run.view())
        else:
            self.answer(404, {"reason": "not found"})

    def do_POST(self):
        length = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(length) if length else b""
        if self.path == "/runs":
            try:
                body = json.loads(raw or b"{}")
            except ValueError:
                self.answer(400, {"reason": "bad JSON"})
                return
            code, answer = RUNNER.start(body)
            self.answer(code, answer)
        elif self.path == "/runs/current/cancel":
            run = RUNNER.run
            if run is not None and run.cancel():
                self.answer(202, run.view())
            else:
                self.answer(409, {"reason": "No code benchmark is running."})
        else:
            self.answer(404, {"reason": "not found"})

    def log_message(self, fmt, *args):
        sys.stderr.write("code-bench: " + (fmt % args) + "\n")


def main():
    global PROBLEM
    PROBLEM = set_firewall()
    if PROBLEM:
        sys.stderr.write(f"code-bench: {PROBLEM}\n")
    serve_relay()
    serve_registry()
    host, _, port = LISTEN.rpartition(":")
    server = ThreadingHTTPServer((host or "0.0.0.0", int(port)), Handler)
    sys.stderr.write(f"code-bench: listening on {LISTEN}, proxy at {PROXY_URL}\n")
    server.serve_forever()


if __name__ == "__main__":
    main()
