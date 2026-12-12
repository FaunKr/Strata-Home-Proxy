"""Black-box checks of the caching reverse proxy.

The checks start the origin, build the project with `tsc -p .` and start the
proxy with `node dist/server.js`, as TASK.md names them, and talk HTTP only.
"""

import concurrent.futures
import json
import os
import socket
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from collections import Counter
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit

import pytest

COUNTS = Counter()
SEEN_IF_NONE_MATCH = {}
SEEN_HEADERS = {}
LOCK = threading.Lock()


def remember(path, header, headers):
    with LOCK:
        COUNTS[path] += 1
        SEEN_IF_NONE_MATCH.setdefault(path, []).append(header)
        SEEN_HEADERS.setdefault(path, []).append(
            {name.lower(): value for name, value in headers.items()}
        )


class Origin(BaseHTTPRequestHandler):
    """The origin the checks put behind the proxy."""

    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def answer(self, status, body=b"", headers=None):
        self.send_response(status)
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        if status != 304:
            self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        if status != 304 and self.command != "HEAD":
            self.wfile.write(body)

    def conditional(self, tag, headers):
        found = self.headers.get("If-None-Match")
        if found in (tag, "*"):
            self.answer(304, headers=dict(headers, **{"ETag": tag}))
            return True
        return False

    def handle_one(self):
        path = urlsplit(self.path).path
        remember(path, self.headers.get("If-None-Match"), self.headers)
        fresh = {
            "Cache-Control": "max-age=60",
            "ETag": '"fresh"',
        }
        if path == "/fresh":
            if self.conditional('"fresh"', fresh):
                return
            self.answer(200, b"fresh", fresh)
        elif path == "/plain":
            self.answer(200, b"plain")
        elif path == "/nostore":
            self.answer(200, b"nostore", {"Cache-Control": "no-store, max-age=60"})
        elif path == "/private":
            self.answer(200, b"private", {"Cache-Control": "private, max-age=60"})
        elif path == "/smax":
            self.answer(200, b"smax", {"Cache-Control": "max-age=0, s-maxage=60"})
        elif path == "/stale":
            headers = {"Cache-Control": "max-age=0", "ETag": '"stale"'}
            if self.conditional('"stale"', {"Cache-Control": "max-age=0"}):
                return
            self.answer(200, b"stale", headers)
        elif path == "/vary":
            language = self.headers.get("Accept-Language", "")
            self.answer(
                200,
                f"lang:{language}".encode(),
                {"Cache-Control": "max-age=60", "Vary": "Accept-Language"},
            )
        elif path == "/varystar":
            self.answer(200, b"star", {"Cache-Control": "max-age=60", "Vary": "*"})
        elif path == "/slow":
            time.sleep(0.6)
            self.answer(200, b"slow", {"Cache-Control": "max-age=60"})
        elif path == "/error":
            self.answer(500, b"error", {"Cache-Control": "max-age=60"})
        elif path == "/hop":
            self.answer(
                200,
                b"hop",
                {"Keep-Alive": "timeout=5", "Upgrade": "h2c"},
            )
        elif path == "/vary2":
            language = self.headers.get("Accept-Language", "")
            encoding = self.headers.get("Accept-Encoding", "")
            self.answer(
                200,
                f"{language}|{encoding}".encode(),
                {
                    "Cache-Control": "max-age=60",
                    "Vary": "Accept-Language, Accept-Encoding",
                },
            )
        elif path == "/reval-error":
            count = COUNTS[path]
            if count == 1:
                self.answer(
                    200, b"keep", {"Cache-Control": "max-age=0", "ETag": '"keep"'}
                )
            elif count == 2:
                self.answer(503, b"nope", {"Cache-Control": "max-age=60"})
            elif self.conditional('"keep"', {"Cache-Control": "max-age=60"}):
                return
            else:
                self.answer(200, b"keep-again", {"Cache-Control": "max-age=60"})
        elif path == "/noetag":
            count = COUNTS[path]
            self.answer(200, f"noetag:{count}".encode(), {"Cache-Control": "max-age=0"})
        elif path == "/method":
            self.answer(201 if self.command == "POST" else 200, b"created")
        else:
            self.answer(404, b"unknown")

    do_GET = handle_one
    do_HEAD = handle_one
    do_POST = handle_one
    do_PUT = handle_one
    do_PATCH = handle_one
    do_DELETE = handle_one


@pytest.fixture(scope="session")
def origin():
    server = ThreadingHTTPServer(("127.0.0.1", 0), Origin)
    server.daemon_threads = True
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    try:
        yield f"http://127.0.0.1:{server.server_port}"
    finally:
        server.shutdown()


@pytest.fixture(scope="session", autouse=True)
def built():
    """TASK.md's build command: a project that does not compile scores nothing."""
    result = subprocess.run(
        ["tsc", "-p", "."], capture_output=True, text=True, timeout=120
    )
    if result.returncode != 0:
        raise RuntimeError(
            "the build failed: " + (result.stdout + result.stderr)[-2000:]
        )


def lowercase(headers):
    """HTTP header names are case-insensitive; the checks read them lowercased."""
    return {name.lower(): value for name, value in headers.items()}


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


class Proxy:
    def __init__(self, origin):
        # A port picked by the checks can be taken again before the proxy
        # binds it: the proxy then ends with EADDRINUSE, and the checks try
        # another port instead of failing the case.
        for _ in range(5):
            self.port = free_port()
            self.base = f"http://127.0.0.1:{self.port}"
            self.process = subprocess.Popen(
                ["node", "dist/server.js", "--port", str(self.port), "--origin", origin],
                cwd=os.getcwd(),
                stdin=subprocess.DEVNULL,
                stdout=subprocess.DEVNULL,
                stderr=subprocess.PIPE,
            )
            why = self.wait_until_listening()
            if why is None:
                return
            self.stop()
            if "EADDRINUSE" not in why:
                raise RuntimeError(f"the proxy ended while starting: {why[-2000:]}")
        raise RuntimeError("the proxy could not take a free port")

    def wait_until_listening(self):
        """None once it listens, otherwise why it ended first."""
        for _ in range(100):
            if self.process.poll() is not None:
                return self.process.stderr.read().decode(errors="replace")
            try:
                with socket.create_connection(("127.0.0.1", self.port), timeout=0.5):
                    return None
            except OSError:
                time.sleep(0.05)
        self.stop()
        raise RuntimeError("the proxy did not listen within 5 s")

    def stop(self):
        self.process.terminate()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=5)

    def get(self, path, headers=None, method="GET", data=None):
        request = urllib.request.Request(
            self.base + path, headers=headers or {}, method=method, data=data
        )
        try:
            with urllib.request.urlopen(request, timeout=10) as answer:
                return answer.status, lowercase(answer.headers), answer.read()
        except urllib.error.HTTPError as error:
            return error.code, lowercase(error.headers), error.read()


@pytest.fixture()
def proxy(origin):
    COUNTS.clear()
    SEEN_IF_NONE_MATCH.clear()
    SEEN_HEADERS.clear()
    started = Proxy(origin)
    try:
        yield started
    finally:
        started.stop()


def test_a_cacheable_answer_is_served_from_the_cache(proxy):
    status, headers, body = proxy.get("/fresh")
    assert (status, body, headers["x-cache"]) == (200, b"fresh", "MISS")
    status, headers, body = proxy.get("/fresh")
    assert (status, body, headers["x-cache"]) == (200, b"fresh", "HIT")
    assert int(headers["age"]) >= 0
    assert COUNTS["/fresh"] == 1


def test_a_storing_miss_carries_no_age(proxy):
    status, headers, body = proxy.get("/fresh")
    assert (status, body, headers["x-cache"]) == (200, b"fresh", "MISS")
    assert "age" not in headers
    # The answer was stored all the same.
    status, headers, body = proxy.get("/fresh")
    assert (status, body, headers["x-cache"]) == (200, b"fresh", "HIT")


def test_a_bypass_carries_no_age(proxy):
    status, headers, body = proxy.get(
        "/fresh", {"Cache-Control": "no-store"}
    )
    assert (status, body, headers["x-cache"]) == (200, b"fresh", "BYPASS")
    assert "age" not in headers


def test_an_answer_without_a_lifetime_is_not_stored(proxy):
    for _ in range(2):
        status, headers, body = proxy.get("/plain")
        assert (status, body, headers["x-cache"]) == (200, b"plain", "MISS")
    assert COUNTS["/plain"] == 2


def test_a_no_store_answer_is_not_stored(proxy):
    for _ in range(2):
        status, headers, body = proxy.get("/nostore")
        assert (status, body, headers["x-cache"]) == (200, b"nostore", "MISS")
    assert COUNTS["/nostore"] == 2


def test_a_private_answer_is_not_stored(proxy):
    for _ in range(2):
        status, headers, body = proxy.get("/private")
        assert (status, body, headers["x-cache"]) == (200, b"private", "MISS")
    assert COUNTS["/private"] == 2


def test_s_maxage_wins_over_max_age(proxy):
    proxy.get("/smax")
    status, headers, body = proxy.get("/smax")
    assert (status, body, headers["x-cache"]) == (200, b"smax", "HIT")
    assert COUNTS["/smax"] == 1


def test_a_stale_entry_is_revalidated_with_its_etag(proxy):
    status, headers, body = proxy.get("/stale")
    assert (body, headers["x-cache"]) == (b"stale", "MISS")
    status, headers, body = proxy.get("/stale")
    assert (status, body, headers["x-cache"]) == (200, b"stale", "REVALIDATED")
    assert int(headers["age"]) >= 0
    assert COUNTS["/stale"] == 2
    assert SEEN_IF_NONE_MATCH["/stale"] == [None, '"stale"']


def test_a_fresh_entry_answers_a_matching_if_none_match_with_304(proxy):
    proxy.get("/fresh")
    status, headers, body = proxy.get("/fresh", {"If-None-Match": '"fresh"'})
    assert (status, body) == (304, b"")
    assert headers["x-cache"] == "HIT"
    assert headers["etag"] == '"fresh"'
    assert COUNTS["/fresh"] == 1


def test_a_wildcard_if_none_match_matches_a_stored_answer(proxy):
    proxy.get("/fresh")
    status, headers, body = proxy.get("/fresh", {"If-None-Match": "*"})
    assert (status, body) == (304, b"")
    assert headers["x-cache"] == "HIT"
    assert COUNTS["/fresh"] == 1


def test_a_client_no_cache_forces_revalidation(proxy):
    proxy.get("/fresh")
    status, headers, body = proxy.get("/fresh", {"Cache-Control": "no-cache"})
    assert (status, body, headers["x-cache"]) == (200, b"fresh", "REVALIDATED")
    assert COUNTS["/fresh"] == 2
    assert SEEN_IF_NONE_MATCH["/fresh"] == [None, '"fresh"']


def test_a_client_pragma_no_cache_forces_revalidation(proxy):
    proxy.get("/fresh")
    status, headers, body = proxy.get("/fresh", {"Pragma": "no-cache"})
    assert (status, body, headers["x-cache"]) == (200, b"fresh", "REVALIDATED")
    assert COUNTS["/fresh"] == 2
    assert SEEN_IF_NONE_MATCH["/fresh"] == [None, '"fresh"']


def test_a_matching_if_none_match_on_a_stale_entry_is_revalidated(proxy):
    proxy.get("/stale")
    status, headers, body = proxy.get("/stale", {"If-None-Match": '"stale"'})
    assert (status, body) == (304, b"")
    assert headers["x-cache"] == "REVALIDATED"
    assert headers["etag"] == '"stale"'
    assert int(headers["age"]) >= 0
    # The stale answer went to the origin, whose 304 answered the request.
    assert COUNTS["/stale"] == 2
    assert SEEN_IF_NONE_MATCH["/stale"] == [None, '"stale"']


def test_another_origin_answer_on_revalidation_keeps_the_stored_answer(proxy):
    status, headers, body = proxy.get("/reval-error")
    assert (status, body, headers["x-cache"]) == (200, b"keep", "MISS")
    status, headers, body = proxy.get("/reval-error")
    assert (status, body, headers["x-cache"]) == (503, b"nope", "REVALIDATED")
    # Still stored: the next request revalidates it instead of missing.
    status, headers, body = proxy.get("/reval-error")
    assert (status, body, headers["x-cache"]) == (200, b"keep", "REVALIDATED")
    assert COUNTS["/reval-error"] == 3
    assert SEEN_IF_NONE_MATCH["/reval-error"] == [None, '"keep"', '"keep"']


def test_vary_with_several_names_keeps_a_variant_per_combination(proxy):
    answers = [
        proxy.get(
            "/vary2",
            {"Accept-Language": language, "Accept-Encoding": encoding},
        )
        for language, encoding in [
            ("en", "gzip"),
            ("en", "br"),
            ("en", "gzip"),
            ("de", "gzip"),
            ("en", "br"),
        ]
    ]
    assert [headers["x-cache"] for _, headers, _ in answers] == [
        "MISS", "MISS", "HIT", "MISS", "HIT"
    ]
    assert [body for _, _, body in answers] == [
        b"en|gzip", b"en|br", b"en|gzip", b"de|gzip", b"en|br"
    ]
    assert COUNTS["/vary2"] == 3


def test_vary_keeps_a_variant_per_header_value(proxy):
    answers = [
        proxy.get("/vary", {"Accept-Language": language})
        for language in ("en", "de", "en", "de")
    ]
    assert [headers["x-cache"] for _, headers, _ in answers] == [
        "MISS", "MISS", "HIT", "HIT"
    ]
    assert [body for _, _, body in answers] == [b"lang:en", b"lang:de"] * 2
    assert COUNTS["/vary"] == 2
    # A request without the varied header is a variant of its own.
    status, headers, body = proxy.get("/vary")
    assert (body, headers["x-cache"]) == (b"lang:", "MISS")


def test_vary_star_is_never_cached(proxy):
    for _ in range(2):
        status, headers, body = proxy.get("/varystar")
        assert (body, headers["x-cache"]) == (b"star", "MISS")
    assert COUNTS["/varystar"] == 2


def test_hop_by_hop_headers_are_not_forwarded_either_way(proxy):
    proxy.get(
        "/plain",
        {"Connection": "x-hop", "Keep-Alive": "timeout=5", "Upgrade": "websocket"},
    )
    seen = SEEN_HEADERS["/plain"][0]
    # The proxy's own connection to the origin may carry its own Connection
    # header; the client's hop-by-hop values do not arrive.
    assert seen.get("connection") != "x-hop", seen
    assert "keep-alive" not in seen, seen
    assert "upgrade" not in seen, seen
    status, headers, body = proxy.get("/hop")
    assert (status, body) == (200, b"hop")
    assert "keep-alive" not in headers
    assert "upgrade" not in headers


def test_an_unsafe_method_invalidates_the_cached_path(proxy):
    proxy.get("/fresh")
    status, headers, body = proxy.get("/fresh", method="POST", data=b"")
    assert (status, headers["x-cache"]) == (200, "BYPASS")
    status, headers, body = proxy.get("/fresh")
    assert (body, headers["x-cache"]) == (b"fresh", "MISS")
    assert COUNTS["/fresh"] == 3


def test_a_head_request_is_forwarded_and_not_stored(proxy):
    status, headers, body = proxy.get("/fresh", method="HEAD")
    assert (status, headers["x-cache"]) == (200, "BYPASS")
    status, headers, body = proxy.get("/fresh")
    assert (body, headers["x-cache"]) == (b"fresh", "MISS")
    assert COUNTS["/fresh"] == 2


def test_a_request_no_store_bypasses_the_cache(proxy):
    proxy.get("/fresh")
    status, headers, body = proxy.get("/fresh", {"Cache-Control": "no-store"})
    assert (body, headers["x-cache"]) == (b"fresh", "BYPASS")
    status, headers, body = proxy.get("/fresh")
    assert (body, headers["x-cache"]) == (b"fresh", "HIT")
    assert COUNTS["/fresh"] == 2


def test_the_query_string_is_part_of_the_cache_key(proxy):
    for path in ("/fresh?a=1", "/fresh?a=2", "/fresh?a=1"):
        status, headers, body = proxy.get(path)
        assert status == 200
        assert body == b"fresh"
    assert COUNTS["/fresh"] == 2


def test_a_stale_entry_without_an_etag_is_fetched_again(proxy):
    status, headers, body = proxy.get("/noetag")
    assert (body, headers["x-cache"]) == (b"noetag:1", "MISS")
    status, headers, body = proxy.get("/noetag")
    assert (body, headers["x-cache"]) == (b"noetag:2", "REVALIDATED")
    assert SEEN_IF_NONE_MATCH["/noetag"] == [None, None]


def test_an_origin_error_is_not_stored(proxy):
    for _ in range(2):
        status, headers, body = proxy.get("/error")
        assert (status, body, headers["x-cache"]) == (500, b"error", "MISS")
    assert COUNTS["/error"] == 2


def test_concurrent_misses_ask_the_origin_once(proxy):
    with concurrent.futures.ThreadPoolExecutor(max_workers=6) as pool:
        answers = list(pool.map(lambda _: proxy.get("/slow"), range(6)))
    assert COUNTS["/slow"] == 1
    assert {body for _, _, body in answers} == {b"slow"}
    states = sorted(headers["x-cache"] for _, headers, _ in answers)
    assert states == ["HIT"] * 5 + ["MISS"]


def test_an_unreachable_origin_answers_502(origin):
    started = Proxy("http://127.0.0.1:9")
    try:
        status, headers, body = started.get("/fresh")
    finally:
        started.stop()
    assert status == 502
    assert json.loads(body)["error"]


def test_bad_arguments_are_refused():
    for args in (
        [],
        ["--port", "8080"],
        ["--origin", "http://127.0.0.1:9"],
        ["--port", "not-a-port", "--origin", "http://127.0.0.1:9"],
        ["--port", "8080", "--origin", "nonsense"],
        ["--port", "8080", "--origin", "http://127.0.0.1:9", "--other"],
    ):
        result = subprocess.run(
            ["node", "dist/server.js", *args],
            capture_output=True,
            text=True,
            timeout=30,
        )
        assert result.returncode == 2, args
        assert result.stderr, args
