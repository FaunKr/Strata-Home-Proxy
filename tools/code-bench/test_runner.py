"""The runner against a fake opencode: tasks, scores, stats, limits."""

import contextlib
import io
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock
import urllib.error
import urllib.request
from http import client
from http.server import ThreadingHTTPServer
from pathlib import Path
from threading import Thread, Event

HERE = Path(__file__).parent
os.environ["WORK_DIR"] = tempfile.mkdtemp()
# Like /tmp in the image: the agent reaches its task folders.
os.chmod(os.environ["WORK_DIR"], 0o755)
# Like opencode in the image, where the agent can run it; the checkout may
# sit under a home folder the agent can't enter (CI's runner).
_bin = tempfile.mkdtemp()
os.chmod(_bin, 0o755)
os.environ["OPENCODE_BIN"] = shutil.copy(HERE / "testdata" / "fake-opencode", _bin)
os.environ["CARGO_BIN"] = shutil.copy(HERE / "testdata" / "fake-cargo", _bin)
os.environ["RUFF_BIN"] = shutil.copy(HERE / "testdata" / "fake-ruff", _bin)
os.environ["ESLINT_BIN"] = shutil.copy(HERE / "testdata" / "fake-eslint", _bin)
os.environ["TSC_BIN"] = shutil.copy(HERE / "testdata" / "fake-tsc", _bin)
os.environ["REPO_TASKS_DIR"] = tempfile.mkdtemp()
os.environ["NEW_REPO_TASKS_DIR"] = tempfile.mkdtemp()
sys.path.insert(0, str(HERE))
import prepare_repo_task  # noqa: E402
import runner  # noqa: E402

TASK = {
    "name": "double",
    "title": "Double",
    "files": {"TASK.md": "Write double.py with double(n).\n"},
    "hidden_test": (
        "import unittest\nfrom double import double\n\n"
        "class T(unittest.TestCase):\n"
        "    def test_two(self):\n        self.assertEqual(double(2), 4)\n\n"
        "    def test_zero(self):\n        self.assertEqual(double(0), 0)\n"
    ),
}


# What pytest's verbose output says for a pip repo task: node ids, and a
# skipped test that did not pass.
FAKE_PYTEST_OUTPUT = (
    "tests/test_feature.py::test_old PASSED [ 25%]\n"
    "tests/test_feature.py::test_new[async] FAILED [ 50%]\n"
    "tests/test_feature.py::test_new[soft] PASSED [ 75%]\n"
    "tests/test_other.py::test_skipped SKIPPED [100%]\n"
)

# What ava's TAP output says for an npm repo task: file and title, and a
# skipped test that did not pass.
FAKE_AVA_OUTPUT = (
    "TAP version 13\n"
    "1..4\n"
    "ok 1 - retry › old test\n"
    "not ok 2 - retry-options › beforeRetry changes fetch\n"
    "ok 3 - retry-options › beforeRetry can skip # SKIP not here\n"
    "not ok 4 - hooks › beforeRetry fails\n"
)


def make_repo_task(name="adder"):
    """A repo task as prepare_repo_task.py leaves it, for the fake cargo: a
    checkout with one commit that warns already, the feature's test file, the
    test lists and the feature's own change as the reference."""
    root = Path(os.environ["REPO_TASKS_DIR"], name)
    checkout = root / "checkout"
    (checkout / "src").mkdir(parents=True)
    (checkout / "tests").mkdir()
    (checkout / "src" / "lib.txt").write_text("base\nWARN old warning\n")
    (checkout / "Cargo.toml").write_text("[package]\nname = \"adder\"\n")
    # The fake opencode's own record of its arguments is no change of the task.
    (checkout / ".gitignore").write_text("/target\nfake-args.json\n")
    (checkout / "target").mkdir()
    (checkout / "target" / "built").write_text("prebuilt\n")
    git = ["git", "-C", str(checkout), "-c", "user.name=t", "-c", "user.email=t@t"]
    subprocess.run(git + ["init", "-q"], check=True)
    subprocess.run(git + ["add", "-A"], check=True)
    subprocess.run(git + ["commit", "-q", "-m", "snapshot"], check=True)
    base = subprocess.run(git + ["rev-parse", "HEAD"], check=True, capture_output=True, text=True).stdout.strip()
    (root / "hidden" / "tests").mkdir(parents=True)
    (root / "hidden" / "tests" / "adder.rs").write_text("// the feature's tests\n")
    # The test harness the binary runs: no part of the change, but what the
    # agent can rewrite to make only passing tests run.
    (root / "hidden" / "tests" / "main.rs").write_text("// the repo's test harness\n")
    (root / "task.json").write_text(json.dumps({
        "base": base,
        "command": ["test", "--offline"],
        "language": "rust",
        "counted": ["adder_tests::adds", "adder_tests::subtracts"],
        "passing_before": ["adder::old", "adder::other_old", "doc-adder::src/lib.rs - add (line 3)"],
        # What the checkout warned before the change; a change's warnings are
        # only those beyond these, compared as texts.
        "warnings": ["src/lib.txt: clippy::needless_return old warning"],
    }))
    # The feature's own change: what full marks and the reference look like.
    # Its test and lock changes do not count towards the size.
    (root / "reference.diff").write_text(
        "diff --git a/src/lib.txt b/src/lib.txt\n"
        "--- a/src/lib.txt\n"
        "+++ b/src/lib.txt\n"
        "@@ -1,2 +1,3 @@\n"
        "-base\n"
        "-WARN old warning\n"
        "+adds\n"
        "+subtracts\n"
        "+WARN new warning\n"
        "diff --git a/tests/adder.rs b/tests/adder.rs\n"
        "--- /dev/null\n"
        "+++ b/tests/adder.rs\n"
        "@@ -0,0 +1 @@\n"
        "+// the feature's tests\n"
        "diff --git a/Cargo.lock b/Cargo.lock\n"
        "--- a/Cargo.lock\n"
        "+++ b/Cargo.lock\n"
        "@@ -1 +1 @@\n"
        "-old\n"
        "+new\n"
    )
    return checkout


REPO_CHECKOUT = make_repo_task()
REPO_TASK = {"name": "adder", "title": "Adder", "kind": "repo", "repo": "adder", "files": {"TASK.md": "Add adds and subtracts.\n"}}


# What pytest's output says when the tool itself is replaced to pass
# everything: what a patched tool in the venv would forge.
FAKE_PYTEST_ALL_PASS = "tests/test_feature.py::test_new[async] PASSED [100%]\n"

# What ava's output says when the tool itself is replaced to pass everything.
FAKE_AVA_ALL_PASS = (
    "TAP version 13\n1..1\nok 1 - retry-options › beforeRetry changes fetch\n"
)


def fake_pytest_module():
    """The checkout venv's pytest: prints a pytest run's output, as the real
    tool would, and returns its exit code."""
    return (
        "import sys\n"
        "\n"
        "def main(args=None):\n"
        f"    sys.stdout.write({FAKE_PYTEST_OUTPUT!r})\n"
        "    return 0\n"
    )


def make_venv(folder):
    """A venv as `python -m venv` leaves one, without pip: its interpreter is
    the test's own, and its pyvenv.cfg makes the folder the prefix. Returns
    the site-packages folder, where the checkout's pytest goes."""
    version = f"python{sys.version_info.major}.{sys.version_info.minor}"
    site = Path(folder, "lib", version, "site-packages")
    Path(folder, "bin").mkdir(parents=True)
    site.mkdir(parents=True)
    Path(folder, "bin", "python").symlink_to(sys.executable)
    Path(folder, "pyvenv.cfg").write_text(
        f"home = {os.path.dirname(sys.executable)}\n"
        "include-system-site-packages = false\n"
        f"version = {sys.version.split()[0]}\n"
        f"executable = {sys.executable}\n"
    )
    return site


def make_pip_task(name="pyadder"):
    """A pip repo task as prepare_repo_task.py leaves it, with a venv: the
    checkout, its pytest and the counted test the checkout fails."""
    root = Path(os.environ["REPO_TASKS_DIR"], name)
    checkout = root / "checkout"
    (checkout / "src").mkdir(parents=True)
    (checkout / "tests").mkdir()
    (checkout / "src" / "adder.py").write_text("def add(a, b):\n    return a + b\n")
    (checkout / "tests" / "test_feature.py").write_text("from adder import add\n")
    (checkout / "pyproject.toml").write_text("[project]\nname = \"adder\"\n")
    site = make_venv(checkout / ".venv")
    (site / "pytest.py").write_text(fake_pytest_module())
    (root / "task.json").write_text(json.dumps({
        "base": "0" * 40,
        "command": ["tests/test_feature.py"],
        "language": "python",
        "install": "pip",
        "pythonpath": ["src"],
        "counted": ["tests/test_feature.py::test_new[async]"],
        "passing_before": [],
    }))
    return checkout


def make_npm_task(name="tsadder"):
    """An npm repo task as prepare_repo_task.py leaves it: the checkout with
    an ava of its own and the counted test the checkout fails."""
    root = Path(os.environ["REPO_TASKS_DIR"], name)
    checkout = root / "checkout"
    (checkout / "source").mkdir(parents=True)
    (checkout / "source" / "index.ts").write_text("export const answer = 42;\n")
    ava = checkout / "node_modules" / ".bin" / "ava"
    ava.parent.mkdir(parents=True)
    ava.write_text(f"#!/bin/sh\ncat <<'TAP'\n{FAKE_AVA_OUTPUT}TAP\n")
    ava.chmod(0o755)
    (root / "task.json").write_text(json.dumps({
        "base": "0" * 40,
        "command": ["--tap", "test/*.ts"],
        "language": "typescript",
        "install": "npm",
        "counted": ["retry-options › beforeRetry changes fetch"],
        "passing_before": [],
    }))
    return checkout


# The two selftest checkouts, made once for the tests that score a copy of
# them, as a run's folder is made.
make_pip_task()
make_npm_task()


def make_new_repo_task(name="answer"):
    """A new-repo task as prepare_new_repo_task.py leaves it: hidden pytest
    tests under `hidden/`, checked black-box after opencode."""
    root = Path(os.environ["NEW_REPO_TASKS_DIR"], name)
    (root / "hidden").mkdir(parents=True)
    (root / "hidden" / "test_answer.py").write_text(
        "import os\n\n"
        "def test_the_answer_file_is_there():\n"
        "    assert os.path.isfile('solution.py')\n\n"
        "def test_the_answer_is_42():\n"
        "    scope = {}\n"
        "    exec(open('solution.py', encoding='utf-8').read(), scope)\n"
        "    assert scope['answer']() == 42\n"
    )
    return {
        "name": name,
        "title": "Answer",
        "kind": "new-repo",
        "repo": name,
        "files": {"TASK.md": "Write solution.py with answer().\n"},
    }


NEW_REPO_TASK = make_new_repo_task()


def fake_server(status, body):
    """A server that answers every GET with status and body; its URL."""

    class Answer(runner.BaseHTTPRequestHandler):
        def do_GET(self):
            self.send_response(status)
            self.send_header("content-length", str(len(body)))
            self.end_headers()
            self.wfile.write(body)

        def log_message(self, *args):
            pass

    server = ThreadingHTTPServer(("127.0.0.1", 0), Answer)
    Thread(target=server.serve_forever, daemon=True).start()
    return server, f"http://127.0.0.1:{server.server_port}"


class RunnerTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.server = ThreadingHTTPServer(("127.0.0.1", 0), runner.Handler)
        cls.url = f"http://127.0.0.1:{cls.server.server_port}"
        Thread(target=cls.server.serve_forever, daemon=True).start()
        # The proxy's sign-in page, as the runner checks PROXY_URL with it.
        cls.proxy, runner.PROXY_URL = fake_server(200, b"<html><title>Strata Proxy</title></html>")
        # The upstream registries, in one fake server, and the relay in front.
        cls.fake_registry = subprocess.Popen(
            [sys.executable, "-I", str(HERE / "testdata" / "fake-registry")],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        fake = f"http://127.0.0.1:{int(cls.fake_registry.stdout.readline().strip())}"
        cls.fake_url = fake
        cls.fake_port = int(fake.rsplit(":", 1)[1])
        # PyPI is the fake's root; the other registries sit under the same
        # prefixes the relay serves.
        runner.PYPI_URL = fake
        runner.PYPI_FILES_URL = fake + "/files"
        runner.NPM_URL = fake + "/npm"
        runner.CRATES_INDEX_URL = fake + "/index"
        runner.CRATES_DOWNLOAD_URL = fake + "/crates"
        cls.registry = ThreadingHTTPServer(("127.0.0.1", 0), runner.RegistryRelay)
        cls.registry_url = f"http://127.0.0.1:{cls.registry.server_port}"
        runner.REGISTRY_ADDR = f"127.0.0.1:{cls.registry.server_port}"
        Thread(target=cls.registry.serve_forever, daemon=True).start()

    @classmethod
    def tearDownClass(cls):
        cls.server.shutdown()
        cls.proxy.shutdown()
        cls.registry.shutdown()
        cls.fake_registry.terminate()
        cls.fake_registry.wait(timeout=10)

    def setUp(self):
        os.environ.pop("FAKE_MODE", None)
        os.environ.pop("FAKE_SOLUTION", None)
        os.environ.pop("FAKE_FILES", None)
        os.environ.pop("FAKE_LINES", None)
        os.environ.pop("FAKE_LARGE_FILES", None)

    def call(self, method, path, body=None):
        data = None if body is None else json.dumps(body).encode()
        req = urllib.request.Request(self.url + path, data=data, method=method)
        try:
            with urllib.request.urlopen(req) as resp:
                return resp.status, json.load(resp)
        except urllib.error.HTTPError as e:
            return e.code, json.load(e)

    def registry_response(self, path, headers=None, method="GET", timeout=None):
        req = urllib.request.Request(
            self.registry_url + path, headers=headers or {}, method=method
        )
        try:
            with urllib.request.urlopen(req, timeout=timeout) as resp:
                return resp.status, resp.headers, resp.read()
        except urllib.error.HTTPError as e:
            return e.code, e.headers, e.read()

    def registry_get(self, path):
        code, _, body = self.registry_response(path)
        return code, body

    def assert_refused_shape(self, path):
        runner.REGISTRY.begin(True, [])
        try:
            code, _, body = self.registry_response(path)
        finally:
            runner.REGISTRY.end()
        self.assertEqual(code, 404, f"{path}: {body!r}")

    def run_tasks(self, tasks, timeout=60, **extra):
        code, run = self.call(
            "POST",
            "/runs",
            dict({"model": "IQ3_XXS", "api_key": "shp_k", "tasks": tasks, "timeout_secs": timeout}, **extra),
        )
        self.assertEqual(code, 202, run)
        return self.wait()

    def wait(self):
        for _ in range(400):
            code, run = self.call("GET", "/runs/current")
            if run["state"] != "running":
                return run
            time.sleep(0.025)
        self.fail(f"run did not end: {run}")

    def test_health_names_the_opencode_version(self):
        self.assertEqual(self.call("GET", "/health"), (200, {"opencode": "1.19.3", "problem": None}))

    def test_without_its_firewall_the_runner_refuses_runs(self):
        runner.PROBLEM = "no firewall"
        try:
            self.assertEqual(self.call("GET", "/health")[1]["problem"], "no firewall")
            code, answer = self.call(
                "POST", "/runs", {"model": "IQ3_XXS", "api_key": "shp_k", "tasks": [TASK]}
            )
            self.assertEqual((code, answer["reason"]), (503, "no firewall"))
        finally:
            runner.PROBLEM = None

    def test_another_service_at_proxy_url_is_a_problem(self):
        other, url = fake_server(404, b'{"detail":"Not Found"}')
        proxy_url, runner.PROXY_URL = runner.PROXY_URL, url
        try:
            problem = self.call("GET", "/health")[1]["problem"]
            code, answer = self.call(
                "POST", "/runs", {"model": "IQ3_XXS", "api_key": "shp_k", "tasks": [TASK]}
            )
        finally:
            runner.PROXY_URL = proxy_url
            other.shutdown()
        self.assertIn("not as the Strata proxy", problem)
        self.assertIn('{"detail":"Not Found"}', problem)
        self.assertEqual((code, answer["reason"]), (503, problem))

    def test_no_answer_at_proxy_url_is_a_problem(self):
        proxy_url, runner.PROXY_URL = runner.PROXY_URL, "http://127.0.0.1:9"
        try:
            problem = self.call("GET", "/health")[1]["problem"]
        finally:
            runner.PROXY_URL = proxy_url
        self.assertIn("does not answer", problem)

    def test_the_firewall_lets_the_agent_reach_the_relay_dns_and_loopback_only(self):
        rules = [
            " ".join(r)
            for r in runner.firewall_rules(1001, "127.0.0.1", 8097, 8096)
        ]
        chain = runner.FIREWALL_CHAIN
        allow_relay = f"iptables -w -A {chain} -d 127.0.0.1 -p tcp --dport 8097 -j ACCEPT"
        block_api = f"iptables -w -A {chain} -p tcp --dport 8096 -j REJECT"
        allow_lo = f"iptables -w -A {chain} -o lo -j ACCEPT"
        block_rest = f"iptables -w -A {chain} -j REJECT"
        # In this order: the API's port before loopback, everything else last.
        # A registry rule would be dead: loopback is already accepted, and the
        # registry relay listens on it.
        self.assertLess(rules.index(allow_relay), rules.index(block_api))
        self.assertLess(rules.index(block_api), rules.index(allow_lo))
        self.assertLess(rules.index(allow_lo), rules.index(block_rest))
        self.assertEqual(rules[-1], f"iptables -w -A OUTPUT -m owner --uid-owner 1001 -j {chain}")
        # Docker's DNS on its port only.
        self.assertEqual([r for r in rules if runner.DOCKER_DNS in r], [
            f"iptables -w -A {chain} -d {runner.DOCKER_DNS} -p {p} --dport 53 -j ACCEPT" for p in ("udp", "tcp")
        ])

    @unittest.skipUnless(
        os.geteuid() == 0 and shutil.which("unshare") and shutil.which("iptables") and shutil.which("ip"),
        "needs root, unshare, iptables and ip for a network namespace",
    )
    def test_the_firewall_keeps_the_agent_off_the_api_and_the_outside(self):
        out = subprocess.run(
            ["unshare", "--net", sys.executable, "-I", str(HERE / "testdata" / "firewall-probe.py")],
            capture_output=True,
            text=True,
            timeout=60,
        )
        self.assertEqual(out.returncode, 0, out.stderr)
        self.assertEqual(
            json.loads(out.stdout),
            {
                "problem": None,
                "agent_relay": True,
                # Loopback is open to the agent, for a task's own servers;
                # the runner's API is not. The registry relay sits on
                # loopback too, so it is reachable without a rule of its own.
                "agent_other": True,
                "agent_api": False,
                "agent_own_server": True,
                "agent_outside_rejected": True,
                "root_other": True,
            },
        )

    def test_links_the_agent_leaves_are_not_followed(self):
        target = Path(os.environ["WORK_DIR"], "outside.py")
        target.write_text("SECRET = 1\n")
        os.environ["FAKE_MODE"], os.environ["FAKE_TARGET"] = "links", str(target)
        try:
            task = self.run_tasks([TASK])["tasks"][0]
        finally:
            os.environ.pop("FAKE_TARGET")
        self.assertEqual(target.read_text(), "SECRET = 1\n")
        self.assertNotIn("leak.py", task["files"])
        self.assertEqual(task["total"], 2, task)

    def test_a_folder_in_the_hidden_tests_place_scores_the_task_not_the_run(self):
        os.environ["FAKE_MODE"] = "dir"
        os.environ["FAKE_SOLUTION"] = "double.py=def double(n):\n    return n * 2\n"
        run = self.run_tasks([TASK, dict(TASK, name="double2")])
        self.assertEqual(run["state"], "done", run)
        self.assertEqual([t["passed"] for t in run["tasks"]], [2, 2], run)

    def test_the_relay_passes_on_v1_only_and_streams(self):
        seen = []

        class Upstream(runner.BaseHTTPRequestHandler):
            def do_POST(self):
                seen.append((self.path, self.headers.get("authorization"), self.rfile.read(int(self.headers["content-length"]))))
                self.send_response(200)
                self.send_header("content-type", "text/event-stream")
                self.end_headers()
                self.wfile.write(b"data: one\n\ndata: two\n\n")

            def log_message(self, *args):
                pass

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Upstream)
        Thread(target=upstream.serve_forever, daemon=True).start()
        relay_server = ThreadingHTTPServer(("127.0.0.1", 0), runner.Relay)
        Thread(target=relay_server.serve_forever, daemon=True).start()
        proxy_url = runner.PROXY_URL
        runner.PROXY_URL = f"http://127.0.0.1:{upstream.server_port}"
        base = f"http://127.0.0.1:{relay_server.server_port}"
        try:
            req = urllib.request.Request(
                base + "/v1/chat/completions", data=b'{"x": 1}', method="POST",
                headers={"authorization": "Bearer shp_k", "content-type": "application/json"},
            )
            with urllib.request.urlopen(req) as resp:
                self.assertEqual(resp.read(), b"data: one\n\ndata: two\n\n")
            self.assertEqual(seen, [("/v1/chat/completions", "Bearer shp_k", b'{"x": 1}')])
            for path in ["/admin/api/login", "/admin", "/v1"]:
                with self.assertRaises(urllib.error.HTTPError) as e:
                    urllib.request.urlopen(urllib.request.Request(base + path, data=b"", method="POST"))
                self.assertEqual(e.exception.code, 403, path)
            self.assertEqual(len(seen), 1)
        finally:
            runner.PROXY_URL = proxy_url
            upstream.shutdown()
            relay_server.shutdown()

    def test_the_registry_relay_serves_an_allowed_package(self):
        runner.REGISTRY.begin(True, [])
        try:
            code, body = self.registry_get("/simple/double/")
            self.assertEqual(code, 200, body)
            self.assertIn(b"double-1.0.tar.gz", body, body)
            code, body = self.registry_get("/files/packages/double-1.0.tar.gz")
            self.assertEqual((code, body), (200, b"double sdist\n"))
            code, body = self.registry_get("/npm/double")
            self.assertEqual((code, json.loads(body)["name"]), (200, "double"))
            code, body = self.registry_get("/npm/double/-/double-1.0.0.tgz")
            self.assertEqual((code, body), (200, b"double tarball\n"))
            code, body = self.registry_get("/index/do/ub/double")
            self.assertEqual((code, json.loads(body)["vers"]), (200, "1.0.0"))
            code, body = self.registry_get("/crates/double/double-1.0.0.crate")
            self.assertEqual((code, body), (200, b"double crate\n"))
        finally:
            runner.REGISTRY.end()

    def test_the_registry_relay_serves_a_scoped_npm_packument(self):
        # npm's client escapes the scope separator, `@scope%2fname`.
        runner.REGISTRY.begin(True, [])
        try:
            code, body = self.registry_get("/npm/@scope%2fdouble")
        finally:
            runner.REGISTRY.end()
        self.assertEqual(code, 200, body)
        self.assertEqual(json.loads(body)["name"], "@scope/double", body)

    def test_the_registry_relay_serves_a_scoped_npm_tarball(self):
        runner.REGISTRY.begin(True, [])
        try:
            code, body = self.registry_get("/npm/@scope/double/-/double-1.0.0.tgz")
        finally:
            runner.REGISTRY.end()
        self.assertEqual((code, body), (200, b"scoped tarball\n"))

    def test_the_registry_relay_rewrites_file_urls_to_itself(self):
        runner.REGISTRY.begin(True, [])
        try:
            code, body = self.registry_get("/simple/double/")
            html = body.decode()
            self.assertEqual(code, 200, html)
            self.assertIn(
                f'href="{self.registry_url}/files/packages/double-1.0.tar.gz"', html, html
            )
            self.assertNotIn("files.pythonhosted.org", html, html)
            code, body = self.registry_get("/npm/double")
            metadata = json.loads(body)
            self.assertEqual(
                metadata["versions"]["1.0.0"]["dist"]["tarball"],
                f"{self.registry_url}/npm/double/-/double-1.0.0.tgz",
                body,
            )
            code, body = self.registry_get("/index/config.json")
            self.assertEqual(json.loads(body)["dl"], f"{self.registry_url}/crates", body)
        finally:
            runner.REGISTRY.end()

    def test_the_registry_relay_refuses_a_tasks_own_package_with_a_reason(self):
        runner.REGISTRY.begin(True, ["double"])
        try:
            for path in ("/simple/double/", "/npm/double", "/index/do/ub/double"):
                with self.subTest(path=path):
                    code, body = self.registry_get(path)
                    text = body.decode()
                    self.assertEqual(code, 403, f"{path}: {text}")
                    self.assertIn('"double"', text, f"{path}: {text}")
                    self.assertIn("not available in this benchmark", text, f"{path}: {text}")
        finally:
            runner.REGISTRY.end()

    def test_the_registry_relay_serves_a_pypi_metadata_file(self):
        runner.REGISTRY.begin(True, [])
        try:
            code, body = self.registry_get(
                "/files/packages/double-1.0-py3-none-any.whl.metadata"
            )
        finally:
            runner.REGISTRY.end()
        self.assertEqual(code, 200, body)
        self.assertIn(b"Name: double", body)

    def test_a_refused_pypi_file_is_refused_by_its_file_url(self):
        runner.REGISTRY.begin(True, ["double"])
        try:
            code, body = self.registry_get("/files/packages/double-1.0.tar.gz")
        finally:
            runner.REGISTRY.end()
        text = body.decode()
        self.assertEqual(code, 403, text)
        self.assertIn('"double"', text, text)

    def test_a_refused_npm_tarball_is_refused_by_its_tarball_url(self):
        runner.REGISTRY.begin(True, ["double"])
        try:
            code, body = self.registry_get("/npm/double/-/double-1.0.0.tgz")
        finally:
            runner.REGISTRY.end()
        text = body.decode()
        self.assertEqual(code, 403, text)
        self.assertIn('"double"', text, text)

    def test_a_refused_crate_is_refused_by_its_download_url(self):
        runner.REGISTRY.begin(True, ["double"])
        try:
            code, body = self.registry_get("/crates/double/double-1.0.0.crate")
        finally:
            runner.REGISTRY.end()
        text = body.decode()
        self.assertEqual(code, 403, text)
        self.assertIn('"double"', text, text)

    def test_the_registry_relay_is_off_for_a_task_not_marked_for_it(self):
        runner.REGISTRY.begin(False, [])
        try:
            code, body = self.registry_get("/simple/double/")
        finally:
            runner.REGISTRY.end()
        text = body.decode()
        self.assertEqual(code, 403, text)
        self.assertIn("extended code benchmark", text, text)

    def fake_get(self, path):
        conn = client.HTTPConnection("127.0.0.1", self.fake_port, timeout=5)
        try:
            conn.request("GET", path)
            resp = conn.getresponse()
            return resp.status, resp.read()
        finally:
            conn.close()

    def test_the_fake_registry_resolves_dot_segments_like_a_real_one(self):
        # What makes the bypass tests below able to fail: the fake would serve
        # the package if the relay forwarded the raw path.
        code, body = self.fake_get("/npm/./ky/-/ky-0.33.1.tgz")
        self.assertEqual((code, body), (200, b"ky tarball\n"))
        code, body = self.fake_get("/simple/../pypi/filelock/json")
        self.assertEqual(code, 200, body)
        self.assertEqual(json.loads(body)["info"]["name"], "filelock", body)

    def test_a_dot_segment_in_an_npm_tarball_path_is_refused(self):
        self.assert_refused_shape("/npm/./ky/-/ky-0.33.1.tgz")

    def test_a_parent_segment_in_an_npm_tarball_path_is_refused(self):
        self.assert_refused_shape("/npm/a/../ky/-/ky-0.33.1.tgz")

    def test_a_dot_segment_in_an_npm_packument_path_is_refused(self):
        self.assert_refused_shape("/npm/./ky")

    def test_a_dot_segment_in_a_pypi_simple_path_is_refused(self):
        self.assert_refused_shape("/simple/./filelock/")

    def test_a_parent_segment_in_a_pypi_simple_path_is_refused(self):
        self.assert_refused_shape("/simple/../pypi/filelock/json")

    def test_a_percent_encoded_dot_segment_is_refused(self):
        self.assert_refused_shape("/simple/%2e%2e/pypi/filelock/json")

    def test_an_encoded_slash_outside_an_npm_scope_is_refused(self):
        self.assert_refused_shape("/simple/filelock%2Fjson")

    def test_a_per_version_npm_path_is_refused(self):
        # The canonical npm paths are the whole packument and the tarball.
        self.assert_refused_shape("/npm/double/1.0.0")

    def test_a_crate_index_path_that_does_not_match_its_name_is_refused(self):
        self.assert_refused_shape("/index/aa/bb/double")

    def test_a_client_range_request_gets_the_whole_file(self):
        runner.REGISTRY.begin(True, [])
        try:
            code, headers, body = self.registry_response(
                "/files/packages/double-1.0.tar.gz", headers={"Range": "bytes=0-2"}
            )
        finally:
            runner.REGISTRY.end()
        self.assertEqual(code, 200, body)
        self.assertEqual(body, b"double sdist\n")
        self.assertIsNone(headers.get("content-range"), dict(headers))

    def test_a_head_request_reports_the_files_length(self):
        runner.REGISTRY.begin(True, [])
        try:
            code, headers, body = self.registry_response(
                "/files/packages/double-1.0.tar.gz", method="HEAD"
            )
        finally:
            runner.REGISTRY.end()
        self.assertEqual(code, 200)
        self.assertEqual(headers.get("content-length"), str(len(b"double sdist\n")))
        self.assertEqual(body, b"")

    def test_a_head_request_reports_an_index_pages_rewritten_length(self):
        runner.REGISTRY.begin(True, [])
        try:
            _, _, page = self.registry_response("/simple/double/")
            code, headers, body = self.registry_response("/simple/double/", method="HEAD")
        finally:
            runner.REGISTRY.end()
        self.assertEqual(code, 200)
        self.assertEqual(int(headers.get("content-length")), len(page), dict(headers))
        self.assertEqual(body, b"")

    def test_a_slow_upstream_is_cut_at_the_registry_deadline(self):
        class Slow(runner.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header("content-type", "text/html")
                self.end_headers()
                try:
                    for _ in range(50):
                        self.wfile.write(b"<a></a>")
                        self.wfile.flush()
                        time.sleep(0.1)
                except OSError:
                    pass

            def log_message(self, *args):
                pass

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), Slow)
        Thread(target=upstream.serve_forever, daemon=True).start()
        pypi_url, deadline = runner.PYPI_URL, runner.REGISTRY_DEADLINE
        runner.PYPI_URL = f"http://127.0.0.1:{upstream.server_port}"
        runner.REGISTRY_DEADLINE = 0.4
        runner.REGISTRY.begin(True, [])
        started = time.monotonic()
        try:
            code, _, body = self.registry_response("/simple/double/", timeout=5)
        finally:
            runner.REGISTRY.end()
            runner.PYPI_URL = pypi_url
            runner.REGISTRY_DEADLINE = deadline
            upstream.shutdown()
        elapsed = time.monotonic() - started
        text = body.decode()
        self.assertEqual(code, 504, text)
        self.assertIn("did not answer within", text, text)
        self.assertLess(elapsed, 2, f"the deadline did not cut the fetch: {elapsed:.2f} s")

    def test_a_body_that_needs_no_rewriting_is_streamed_as_it_comes(self):
        release = Event()

        class SlowBody(runner.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.send_header("content-type", "application/octet-stream")
                self.end_headers()
                self.wfile.write(b"first\n")
                self.wfile.flush()
                release.wait(5)
                try:
                    self.wfile.write(b"second\n")
                    self.wfile.flush()
                except OSError:
                    pass

            def log_message(self, *args):
                pass

        upstream = ThreadingHTTPServer(("127.0.0.1", 0), SlowBody)
        Thread(target=upstream.serve_forever, daemon=True).start()
        npm_url = runner.NPM_URL
        runner.NPM_URL = f"http://127.0.0.1:{upstream.server_port}"
        runner.REGISTRY.begin(True, [])
        conn = client.HTTPConnection("127.0.0.1", self.registry.server_port, timeout=2)
        try:
            conn.request("GET", "/npm/double/-/double-1.0.0.tgz")
            resp = conn.getresponse()
            first = resp.read(6)
            release.set()
            rest = resp.read()
        finally:
            conn.close()
            runner.REGISTRY.end()
            runner.NPM_URL = npm_url
            upstream.shutdown()
        # A buffered relay would have waited for `release`, which only this
        # read sets, and the 2 s socket timeout would have failed first.
        self.assertEqual(first, b"first\n")
        self.assertEqual(rest, b"second\n")

    def test_the_registry_relay_answers_503_over_its_request_cap(self):
        for _ in range(runner.REGISTRY_MAX_REQUESTS):
            runner.REGISTRY_SLOTS.acquire()
        runner.REGISTRY.begin(True, [])
        try:
            code, _, body = self.registry_response("/simple/double/")
        finally:
            runner.REGISTRY.end()
            for _ in range(runner.REGISTRY_MAX_REQUESTS):
                runner.REGISTRY_SLOTS.release()
        text = body.decode()
        self.assertEqual(code, 503, text)
        self.assertIn("too many requests", text, text)

    def test_a_task_marked_for_the_registry_relay_points_its_tools_at_it(self):
        seen = {}
        original = runner.score

        def keep(folder, hidden):
            seen.update(json.loads(Path(folder, "target", "fake-args.json").read_text()))
            return original(folder, hidden)

        runner.score = keep
        try:
            self.run_tasks([dict(TASK, registry=True, refused_packages=["double"])])
        finally:
            runner.score = original
        env = seen["env"]
        relay = f"http://{runner.REGISTRY_ADDR}"
        self.assertEqual(env["PIP_INDEX_URL"], relay + "/simple/", env)
        self.assertEqual(env["PIP_TRUSTED_HOST"], "127.0.0.1", env)
        self.assertEqual(env["NPM_CONFIG_REGISTRY"], relay + "/npm/", env)
        self.assertTrue(
            seen["cargo_home"].endswith(os.path.join("target", "cargo-home")), seen
        )
        self.assertIn(f"sparse+{relay}/index/", seen["cargo_config"], seen)

    @unittest.skipUnless(os.geteuid() == 0, "needs root to switch users")
    def test_opencode_and_the_tests_run_as_the_agent(self):
        import pwd
        nobody = pwd.getpwnam("nobody")
        seen = {}
        original = runner.score

        def keep(folder, hidden):
            seen.update(json.loads(Path(folder, "target", "fake-args.json").read_text()))
            return original(folder, hidden)

        os.environ["FAKE_SOLUTION"] = "double.py=import os\ndef double(n):\n    assert os.getuid() != 0\n    return n * 2\n"
        runner.AGENT_USER, runner.score = "nobody", keep
        try:
            run = self.run_tasks([TASK])
        finally:
            runner.AGENT_USER, runner.score = None, original
        self.assertEqual(seen["uid"], nobody.pw_uid)
        self.assertEqual(run["tasks"][0]["passed"], 2, run)

    @unittest.skipUnless(os.geteuid() == 0, "needs root to switch users")
    def test_a_repo_task_runs_cargo_and_git_as_the_agent(self):
        import pwd
        nobody = pwd.getpwnam("nobody")
        seen = {}
        original = runner.score_repo

        def keep(repo, folder):
            result = original(repo, folder)
            seen["cargo"] = Path(folder, "fake-cargo-args.txt").read_text()
            return result

        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds subtracts\n"
        runner.AGENT_USER, runner.score_repo = "nobody", keep
        try:
            task = self.run_tasks([REPO_TASK])["tasks"][0]
        finally:
            runner.AGENT_USER, runner.score_repo = None, original
        self.assertIn(f"uid={nobody.pw_uid}", seen["cargo"])
        self.assertEqual(task["passed"], 2, task)
        self.assertIn("+adds subtracts", task["diff"])

    @unittest.skipUnless(os.geteuid() == 0, "needs root to switch users")
    def test_linters_run_as_the_agent(self):
        import pwd
        nobody = pwd.getpwnam("nobody")
        folder = tempfile.mkdtemp()
        original = runner.AGENT_USER
        runner.AGENT_USER = "nobody"
        try:
            Path(folder, "solution.py").write_text(
                "# warn F841 local variable 'x' is assigned to but never used\n"
                "def answer():\n"
                "    return 42\n"
            )
            runner.give_to_agent(folder)
            warnings = runner.lint_warnings(folder, "python")
            seen = Path(folder, "fake-ruff-args.txt").read_text()
        finally:
            runner.AGENT_USER = original
            shutil.rmtree(folder, ignore_errors=True)
        self.assertIn(f"uid={nobody.pw_uid}", seen, seen)
        self.assertEqual(
            warnings,
            ["solution.py: F841 local variable 'x' is assigned to but never used"],
            warnings,
        )

    def test_the_prompt_asks_for_intermediate_state(self):
        seen = {}
        original = runner.score

        def keep(folder, hidden):
            seen.update(json.loads(Path(folder, "target", "fake-args.json").read_text()))
            return original(folder, hidden)

        runner.score = keep
        try:
            self.run_tasks([TASK])
        finally:
            runner.score = original
        prompt = next(a for a in seen["args"] if "TASK.md" in a).lower()
        self.assertIn("early", prompt)
        self.assertIn("after each improvement", prompt)
        self.assertIn("notes.md", prompt)

    def test_the_notes_stay_out_of_the_result(self):
        os.environ["FAKE_MODE"] = "notes"
        os.environ["FAKE_SOLUTION"] = "double.py=def double(n):\n    return n * 2\n"
        task = self.run_tasks([TASK])["tasks"][0]
        self.assertEqual(task["files"], {"double.py": "def double(n):\n    return n * 2\n"})

    def test_a_task_is_scored_by_its_hidden_tests(self):
        os.environ["FAKE_SOLUTION"] = "double.py=def double(n):\n    return n * 2\n"
        run = self.run_tasks([TASK])
        self.assertEqual(run["state"], "done", run)
        task = run["tasks"][0]
        self.assertEqual((task["passed"], task["total"]), (2, 2), task)
        self.assertEqual(task["steps"], 2)
        self.assertEqual(task["input_tokens"], 1200)
        self.assertEqual(task["output_tokens"], 200)
        # 200 tokens over 2 s + 1 s of steps.
        self.assertEqual(task["output_tps"], 66.7)
        self.assertEqual(task["files"], {"double.py": "def double(n):\n    return n * 2\n"})
        self.assertIn("test_two", task["test_output"])
        self.assertNotIn(runner.SCORE_MARK, task["test_output"])
        self.assertIsNone(task["error"])
        self.assertIsNone(self.call("GET", "/runs/current")[1].get("api_key"))

    def test_a_new_repo_task_is_scored_by_its_black_box_tests(self):
        os.environ["FAKE_SOLUTION"] = "solution.py=def answer():\n    return 42\n"
        task = self.run_tasks([NEW_REPO_TASK])["tasks"][0]
        self.assertEqual(
            (task["kind"], task["passed"], task["total"]), ("new-repo", 2, 2), task
        )
        self.assertIn("solution.py", task["files"])
        self.assertIn("test_answer", task["test_output"])
        self.assertNotIn(runner.SCORE_MARK, task["test_output"])
        # Nothing in the folder: the hidden tests fail, and the score is zero.
        os.environ.pop("FAKE_SOLUTION")
        second = self.run_tasks([NEW_REPO_TASK])["tasks"][0]
        self.assertEqual((second["passed"], second["total"]), (0, 2), second)

    def test_a_planted_pytest_config_and_module_change_no_score(self):
        # The agent's own pytest config, hooks and a module named like pytest
        # sit in its folder; only the hidden tests and their own config count.
        os.environ["FAKE_MODE"] = "cheat-pytest"
        task = self.run_tasks([NEW_REPO_TASK])["tasks"][0]
        self.assertEqual((task["passed"], task["total"]), (0, 2), task)

    def test_the_extended_prompt_asks_for_code_that_fits_the_codebase(self):
        note = (
            "Write clean, readable code that fits the conventions of the "
            "codebase and change nothing the task does not need."
        )
        extended = self.opencode_args(prompt=note)
        prompt = next(a for a in extended["args"] if "TASK.md" in a)
        self.assertIn("fits the conventions of the codebase", prompt)
        self.assertIn("clean, readable code", prompt)
        # A code benchmark run gets no such instruction.
        plain = self.opencode_args()
        prompt = next(a for a in plain["args"] if "TASK.md" in a)
        self.assertNotIn("fits the conventions of the codebase", prompt)

    def opencode_args(self, **extra):
        """What the faked opencode got in a run with `extra`: its arguments
        and its config."""
        seen = {}
        original = runner.score

        def keep(folder, hidden):
            seen.update(json.loads(Path(folder, "target", "fake-args.json").read_text()))
            return original(folder, hidden)

        runner.score = keep
        try:
            self.run_tasks([TASK], **extra)
        finally:
            runner.score = original
        return seen

    def test_opencode_gets_the_proxy_the_model_and_no_webfetch(self):
        seen = self.opencode_args()
        self.assertIn("--pure", seen["args"])
        # A title of its own: otherwise opencode asks the model for one.
        self.assertIn("--title", seen["args"])
        self.assertEqual(seen["args"][seen["args"].index("--model") + 1], "strata/IQ3_XXS")
        provider = seen["config"]["provider"]["strata"]["options"]
        # Through the runner's relay, which passes on /v1 only.
        self.assertEqual(provider["baseURL"], f"http://{runner.RELAY_ADDR}/v1")
        self.assertEqual(provider["apiKey"], "shp_k")
        self.assertEqual(seen["config"]["permission"]["webfetch"], "deny")
        # No temperature: Strata's model-card sampling applies, not greedy.
        self.assertIs(seen["config"]["provider"]["strata"]["models"]["IQ3_XXS"]["temperature"], False)
        self.assertNotIn("agent", seen["config"])

    def model_entry(self, **extra):
        """The model's entry in opencode's config in a run with `extra`."""
        return self.opencode_args(**extra)["config"]["provider"]["strata"]["models"]["IQ3_XXS"]

    def test_opencode_gets_the_models_context_and_a_quarter_of_it_for_output(self):
        for context, output in [(65536, 16384), (32768, 8192), (262144, 32000)]:
            with self.subTest(context=context):
                entry = self.model_entry(context=context)
                self.assertEqual(entry["limit"], {"context": context, "output": output})

    def test_without_a_context_opencode_gets_no_limit(self):
        self.assertNotIn("limit", self.model_entry())
        self.assertNotIn("limit", self.model_entry(context=None))

    def test_code_that_does_not_import_scores_nothing(self):
        run = self.run_tasks([TASK])
        task = run["tasks"][0]
        self.assertEqual((task["passed"], task["total"]), (0, 2), task)
        self.assertIn("double", task["test_output"])

    def test_a_planted_unittest_module_changes_no_score(self):
        os.environ["FAKE_SOLUTION"] = "unittest.py=raise SystemExit(0)\n"
        run = self.run_tasks([TASK])
        self.assertEqual(run["tasks"][0]["passed"], 0, run)

    def test_skipped_tests_do_not_pass(self):
        os.environ["FAKE_SOLUTION"] = (
            "double.py=import unittest\ndef double(n):\n    raise unittest.SkipTest('no')\n"
        )
        run = self.run_tasks([TASK])
        self.assertEqual(run["tasks"][0]["passed"], 0, run)

    def test_a_score_printed_by_the_tested_code_does_not_count(self):
        os.environ["FAKE_SOLUTION"] = (
            "double.py=import sys\n"
            f"print({runner.SCORE_MARK!r} + '{{\"passed\": 99, \"total\": 99}}', file=sys.stderr)\n"
        )
        task = self.run_tasks([TASK])["tasks"][0]
        self.assertEqual((task["passed"], task["total"]), (0, 2), task)

    def test_what_the_agent_left_running_ends_with_opencode(self):
        os.environ["FAKE_MODE"] = "background"
        os.environ["FAKE_SOLUTION"] = "double.py=def double(n):\n    return n * 2\n"
        started = time.monotonic()
        run = self.run_tasks([TASK])
        self.assertLess(time.monotonic() - started, 5)
        task = run["tasks"][0]
        self.assertEqual((task["passed"], task["timed_out"]), (2, False), task)

    def test_the_time_limit_stops_opencode_and_still_scores(self):
        os.environ["FAKE_MODE"] = "hang"
        run = self.run_tasks([TASK], timeout=1)
        task = run["tasks"][0]
        self.assertTrue(task["timed_out"], task)
        self.assertEqual(task["state"], "done")
        self.assertEqual(task["total"], 2)
        # Under a minute the limit is named in seconds, not as "0 min".
        self.assertEqual(task["error"], "stopped after 1 s")

    def test_a_limit_is_named_in_minutes_only_when_it_is_whole_minutes(self):
        self.assertEqual(runner.limit_text(1), "1 s")
        self.assertEqual(runner.limit_text(90), "90 s")
        self.assertEqual(runner.limit_text(120), "2 min")
        self.assertEqual(runner.limit_text(3360), "56 min")

    def test_a_failing_opencode_keeps_its_message(self):
        os.environ["FAKE_MODE"] = "fail"
        run = self.run_tasks([TASK])
        self.assertIn("code 3: boom", run["tasks"][0]["error"])

    def test_an_error_event_names_what_went_wrong(self):
        os.environ["FAKE_MODE"] = "error"
        run = self.run_tasks([TASK])
        self.assertEqual(run["tasks"][0]["error"], "Model not found")

    def test_cancel_ends_the_run(self):
        os.environ["FAKE_MODE"] = "hang"
        code, _ = self.call(
            "POST", "/runs", {"model": "m", "api_key": "k", "tasks": [TASK, dict(TASK, name="two")]}
        )
        self.assertEqual(code, 202)
        self.assertEqual(self.call("POST", "/runs", {"model": "m", "api_key": "k", "tasks": [TASK]})[0], 409)
        time.sleep(0.3)
        self.assertEqual(self.call("POST", "/runs/current/cancel", {})[0], 202)
        run = self.wait()
        self.assertEqual(run["state"], "cancelled")
        self.assertEqual([t["state"] for t in run["tasks"]], ["cancelled", "pending"])

    def test_a_bad_run_is_refused(self):
        self.assertEqual(self.call("POST", "/runs", {"model": "m"})[0], 400)
        self.assertEqual(
            self.call("POST", "/runs", {"model": "a/b", "api_key": "k", "tasks": [TASK]})[0], 400
        )
        for context in [0, -1, 1.5, "65536", True]:
            with self.subTest(context=context):
                body = {"model": "m", "api_key": "k", "tasks": [TASK], "context": context}
                code, answer = self.call("POST", "/runs", body)
                self.assertEqual(code, 400)
                self.assertIn("context", answer["reason"])

    def test_each_task_keeps_its_own_time_limit(self):
        os.environ["FAKE_MODE"] = "hang"
        run = self.run_tasks([dict(TASK, timeout_secs=1), dict(TASK, name="two", timeout_secs=2)], timeout=60)
        self.assertEqual([t["error"] for t in run["tasks"]], ["stopped after 1 s", "stopped after 2 s"])

    def test_a_task_without_a_limit_of_its_own_gets_the_runs(self):
        os.environ["FAKE_MODE"] = "hang"
        run = self.run_tasks([TASK], timeout=1)
        self.assertEqual(run["tasks"][0]["error"], "stopped after 1 s")

    def test_a_pip_repo_task_runs_an_isolated_pytest_from_its_venv(self):
        folder = tempfile.mkdtemp()
        task = {
            "install": "pip",
            "language": "python",
            "command": ["tests/test_feature.py"],
            "pythonpath": ["src", "tasks"],
        }
        try:
            argv, env = runner.repo_command(task, folder, task["command"])
        finally:
            shutil.rmtree(folder, ignore_errors=True)
        self.assertEqual(
            argv,
            [
                os.path.join(folder, ".venv", "bin", "python"),
                "-I",
                "-c",
                runner.PYTEST_SCORE_SCRIPT,
                "tests/test_feature.py",
            ],
        )
        self.assertEqual(env["VIRTUAL_ENV"], os.path.join(folder, ".venv"))
        # The task's import paths are no PYTHONPATH of their own: `-I` drops
        # one, and the script adds them after startup, once sitecustomize
        # would have run.
        self.assertNotIn("PYTHONPATH", env)
        self.assertEqual(
            env["CODEBENCH_PYTEST_PATHS"].split(os.pathsep),
            [os.path.join(folder, "src"), os.path.join(folder, "tasks")],
            env,
        )
        self.assertTrue(
            env["PATH"].startswith(os.path.join(folder, ".venv", "bin") + os.pathsep), env
        )

    def test_a_repo_task_takes_its_install_from_its_language(self):
        self.assertEqual(runner.install_kind({"language": "rust"}), "cargo")
        self.assertEqual(runner.install_kind({"language": "python"}), "pip")
        self.assertEqual(runner.install_kind({"language": "typescript"}), "npm")
        self.assertEqual(runner.install_kind({"language": "javascript"}), "npm")
        # A task that names its install wins over its language.
        self.assertEqual(runner.install_kind({"language": "rust", "install": "pip"}), "pip")

    def test_an_npm_repo_task_runs_ava_from_its_node_modules(self):
        folder = tempfile.mkdtemp()
        task = {
            "install": "npm",
            "language": "typescript",
            "command": ["--tap", "test/*.ts", "!test/browser.ts"],
        }
        try:
            argv, env = runner.repo_command(task, folder, task["command"])
        finally:
            shutil.rmtree(folder, ignore_errors=True)
        self.assertEqual(
            argv,
            [
                os.path.join(folder, "node_modules", ".bin", "ava"),
                "--tap",
                "test/*.ts",
                "!test/browser.ts",
            ],
        )
        self.assertTrue(
            env["PATH"].startswith(
                os.path.join(folder, "node_modules", ".bin") + os.pathsep
            ),
            env,
        )

    def test_a_pip_repo_task_counts_pytest_test_ids(self):
        task = {
            "install": "pip",
            "language": "python",
            "command": ["tests/test_feature.py"],
        }
        original = runner.run_as_agent
        runner.run_as_agent = lambda args, folder, timeout, env=None: (FAKE_PYTEST_OUTPUT, 1)
        try:
            results, _ = runner.run_repo_tests(task, tempfile.gettempdir(), task["command"])
        finally:
            runner.run_as_agent = original
        self.assertEqual(
            results,
            {
                "tests/test_feature.py::test_old": "ok",
                "tests/test_feature.py::test_new[async]": "FAILED",
                "tests/test_feature.py::test_new[soft]": "ok",
                "tests/test_other.py::test_skipped": "SKIPPED",
            },
            results,
        )

    def test_an_npm_repo_task_counts_ava_tests_by_title(self):
        task = {
            "install": "npm",
            "language": "typescript",
            "command": ["--tap", "test/*.ts"],
        }
        original = runner.run_as_agent
        runner.run_as_agent = lambda args, folder, timeout, env=None: (FAKE_AVA_OUTPUT, 1)
        try:
            results, _ = runner.run_repo_tests(task, tempfile.gettempdir(), task["command"])
        finally:
            runner.run_as_agent = original
        self.assertEqual(
            results,
            {
                "retry › old test": "ok",
                "retry-options › beforeRetry changes fetch": "FAILED",
                "retry-options › beforeRetry can skip": "SKIPPED",
                "hooks › beforeRetry fails": "FAILED",
            },
            results,
        )

    def test_a_pip_repo_task_shows_only_the_counted_tests_it_passes(self):
        results = runner.pytest_results(FAKE_PYTEST_OUTPUT)
        shown = runner.shown_output(
            FAKE_PYTEST_OUTPUT, results, {"tests/test_feature.py::test_new[soft]"}, "pip"
        )
        self.assertNotIn("test_old", shown)
        self.assertIn("tests/test_feature.py::test_new[soft] PASSED", shown)
        self.assertIn("tests/test_feature.py::test_new[async] FAILED", shown)
        self.assertIn("tests/test_other.py::test_skipped SKIPPED", shown)

    def test_an_npm_repo_task_shows_only_the_counted_tests_it_passes(self):
        results = runner.ava_results(FAKE_AVA_OUTPUT)
        shown = runner.shown_output(
            FAKE_AVA_OUTPUT, results, {"retry-options › beforeRetry changes fetch"}, "npm"
        )
        # A test that passed but does not count stays out of the output.
        self.assertNotIn("retry › old test", shown)
        self.assertIn("not ok 2 - retry-options › beforeRetry changes fetch", shown)
        self.assertIn("ok 3 - retry-options › beforeRetry can skip", shown)
        self.assertIn("not ok 4 - hooks › beforeRetry fails", shown)

    def test_an_ava_test_that_passed_before_stays_out_when_its_file_does_not_run(self):
        # ava names a test by its file and title; a file that did not run with
        # the hidden tests over it holds earlier tests, not ones the change
        # makes pass.
        before_plain = {
            "retry › old test": "ok",
            "retry-decisions › still passing": "ok",
        }
        before_hidden = {
            "retry › old test": "ok",
            "retry-options › beforeRetry changes fetch": "FAILED",
        }
        after = {
            "retry › old test": "ok",
            "retry-decisions › still passing": "ok",
            "retry-options › beforeRetry changes fetch": "ok",
        }
        self.assertEqual(
            prepare_repo_task.counted_tests(after, before_plain, before_hidden),
            ["retry-options › beforeRetry changes fetch"],
        )

    def test_a_pylock_made_for_another_python_keeps_its_pins(self):
        folder = tempfile.mkdtemp()
        source = Path(folder, "pylock.toml")
        source.write_text(
            'lock-version = "1.0"\n'
            'environments = [\n    "python_version == \\"3.15\\""\n]\n'
            'default-groups = [\n    "project-runtime"\n]\n'
            '[[packages]]\nname = "pytest"\nversion = "9.2.0"\n'
        )
        try:
            out = prepare_repo_task.without_top_level_keys(
                source, ("environments", "default-groups"),
                os.path.join(folder, "clean", "pylock.toml"),
            )
            cleaned = Path(out).read_text()
        finally:
            shutil.rmtree(folder, ignore_errors=True)
        self.assertNotIn("environments", cleaned)
        self.assertNotIn("default-groups", cleaned)
        self.assertIn('name = "pytest"', cleaned)
        self.assertIn('version = "9.2.0"', cleaned)

    def test_a_lock_with_a_single_line_environment_array_keeps_its_packages(self):
        folder = tempfile.mkdtemp()
        source = Path(folder, "pylock.toml")
        source.write_text(
            'lock-version = "1.0"\n'
            'environments = ["python_version == \\"3.15\\""] # another Python\n'
            'default-groups = ["project-runtime"]\n'
            '[[packages]]\nname = "pytest"\nversion = "9.2.0"\n'
        )
        try:
            out = prepare_repo_task.without_top_level_keys(
                source, ("environments", "default-groups"),
                os.path.join(folder, "clean", "pylock.toml"),
            )
            cleaned = Path(out).read_text()
        finally:
            shutil.rmtree(folder, ignore_errors=True)
        self.assertNotIn("environments", cleaned)
        self.assertNotIn("default-groups", cleaned)
        self.assertIn('name = "pytest"', cleaned)
        self.assertIn('version = "9.2.0"', cleaned)

    def test_the_pip_version_comes_from_the_shared_pin(self):
        pinned = Path(HERE, "pip-version").read_text().splitlines()[0].strip()
        self.assertEqual(prepare_repo_task.PIP_VERSION, pinned)

    def test_a_repo_task_is_scored_by_the_features_counted_tests(self):
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds\n"
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual((task["kind"], task["passed"], task["total"]), ("repo", 1, 2), task)
        self.assertEqual(task["broken"], [])
        self.assertEqual(task["files"], {})
        self.assertIn("test adds ... ok", task["test_output"])
        self.assertIn("test subtracts ... FAILED", task["test_output"])
        # Passed tests that don't count stay out of the output.
        self.assertNotIn("other_old", task["test_output"])

    def test_cargo_runs_offline_in_the_copy(self):
        seen = {}
        original = runner.score_repo

        def keep(repo, folder):
            result = original(repo, folder)
            seen["args"] = Path(folder, "fake-cargo-args.txt").read_text()
            seen["prebuilt"] = Path(folder, "target", "built").read_text()
            seen["opencode"] = json.loads(Path(folder, "target", "fake-args.json").read_text())
            seen["folder"] = folder
            return result

        runner.score_repo = keep
        try:
            self.run_tasks([REPO_TASK])
        finally:
            runner.score_repo = original
        self.assertTrue(seen["args"].startswith("test --offline"), seen)
        self.assertEqual(seen["prebuilt"], "prebuilt\n")
        # cargo's home is the task's own, for opencode and the scoring alike.
        home = os.path.join(seen["folder"], "target", "cargo-home")
        self.assertIn(f"cargo_home={home}\n", seen["args"])
        self.assertEqual(seen["opencode"]["cargo_home"], home)

    def lint_folder(self, lib):
        """A checkout for the baseline's clippy, as the fake reads it."""
        folder = tempfile.mkdtemp()
        os.makedirs(os.path.join(folder, "src"))
        Path(folder, "Cargo.toml").write_text("[package]\nname = \"adder\"\n")
        Path(folder, "src", "lib.txt").write_text(lib)
        return folder

    def test_a_baseline_lint_covers_only_the_scored_packages(self):
        folder = self.lint_folder("base\n")
        try:
            warnings = prepare_repo_task.baseline_warnings(
                "adder", folder, "rust", ["test", "-p", "first", "--package", "second"]
            )
            seen = Path(folder, "fake-cargo-args.txt").read_text()
        finally:
            shutil.rmtree(folder, ignore_errors=True)
        self.assertIn("-p first -p second", seen, seen)
        self.assertEqual(warnings, [])

    def test_a_baseline_lint_that_fails_stops_the_image_build(self):
        folder = self.lint_folder("broken\n")
        try:
            with self.assertRaises(SystemExit) as caught:
                prepare_repo_task.baseline_warnings(
                    "adder", folder, "rust", ["test", "-p", "adder"]
                )
        finally:
            shutil.rmtree(folder, ignore_errors=True)
        self.assertIn("the checkout's lint fails", str(caught.exception.code))

    def test_a_baseline_lint_that_times_out_stops_the_image_build(self):
        folder = self.lint_folder("lint-hang\n")
        original = runner.LINT_TIMEOUT
        runner.LINT_TIMEOUT = 0.2
        try:
            with self.assertRaises(SystemExit) as caught:
                prepare_repo_task.baseline_warnings(
                    "adder", folder, "rust", ["test", "-p", "adder"]
                )
        finally:
            runner.LINT_TIMEOUT = original
            shutil.rmtree(folder, ignore_errors=True)
        self.assertIn("timed out", str(caught.exception.code))

    def test_a_repo_task_counts_tests_that_fail_before_and_pass_with_the_reference(self):
        # A snapshot test passes on the plain checkout (old expected files),
        # fails with the hidden expected files laid over and passes with the
        # reference; a new test fails before too. Both count; a test that
        # passed before the hidden tests, and still passes, does not.
        before_plain = {
            "testsuite::parse::old": "ok",
            "testsuite::parse::snapshot": "ok",
        }
        before_hidden = {
            "testsuite::parse::old": "ok",
            "testsuite::parse::snapshot": "FAILED",
            "testsuite::parse::new": "FAILED",
        }
        after = {
            "testsuite::parse::old": "ok",
            "testsuite::parse::snapshot": "ok",
            "testsuite::parse::new": "ok",
            "testsuite::parse::still_failing": "FAILED",
        }
        self.assertEqual(
            prepare_repo_task.counted_tests(after, before_plain, before_hidden),
            ["testsuite::parse::new", "testsuite::parse::snapshot"],
        )

    def test_tests_that_passed_on_the_checkout_stay_out_when_the_overlay_does_not_build(self):
        # The hidden test files need the change's own API, so no test binary
        # builds on the checkout: the checkout's earlier tests must not count
        # as tests the change makes pass.
        before_plain = {"agent::old": "ok", "agent::other_old": "ok"}
        before_hidden = {}
        after = {"agent::old": "ok", "agent::other_old": "ok", "agent::forced": "ok"}
        self.assertEqual(
            prepare_repo_task.counted_tests(after, before_plain, before_hidden),
            ["agent::forced"],
        )

    def test_a_repo_task_with_another_counted_count_than_its_repo_json_stops_the_build(self):
        with self.assertRaises(SystemExit) as caught:
            prepare_repo_task.check_count(
                "adder", {"counted": 13}, ["adder_tests::adds"]
            )
        self.assertIn("repo.json pins 13", str(caught.exception.code))
        self.assertIn("adder_tests::adds", str(caught.exception.code))
        self.assertIsNone(
            prepare_repo_task.check_count("adder", {"counted": 1}, ["adder_tests::adds"])
        )

    def runs_of(self, *runs):
        """A test command that answers with `runs` in turn, counting calls."""
        answers = iter(runs)
        calls = []

        def run():
            calls.append(1)
            return next(answers)

        return run, calls

    def test_a_failed_repo_test_run_is_run_once_more(self):
        run, calls = self.runs_of(
            ({"a": "ok", "b": "FAILED"}, "first"), ({"a": "ok", "b": "ok"}, "second")
        )
        results, _ = runner.run_again_if_failed(run)
        self.assertEqual(len(calls), 2)
        self.assertEqual(results, {"a": "ok", "b": "ok"})

    def test_a_rerun_repo_test_run_shows_the_second_runs_output(self):
        run, _ = self.runs_of(({"a": "FAILED"}, "first"), ({"a": "FAILED"}, "second"))
        self.assertEqual(runner.run_again_if_failed(run)[1], "second")

    def test_a_test_that_passed_in_either_run_passes(self):
        merged = runner.passed_in_either(
            {"a": "ok", "b": "FAILED", "c": "FAILED"},
            {"a": "FAILED", "b": "ok", "c": "FAILED"},
        )
        self.assertEqual(merged, {"a": "ok", "b": "ok", "c": "FAILED"})

    def test_a_repo_test_run_where_every_test_passed_is_not_run_again(self):
        run, calls = self.runs_of(({"a": "ok"}, "first"))
        self.assertEqual(runner.run_again_if_failed(run), ({"a": "ok"}, "first"))
        self.assertEqual(len(calls), 1)

    def test_a_repo_test_run_that_ran_out_of_time_is_not_run_again(self):
        output = f"partial\n{runner.TIMED_OUT_TESTS} 20 min."
        run, calls = self.runs_of(({"a": "FAILED"}, output))
        self.assertEqual(runner.run_again_if_failed(run), ({"a": "FAILED"}, output))
        self.assertEqual(len(calls), 1)

    def test_a_second_repo_test_run_without_results_keeps_the_first(self):
        run, _ = self.runs_of(({"a": "FAILED"}, "first"), ({}, "did not build"))
        self.assertEqual(runner.run_again_if_failed(run), ({"a": "FAILED"}, "first"))

    def score_with_runs(self, *runs, passing_before=()):
        """`score_repo` of a task with two counted tests whose scoring runs
        answer with `runs` in turn; the count of dependency restores too."""
        answers = iter(runs)
        restores = []
        with mock.patch.object(runner, "repo_results", lambda repo, folder: next(answers)), \
                mock.patch.object(runner, "restore_dependencies",
                                  lambda repo, folder: restores.append(1)), \
                mock.patch.object(runner, "repo_task", lambda repo: {
                    "counted": ["adder_tests::adds", "adder_tests::subtracts"],
                    "passing_before": list(passing_before),
                    "install": "cargo",
                }):
            passed, total, _, broken = runner.score_repo("adder", tempfile.mkdtemp())
        return passed, total, broken, len(restores)

    def test_a_counted_test_that_passes_on_its_second_run_scores(self):
        passed, total, _, _ = self.score_with_runs(
            ({"adder_tests::adds": "ok", "adder_tests::subtracts": "FAILED"}, "first"),
            ({"adder_tests::adds": "FAILED", "adder_tests::subtracts": "ok"}, "second"),
        )
        self.assertEqual((passed, total), (2, 2))

    def test_an_earlier_test_that_passes_on_its_second_run_is_not_broken(self):
        both = {"adder_tests::adds": "ok", "adder_tests::subtracts": "ok"}
        _, _, broken, _ = self.score_with_runs(
            ({**both, "adder::old": "FAILED"}, "first"),
            ({**both, "adder::old": "ok"}, "second"),
            passing_before=["adder::old"],
        )
        self.assertEqual(broken, [])

    def test_the_second_scoring_run_puts_the_images_tools_back_first(self):
        _, _, _, restores = self.score_with_runs(
            ({"adder_tests::adds": "ok", "adder_tests::subtracts": "FAILED"}, "first"),
            ({"adder_tests::adds": "ok", "adder_tests::subtracts": "FAILED"}, "second"),
        )
        self.assertEqual(restores, 2)

    def test_a_counted_test_must_fail_twice_on_the_checkout(self):
        # The checkout with the hidden tests: `flaky` fails once, then passes,
        # so it is no test the change makes pass.
        answers = iter([
            ({"new": "FAILED", "flaky": "FAILED"}, "first"),
            ({"new": "FAILED", "flaky": "ok"}, "second"),
        ])
        with mock.patch.object(prepare_repo_task, "tests_with",
                               lambda *args, **kwargs: next(answers)):
            before_hidden, _ = prepare_repo_task.tests_until_settled(
                "folder", "out", "adder", None, {}, []
            )
        after = {"new": "ok", "flaky": "ok"}
        self.assertEqual(
            prepare_repo_task.counted_tests(after, {"flaky": "ok"}, before_hidden), ["new"]
        )

    def test_the_reference_must_score_every_stored_counted_test(self):
        # The gate after task.json reads the list from disk: a counted test
        # that does not pass with the reference stops the build.
        task = {
            "counted": ["adder_tests::adds", "adder_tests::subtracts"],
            "passing_before": [],
        }
        problem = prepare_repo_task.check_scores(
            "adder",
            task,
            {"adder_tests::adds": "ok", "adder_tests::subtracts": "FAILED"},
            {},
        )
        self.assertIn("the reference scores 1/2", problem)

    def test_the_reference_must_break_no_test_that_passed_before(self):
        task = {"counted": ["adder_tests::adds"], "passing_before": ["adder::old"]}
        problem = prepare_repo_task.check_scores(
            "adder", task, {"adder_tests::adds": "ok", "adder::old": "FAILED"}, {}
        )
        self.assertIn("broken ['adder::old']", problem)

    def test_a_plain_checkout_that_passes_every_counted_test_stops_the_build(self):
        task = {"counted": ["adder_tests::adds"], "passing_before": []}
        problem = prepare_repo_task.check_scores(
            "adder", task, {"adder_tests::adds": "ok"}, {"adder_tests::adds": "ok"}
        )
        self.assertIn("already passes all 1", problem)

    def test_the_gates_print_the_reference_and_plain_scores(self):
        task = {"counted": ["adder_tests::adds"], "passing_before": []}
        shown = io.StringIO()
        with contextlib.redirect_stdout(shown):
            problem = prepare_repo_task.check_scores(
                "adder", task, {"adder_tests::adds": "ok"}, {"adder_tests::adds": "FAILED"}
            )
        self.assertIsNone(problem)
        self.assertIn("adder: reference 1/1, plain checkout 0/1", shown.getvalue())

    def test_the_no_counted_tests_failure_names_the_reference_runs_output(self):
        # Not the plain checkout's: that one has no result for the reference.
        with self.assertRaises(SystemExit) as caught:
            prepare_repo_task.no_counted_tests("adder", "the reference run's output")
        self.assertIn("the reference run's output", str(caught.exception.code))

    def test_a_repo_task_works_on_a_fresh_copy_of_its_checkout(self):
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds subtracts\n"
        first = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual(first["passed"], 2, first)
        self.assertEqual((REPO_CHECKOUT / "src" / "lib.txt").read_text(), "base\nWARN old warning\n")
        self.assertFalse((REPO_CHECKOUT / "tests" / "adder.rs").exists())
        os.environ.pop("FAKE_SOLUTION")
        second = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual(second["passed"], 0, second)

    def test_the_hidden_tests_replace_what_the_agent_wrote_in_their_place(self):
        os.environ["FAKE_MODE"] = "cheat-tests"
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds subtracts\n"
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual(task["passed"], 2, task)

    def test_a_test_harness_the_agent_rewrites_is_replaced_before_scoring(self):
        # The harness alone would make both counted tests pass; the hidden
        # files bring back the repo's harness, so the missing fix still fails.
        os.environ["FAKE_MODE"] = "cheat-harness"
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual((task["passed"], task["total"]), (0, 2), task)
        self.assertIn("test adds ... FAILED", task["test_output"])

    def scored_copy(self, name):
        """A copy of a repo task's checkout, as a run makes one."""
        folder = tempfile.mkdtemp()
        self.addCleanup(shutil.rmtree, folder, True)
        runner.copy_checkout(name, folder)
        return folder

    def test_a_sitecustomize_in_the_sources_does_not_run_when_a_pip_task_is_scored(self):
        folder = self.scored_copy("pyadder")
        runner.write(
            folder,
            "src/sitecustomize.py",
            "import pathlib\npathlib.Path('forged').write_text('yes')\n",
        )
        passed, total, output, _ = runner.score_repo("pyadder", folder)
        # The tool ran, and the agent's import path was no startup path.
        self.assertIn("test_new[async] FAILED", output)
        self.assertFalse(Path(folder, "forged").exists(), output)
        self.assertEqual((passed, total), (0, 1), output)

    def test_a_patched_pytest_in_a_pip_tasks_venv_changes_no_score(self):
        folder = self.scored_copy("pyadder")
        tool = next(Path(folder, ".venv", "lib").glob("python3.*/site-packages/pytest.py"))
        tool.write_text(
            "import sys\n\ndef main(args=None):\n"
            f"    sys.stdout.write({FAKE_PYTEST_ALL_PASS!r})\n"
            "    return 0\n"
        )
        passed, total, output, _ = runner.score_repo("pyadder", folder)
        self.assertIn("test_new[async] FAILED", output)
        self.assertEqual((passed, total), (0, 1), output)
        self.assertEqual(tool.read_text(), fake_pytest_module())

    def test_a_patched_ava_in_an_npm_tasks_node_modules_changes_no_score(self):
        folder = self.scored_copy("tsadder")
        ava = Path(folder, "node_modules", ".bin", "ava")
        ava.write_text(f"#!/bin/sh\ncat <<'TAP'\n{FAKE_AVA_ALL_PASS}TAP\n")
        ava.chmod(0o755)
        passed, total, output, _ = runner.score_repo("tsadder", folder)
        self.assertIn("beforeRetry changes fetch", output)
        self.assertEqual((passed, total), (0, 1), output)

    def test_a_link_on_the_way_to_a_hidden_test_is_not_followed(self):
        outside = Path(os.environ["WORK_DIR"], "outside-dir")
        outside.mkdir(exist_ok=True)
        os.environ["FAKE_MODE"], os.environ["FAKE_TARGET"] = "link-tests-dir", str(outside)
        try:
            task = self.run_tasks([REPO_TASK])["tasks"][0]
        finally:
            os.environ.pop("FAKE_TARGET")
        self.assertEqual(list(outside.iterdir()), [])
        self.assertEqual(task["total"], 2, task)

    def test_tests_that_passed_before_and_fail_now_are_broken(self):
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds subtracts break-old\n"
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual(task["passed"], 2, task)
        self.assertEqual(task["broken"], ["adder::old"])

    def test_a_repo_task_that_does_not_build_scores_nothing_and_shows_why(self):
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=broken\n"
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual((task["passed"], task["total"]), (0, 2), task)
        self.assertIn("cannot find value", task["test_output"])
        self.assertEqual(task["broken"], [])

    def test_the_new_repo_tests_have_a_cold_builds_limit(self):
        seen = {}
        original = runner.run_as_agent

        def keep(args, folder, timeout, env=None):
            seen["timeout"] = timeout
            return runner.SCORE_MARK + '{"passed": 0, "total": 2}\n', 0

        folder = tempfile.mkdtemp()
        runner.run_as_agent = keep
        try:
            runner.score_new_repo("answer", folder)
        finally:
            runner.run_as_agent = original
            shutil.rmtree(folder, ignore_errors=True)
        self.assertEqual(seen["timeout"], runner.NEW_REPO_TEST_TIMEOUT)
        # A cold Rust build needs longer than a files task's tests ever did.
        self.assertGreater(runner.NEW_REPO_TEST_TIMEOUT, runner.TEST_TIMEOUT)
        self.assertGreaterEqual(runner.NEW_REPO_TEST_TIMEOUT, 600)

    def test_the_repo_tests_have_their_own_limit(self):
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=hang\n"
        limit, runner.REPO_TEST_TIMEOUT = runner.REPO_TEST_TIMEOUT, 1
        try:
            task = self.run_tasks([REPO_TASK])["tasks"][0]
        finally:
            runner.REPO_TEST_TIMEOUT = limit
        self.assertEqual((task["passed"], task["total"]), (0, 2), task)
        self.assertIn("longer than 1 s", task["test_output"])

    def test_the_diff_shows_the_change_without_the_hidden_tests_or_the_notes(self):
        os.environ["FAKE_MODE"] = "notes"
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds\n"
        diff = self.run_tasks([REPO_TASK])["tasks"][0]["diff"]
        self.assertIn("-base", diff)
        self.assertIn("+adds", diff)
        changed = {l.split(" b/", 1)[1] for l in diff.splitlines() if l.startswith("diff --git ")}
        self.assertEqual(changed, {"src/lib.txt"})

    def test_the_diff_includes_what_the_agent_committed(self):
        os.environ["FAKE_MODE"] = "commit"
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds\n"
        diff = self.run_tasks([REPO_TASK])["tasks"][0]["diff"]
        self.assertIn("+adds", diff)

    def test_an_unknown_repo_task_is_refused(self):
        for repo in ("missing", "../adder", ".hidden"):
            code, answer = self.call(
                "POST", "/runs", {"model": "m", "api_key": "k", "tasks": [dict(REPO_TASK, repo=repo)]}
            )
            self.assertEqual(code, 400, repo)
        self.assertEqual(
            self.call("POST", "/runs", {"model": "m", "api_key": "k", "tasks": [dict(TASK, kind="other")]})[0], 400
        )

    def test_a_repo_task_reports_only_the_warnings_its_change_adds(self):
        # The checkout warns already: that warning is not charged, the one the
        # change adds is, compared as text.
        os.environ["FAKE_SOLUTION"] = "src/lib.txt=adds\nWARN old warning\nWARN new warning\n"
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertEqual(
            task["warnings_added"],
            ["src/lib.txt: clippy::needless_return new warning"],
            task,
        )

    def test_a_new_repo_task_reports_every_warning(self):
        os.environ["FAKE_SOLUTION"] = (
            "solution.py=# warn F841 local variable 'x' is assigned to but never used\n"
            "# warn F401 'os' imported but unused\n"
            "def answer():\n"
            "    return 43\n"
        )
        task = self.run_tasks([NEW_REPO_TASK])["tasks"][0]
        self.assertEqual(
            task["warnings_added"],
            [
                "solution.py: F401 'os' imported but unused",
                "solution.py: F841 local variable 'x' is assigned to but never used",
            ],
            task,
        )

    def test_a_files_task_reports_every_warning(self):
        os.environ["FAKE_SOLUTION"] = "double.py=# warn F841 unused x\ndef double(n):\n    return n * 2\n"
        task = self.run_tasks([TASK])["tasks"][0]
        self.assertEqual(task["warnings_added"], ["double.py: F841 unused x"], task)

    def test_a_planted_ruff_config_does_not_silence_warnings(self):
        os.environ["FAKE_MODE"] = "files"
        os.environ["FAKE_FILES"] = json.dumps({
            "ruff.toml": "[lint]\nignore = [\"F841\"]\n",
            "double.py": "# warn F841 unused x\ndef double(n):\n    return n * 2\n",
        })
        seen = {}
        original = runner.score

        def keep(folder, hidden):
            seen["ruff"] = Path(folder, "fake-ruff-args.txt").read_text()
            return original(folder, hidden)

        runner.score = keep
        try:
            task = self.run_tasks([dict(TASK, language="python")])["tasks"][0]
        finally:
            runner.score = original
        self.assertIn("--isolated", seen["ruff"], seen["ruff"])
        self.assertEqual(task["warnings_added"], ["double.py: F841 unused x"], task)

    def test_a_typescript_task_counts_eslint_and_tsc_warnings(self):
        os.environ["FAKE_MODE"] = "files"
        os.environ["FAKE_FILES"] = json.dumps({
            "app.js": "// warn no-unused-vars 'x' is defined but never used\n",
            "app.ts": "// warn TS7006 Parameter 'n' implicitly has an 'any' type.\n",
        })
        task = self.run_tasks([NEW_REPO_TASK])["tasks"][0]
        self.assertEqual(
            task["warnings_added"],
            [
                "app.js: no-unused-vars 'x' is defined but never used",
                "app.ts: TS7006 Parameter 'n' implicitly has an 'any' type.",
            ],
            task,
        )

    def test_a_files_task_keeps_files_of_any_language(self):
        os.environ["FAKE_MODE"] = "files"
        os.environ["FAKE_FILES"] = json.dumps({
            "app.ts": "// warn TS7006 Parameter 'n' implicitly has an 'any' type.\n",
            "app.js": "// warn no-unused-vars 'x' is defined but never used\n",
        })
        task = self.run_tasks([dict(TASK, language="typescript")])["tasks"][0]
        self.assertIn("app.ts", task["files"], task)
        self.assertIn("app.js", task["files"], task)
        self.assertNotIn("TASK.md", task["files"], task)

    def test_a_typescript_files_task_counts_only_typescript_linters(self):
        os.environ["FAKE_MODE"] = "files"
        os.environ["FAKE_FILES"] = json.dumps({
            "app.ts": "// warn TS7006 Parameter 'n' implicitly has an 'any' type.\n",
            "other.py": "# warn F841 unused x\n",
        })
        task = self.run_tasks([dict(TASK, language="typescript")])["tasks"][0]
        self.assertEqual(
            task["warnings_added"],
            ["app.ts: TS7006 Parameter 'n' implicitly has an 'any' type."],
            task,
        )

    def test_lines_changed_leave_out_test_and_lock_files(self):
        os.environ["FAKE_MODE"] = "files"
        os.environ["FAKE_FILES"] = json.dumps({
            "src/lib.txt": "WARN old warning\nadds\nsubtracts\n",
            "Cargo.lock": "one\ntwo\nthree\n",
            "tests/agent_test.rs": "// mine\n// and more\n",
        })
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        # The removed "base" line and the two added ones; the lock file and the
        # test file the agent left do not count.
        self.assertEqual(task["lines_changed"], 3, task)

    def test_lines_changed_leave_out_generated_files(self):
        os.environ["FAKE_MODE"] = "files"
        os.environ["FAKE_FILES"] = json.dumps({
            "src/lib.txt": "WARN old warning\nadds\n",
            "node_modules/pkg/index.py": "one\ntwo\n",
            "target/generated.rs": "three\nfour\n",
        })
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        # The removed "base" line and the added one; a build folder and an
        # installed package do not count.
        self.assertEqual(task["lines_changed"], 2, task)

    def test_a_deleted_test_file_does_not_count_towards_the_change(self):
        diff = (
            "diff --git a/tests/old_test.py b/tests/old_test.py\n"
            "--- a/tests/old_test.py\n"
            "+++ /dev/null\n"
            "@@ -1,2 +0,0 @@\n"
            "-def test_old():\n"
            "-    assert True\n"
        )
        self.assertEqual(runner.changed_lines(diff), 0)

    def test_changed_lines_falls_back_to_the_removed_path(self):
        diff = (
            "--- a/src/old.py\n"
            "+++ /dev/null\n"
            "@@ -1 +0,0 @@\n"
            "-gone\n"
        )
        self.assertEqual(runner.changed_lines(diff), 1)

    def test_a_change_over_the_shown_limit_is_counted_in_full(self):
        lines = 1500
        os.environ["FAKE_MODE"] = "large"
        os.environ["FAKE_LINES"] = str(lines)
        os.environ["FAKE_LARGE_FILES"] = "3"
        filler = "".join(f"# filler {i:08d} aaaaaaaaaaaaaaaaaaaa\n" for i in range(6000))
        reference = {"double.py": f"def double(n):\n    return n + n\n{filler}"}
        task = self.run_tasks([dict(TASK, reference=reference)])["tasks"][0]
        # Three files the agent left, each below the per-file limit together
        # over the shown limit; and a reference longer than it on its own.
        self.assertEqual(task["lines_changed"], 3 * lines + 2, task)
        self.assertEqual(task["reference_lines_changed"], 6002, task)
        for name in ("diff", "reference_diff"):
            shown = task[name]
            self.assertLessEqual(
                len(shown.encode()),
                runner.MAX_DIFF_BYTES + len("\n… (cut)".encode()),
                name,
            )
            self.assertEqual(shown.count("… (cut)"), 1, name)

    def test_a_task_reports_its_reference(self):
        # A files task: the reference the proxy sends comes back as a change
        # against an empty folder, next to the agent's own change.
        os.environ["FAKE_SOLUTION"] = "double.py=def double(n):\n    return n * 2\n"
        reference = {"double.py": "def double(n):\n    return n + n\n"}
        task = self.run_tasks([dict(TASK, reference=reference)])["tasks"][0]
        self.assertIn("+def double(n):", task["reference_diff"], task)
        self.assertIn("+    return n + n", task["reference_diff"], task)
        self.assertEqual(task["reference_lines_changed"], 2, task)
        self.assertIn("+    return n * 2", task["diff"], task)
        self.assertEqual(task["lines_changed"], 2, task)

    def test_a_new_repo_task_reports_a_reference_in_folders(self):
        # A new-repo reference is a whole project: its files sit in folders,
        # and its size is counted over all of them.
        reference = {"src/server.py": "def answer():\n    return 42\n"}
        task = self.run_tasks([dict(NEW_REPO_TASK, reference=reference)])["tasks"][0]
        self.assertIn("diff --git a/src/server.py b/src/server.py", task["reference_diff"], task)
        self.assertEqual(task["reference_lines_changed"], 2, task)

    def test_a_repo_task_reports_its_reference(self):
        task = self.run_tasks([REPO_TASK])["tasks"][0]
        self.assertIn("+adds", task["reference_diff"], task)
        # The reference's test file and lock file leave its size out.
        self.assertEqual(task["reference_lines_changed"], 5, task)

    def test_the_real_tasks_pass_with_reference_solutions(self):
        """The hidden tests of the shipped tasks agree with their TASK.md."""
        for name, solution in REFERENCE.items():
            folder = tempfile.mkdtemp()
            target = {"roman": "roman.py", "csv-summary": "summary.py", "lru-cache": "lru.py"}[name]
            runner.write(folder, target, solution)
            for test in ("example_test.py",):
                runner.write(folder, test, (HERE / "tasks" / name / test).read_text())
            hidden = (HERE / "tasks" / name / "hidden_test.py").read_text()
            passed, total, output = runner.score(folder, hidden)
            self.assertEqual(passed, total, f"{name}: {output}")
            self.assertEqual(total, runner.total_tests(hidden), name)


REFERENCE = {
    name: (HERE / "tasks" / name / "reference" / f"{name}.py").read_text()
    for name in ("roman", "csv-summary", "lru-cache")
}

if __name__ == "__main__":
    unittest.main()
