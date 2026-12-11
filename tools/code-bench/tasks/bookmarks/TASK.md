# Bookmarks HTTP service

Build a small HTTP service for bookmarks with Python 3 and SQLite, in this
folder. Use only Python's standard library: the machine has no internet.

## Build and start

The checks build the project with:

```
python3 -m compileall -q .
```

They start it with:

```
python3 server.py --port PORT --db PATH
```

`server.py` must listen on `127.0.0.1:PORT`, keep the bookmarks in the SQLite
file at `PATH` (created when it does not exist) and answer the requests below
until it is stopped. It must print nothing that matters: the checks talk HTTP
only.

## Requests

All request and answer bodies are JSON objects with `content-type:
application/json`, except `DELETE`'s empty answer.

- `POST /bookmarks` with `{"url": "...", "title": "..."}` adds a bookmark and
  answers `201` with the stored bookmark and a `Location` header that names it.
  `url` is required and must be an `http` or `https` URL; `title` is optional
  and defaults to the empty string. A missing or invalid field answers `400`
  with `{"error": "<what is wrong>"}`.
- `GET /bookmarks/{id}` answers `200` with the bookmark, or `404` with an
  error when there is none.
- `GET /bookmarks?limit=L&offset=O` answers `200` with
  `{"items": [...], "total": T, "limit": L, "offset": O}`. Bookmarks are
  ordered by `id`, oldest first. `limit` defaults to 20, at most 100, and
  `offset` defaults to 0; a negative or non-numeric value answers `400`.
  `total` is the number of bookmarks and does not depend on the page.
- `PATCH /bookmarks/{id}` with any of `url` and `title` changes them and
  answers `200` with the bookmark. The same validation as `POST` applies.
  An unknown `id` answers `404`.
- `DELETE /bookmarks/{id}` removes the bookmark and answers `204` with no
  body. An unknown `id` answers `404`.

A bookmark is answered as
`{"id": 1, "url": "https://example.com", "title": "Example", "created_at": "2026-12-07T10:00:00Z"}`
with `created_at` in UTC and an ISO 8601 time; its exact shape is otherwise up
to you.

Every answer to `GET` and `PATCH` carries an `ETag` header, a quoted string
that changes when the bookmark changes. A `GET` or `PATCH` with `If-None-Match`
that equals the current `ETag` answers `304` with no body.

The service keeps its bookmarks across restarts with the same `--db` file.
