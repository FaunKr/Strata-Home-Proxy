#!/usr/bin/env python3
"""The reference solution of the bookmarks task: an HTTP service with SQLite.

  python3 server.py --port PORT --db PATH

Answers the requests TASK.md names on 127.0.0.1:PORT, keeps the bookmarks in
the SQLite file at PATH and carries an ETag per bookmark.
"""

import argparse
import hashlib
import json
import sqlite3
import threading
from datetime import datetime, timezone
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, urlsplit

SCHEMA = """CREATE TABLE IF NOT EXISTS bookmarks (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    url TEXT NOT NULL,
    title TEXT NOT NULL DEFAULT '',
    created_at TEXT NOT NULL
)"""
DEFAULT_LIMIT = 20
MAX_LIMIT = 100


class Store:
    """The bookmarks in the SQLite file; one lock for all threads."""

    def __init__(self, path):
        self.lock = threading.RLock()
        self.db = sqlite3.connect(path, check_same_thread=False)
        self.db.row_factory = sqlite3.Row
        with self.lock:
            self.db.execute(SCHEMA)
            self.db.commit()

    def row(self, bookmark_id):
        with self.lock:
            row = self.db.execute(
                "SELECT * FROM bookmarks WHERE id = ?", (bookmark_id,)
            ).fetchone()
        return dict(row) if row is not None else None

    def page(self, limit, offset):
        with self.lock:
            total = self.db.execute("SELECT COUNT(*) FROM bookmarks").fetchone()[0]
            rows = self.db.execute(
                "SELECT * FROM bookmarks ORDER BY id LIMIT ? OFFSET ?",
                (limit, offset),
            ).fetchall()
        return [dict(row) for row in rows], total

    def add(self, url, title):
        created = datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")
        with self.lock:
            cursor = self.db.execute(
                "INSERT INTO bookmarks (url, title, created_at) VALUES (?, ?, ?)",
                (url, title, created),
            )
            self.db.commit()
            bookmark_id = cursor.lastrowid
        return self.row(bookmark_id)

    def update(self, bookmark_id, fields):
        with self.lock:
            if "url" in fields:
                self.db.execute(
                    "UPDATE bookmarks SET url = ? WHERE id = ?",
                    (fields["url"], bookmark_id),
                )
            if "title" in fields:
                self.db.execute(
                    "UPDATE bookmarks SET title = ? WHERE id = ?",
                    (fields["title"], bookmark_id),
                )
            self.db.commit()
        return self.row(bookmark_id)

    def delete(self, bookmark_id):
        with self.lock:
            cursor = self.db.execute(
                "DELETE FROM bookmarks WHERE id = ?", (bookmark_id,)
            )
            self.db.commit()
        return cursor.rowcount > 0


def bad_url(url):
    """Why `url` is not an http or https URL, or None."""
    if not isinstance(url, str):
        return "url must be a string"
    parts = urlsplit(url)
    if parts.scheme not in ("http", "https"):
        return "url must start with http:// or https://"
    if not parts.netloc or any(c.isspace() for c in url):
        return "url must name a host"
    return None


def fields(body, partial):
    """The bookmark fields of a request body, or the reason they are wrong."""
    if not isinstance(body, dict):
        return None, "the body must be a JSON object"
    if not partial or "url" in body:
        if "url" not in body:
            return None, "url is required"
        why = bad_url(body["url"])
        if why is not None:
            return None, why
    if "title" in body and not isinstance(body["title"], str):
        return None, "title must be a string"
    changed = {name: body[name] for name in ("url", "title") if name in body}
    if not changed:
        return None, "url or title is required"
    changed.setdefault("title", "")
    return changed, None


def etag(bookmark):
    data = json.dumps(bookmark, sort_keys=True).encode()
    return '"' + hashlib.sha256(data).hexdigest()[:16] + '"'


def page_numbers(query):
    """`limit` and `offset` from the query, or the reason they are wrong."""
    values = {}
    for name, default, largest in (
        ("limit", DEFAULT_LIMIT, MAX_LIMIT),
        ("offset", 0, None),
    ):
        raw = query.get(name, [None])[0]
        if raw is None:
            values[name] = default
            continue
        try:
            number = int(raw)
        except (TypeError, ValueError):
            return None, f"{name} must be a whole number"
        if number < 0:
            return None, f"{name} must not be negative"
        values[name] = min(number, largest) if largest is not None else number
    return values, None


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    store = None

    def answer(self, code, body=None, headers=None):
        data = b"" if body is None else json.dumps(body).encode()
        self.send_response(code)
        for name, value in (headers or {}).items():
            self.send_header(name, value)
        if body is not None:
            self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        if data:
            self.wfile.write(data)

    def error(self, code, why):
        self.answer(code, {"error": why})

    def body(self):
        length = int(self.headers.get("content-length") or 0)
        raw = self.rfile.read(length) if length else b""
        try:
            return json.loads(raw or b"{}")
        except ValueError:
            return None

    def parts(self):
        """The bookmark id of the path, if the path names one."""
        path = urlsplit(self.path).path.rstrip("/")
        if path == "/bookmarks":
            return None
        if path.startswith("/bookmarks/"):
            try:
                return int(path[len("/bookmarks/"):])
            except ValueError:
                return "other"
        return "other"

    def unchanged(self, value):
        """Whether `If-None-Match` matches `value`'s tag, answered as 304 then."""
        tag = etag(value)
        if self.headers.get("if-none-match") != tag:
            return False
        self.send_response(304)
        self.send_header("etag", tag)
        self.end_headers()
        return True

    def do_GET(self):
        bookmark_id = self.parts()
        if bookmark_id == "other":
            self.error(404, "no such path")
            return
        if bookmark_id is None:
            numbers, why = page_numbers(parse_qs(urlsplit(self.path).query))
            if why is not None:
                self.error(400, why)
                return
            items, total = self.store.page(numbers["limit"], numbers["offset"])
            page = {
                "items": items,
                "total": total,
                "limit": numbers["limit"],
                "offset": numbers["offset"],
            }
            # Every GET carries a tag, the list too; a new bookmark changes it.
            if not self.unchanged(page):
                self.answer(200, page, {"etag": etag(page)})
            return
        bookmark = self.store.row(bookmark_id)
        if bookmark is None:
            self.error(404, "no such bookmark")
            return
        if not self.unchanged(bookmark):
            self.answer(200, bookmark, {"etag": etag(bookmark)})

    def do_POST(self):
        if self.parts() != None:  # noqa: E711 - only /bookmarks takes one
            self.error(404, "no such path")
            return
        changed, why = fields(self.body(), partial=False)
        if why is not None:
            self.error(400, why)
            return
        bookmark = self.store.add(changed["url"], changed["title"])
        self.answer(
            201,
            bookmark,
            {
                "location": f"/bookmarks/{bookmark['id']}",
                "etag": etag(bookmark),
            },
        )

    def do_PATCH(self):
        bookmark_id = self.parts()
        if bookmark_id in (None, "other"):
            self.error(404, "no such bookmark")
            return
        bookmark = self.store.row(bookmark_id)
        if bookmark is None:
            self.error(404, "no such bookmark")
            return
        if self.unchanged(bookmark):
            return
        changed, why = fields(self.body(), partial=True)
        if why is not None:
            self.error(400, why)
            return
        bookmark = self.store.update(bookmark_id, changed)
        self.answer(200, bookmark, {"etag": etag(bookmark)})

    def do_DELETE(self):
        bookmark_id = self.parts()
        if bookmark_id in (None, "other"):
            self.error(404, "no such bookmark")
            return
        if not self.store.delete(bookmark_id):
            self.error(404, "no such bookmark")
            return
        self.answer(204)

    def log_message(self, fmt, *args):
        pass


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--db", required=True)
    args = parser.parse_args()
    Handler.store = Store(args.db)
    server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
    server.serve_forever()


if __name__ == "__main__":
    main()
