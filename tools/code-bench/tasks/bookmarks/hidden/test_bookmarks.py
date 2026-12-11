"""Black-box checks of the bookmarks service.

The service is started with the build and start commands TASK.md names and
asked over HTTP only; nothing here imports or reads its code.
"""

import json
import os
import socket
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request

import pytest

TIMEOUT = 10
STARTED = 10


def free_port():
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        return sock.getsockname()[1]


def build():
    """TASK.md's build command: a project that does not compile scores nothing."""
    result = subprocess.run(
        [sys.executable, "-m", "compileall", "-q", "."],
        capture_output=True,
        text=True,
    )
    if result.returncode != 0:
        raise RuntimeError(
            "the build failed: " + (result.stdout + result.stderr)[-2000:]
        )


def call(url, method="GET", body=None, headers=None):
    """The answer's status, headers and raw body."""
    data = None if body is None else json.dumps(body).encode()
    request = urllib.request.Request(url, data=data, method=method, headers=headers or {})
    if data is not None:
        request.add_header("content-type", "application/json")
    try:
        with urllib.request.urlopen(request, timeout=TIMEOUT) as response:
            return response.status, response.headers, response.read()
    except urllib.error.HTTPError as error:
        return error.code, error.headers, error.read()


def answer(raw):
    return json.loads(raw.decode()) if raw else None


class Service:
    """The project under test, started in its folder against its own DB."""

    def __init__(self):
        build()
        self.folder = tempfile.mkdtemp()
        self.db = os.path.join(self.folder, "bookmarks.db")
        self.start()

    def start(self):
        self.port = free_port()
        self.base = f"http://127.0.0.1:{self.port}"
        self.process = subprocess.Popen(
            [sys.executable, "server.py", "--port", str(self.port), "--db", self.db],
            cwd=os.getcwd(),
            stdin=subprocess.DEVNULL,
            stdout=subprocess.DEVNULL,
            stderr=subprocess.PIPE,
        )
        for _ in range(STARTED * 10):
            if self.process.poll() is not None:
                why = self.process.stderr.read().decode(errors="replace")
                raise RuntimeError(f"the service ended while starting: {why[-2000:]}")
            try:
                call(self.base + "/bookmarks")
                return
            except (urllib.error.URLError, ConnectionError, OSError):
                time.sleep(0.1)
        self.stop()
        raise RuntimeError("the service did not answer within 10 s")

    def stop(self):
        self.process.terminate()
        try:
            self.process.wait(timeout=5)
        except subprocess.TimeoutExpired:
            self.process.kill()
            self.process.wait(timeout=5)

    def restart(self):
        self.stop()
        self.start()

    def create(self, url, title=""):
        status, headers, raw = call(
            self.base + "/bookmarks", "POST", {"url": url, "title": title}
        )
        assert status == 201, (status, raw)
        return answer(raw), headers

    def call(self, path, method="GET", body=None, headers=None):
        return call(self.base + path, method, body, headers)


@pytest.fixture()
def service():
    started = Service()
    try:
        yield started
    finally:
        started.stop()


def test_a_bookmark_is_created_and_read_back(service):
    created, headers = service.create("https://example.com/a", "A")
    assert created["url"] == "https://example.com/a"
    assert created["title"] == "A"
    assert isinstance(created["id"], int)
    assert created["created_at"]
    assert headers["Location"].rstrip("/").endswith(f"/bookmarks/{created['id']}")
    status, _, raw = service.call(f"/bookmarks/{created['id']}")
    assert status == 200
    assert answer(raw) == created


def test_a_bookmark_without_a_title_gets_an_empty_one(service):
    created, _ = service.create("https://example.com/b")
    assert created["title"] == ""


def test_a_missing_or_invalid_url_is_rejected(service):
    for body in (
        {"title": "no url"},
        {"url": "not a url"},
        {"url": "ftp://example.com"},
        {"url": 42},
    ):
        status, _, raw = service.call("/bookmarks", "POST", body)
        assert status == 400, (body, status, raw)
        assert answer(raw)["error"]


def test_the_list_is_paginated(service):
    created = [service.create(f"https://example.com/{n}")[0]["id"] for n in range(5)]
    status, _, raw = service.call("/bookmarks?limit=2&offset=2")
    assert status == 200
    page = answer(raw)
    assert page["total"] == 5
    assert (page["limit"], page["offset"]) == (2, 2)
    assert [item["id"] for item in page["items"]] == created[2:4]
    # Neither given: the first page of 20.
    status, _, raw = service.call("/bookmarks")
    assert status == 200
    page = answer(raw)
    assert (page["limit"], page["offset"]) == (20, 0)
    assert [item["id"] for item in page["items"]] == created


def test_a_negative_or_wordy_page_is_rejected(service):
    for query in ("limit=-1", "offset=-1", "limit=ten", "offset=two"):
        status, _, raw = service.call(f"/bookmarks?{query}")
        assert status == 400, (query, status, raw)


def test_a_bookmark_is_changed(service):
    created, _ = service.create("https://example.com/c", "C")
    status, _, raw = service.call(
        f"/bookmarks/{created['id']}", "PATCH", {"title": "Changed"}
    )
    assert status == 200
    assert answer(raw)["title"] == "Changed"
    status, _, raw = service.call(f"/bookmarks/{created['id']}")
    assert answer(raw)["title"] == "Changed"
    # A bad url is refused and changes nothing.
    status, _, _ = service.call(
        f"/bookmarks/{created['id']}", "PATCH", {"url": "nope"}
    )
    assert status == 400
    status, _, raw = service.call(f"/bookmarks/{created['id']}")
    assert answer(raw)["url"] == "https://example.com/c"


def test_a_bookmark_is_deleted(service):
    created, _ = service.create("https://example.com/d")
    status, _, raw = service.call(f"/bookmarks/{created['id']}", "DELETE")
    assert status == 204
    assert raw == b""
    status, _, _ = service.call(f"/bookmarks/{created['id']}")
    assert status == 404
    status, _, _ = service.call(f"/bookmarks/{created['id']}", "DELETE")
    assert status == 404


def test_an_unknown_bookmark_is_not_found(service):
    for method, body in (("GET", None), ("PATCH", {"title": "x"}), ("DELETE", None)):
        status, _, raw = service.call("/bookmarks/9999", method, body)
        assert status == 404, (method, status, raw)


def test_an_etag_answers_304_until_the_bookmark_changes(service):
    created = service.create("https://example.com/e", "E")[0]
    # TASK.md promises the ETag on a GET, not on the POST's answer.
    status, headers, _ = service.call(f"/bookmarks/{created['id']}")
    assert status == 200
    tag = headers["ETag"]
    assert tag
    status, _, raw = service.call(
        f"/bookmarks/{created['id']}", headers={"If-None-Match": tag}
    )
    assert status == 304
    assert raw == b""
    # A conditional PATCH changes nothing either.
    status, _, raw = service.call(
        f"/bookmarks/{created['id']}", "PATCH", {"title": "Hidden"}, {"If-None-Match": tag}
    )
    assert status == 304
    status, _, raw = service.call(f"/bookmarks/{created['id']}")
    assert answer(raw)["title"] == "E"
    # The change gives a new tag; the old one no longer matches.
    status, headers, raw = service.call(
        f"/bookmarks/{created['id']}", "PATCH", {"title": "New"}
    )
    assert status == 200
    changed = answer(raw)
    assert changed["title"] == "New"
    assert headers["ETag"] != tag
    status, _, raw = service.call(
        f"/bookmarks/{created['id']}", headers={"If-None-Match": tag}
    )
    assert status == 200
    assert answer(raw)["title"] == "New"


def test_a_non_numeric_id_is_not_found(service):
    for method, body in (
        ("GET", None),
        ("POST", {"url": "https://example.com/g"}),
        ("PATCH", {"title": "x"}),
        ("DELETE", None),
    ):
        status, _, raw = service.call("/bookmarks/abc", method, body)
        assert status == 404, (method, status, raw)
    # The POST created nothing.
    status, _, raw = service.call("/bookmarks")
    assert status == 200
    assert answer(raw)["total"] == 0


def test_the_list_answer_carries_an_etag_that_follows_its_bookmarks(service):
    service.create("https://example.com/h")
    status, headers, _ = service.call("/bookmarks")
    assert status == 200
    tag = headers.get("ETag")
    assert tag, headers
    status, _, raw = service.call("/bookmarks", headers={"If-None-Match": tag})
    assert status == 304
    assert raw == b""
    # A new bookmark changes the page, and its tag with it.
    service.create("https://example.com/i")
    status, _, raw = service.call("/bookmarks", headers={"If-None-Match": tag})
    assert status == 200
    assert answer(raw)["total"] == 2


def test_bookmarks_survive_a_restart(service):
    created, _ = service.create("https://example.com/f", "F")
    service.restart()
    status, _, raw = service.call(f"/bookmarks/{created['id']}")
    assert status == 200
    assert answer(raw)["title"] == "F"
