# Caching reverse proxy

Build a small caching reverse proxy in TypeScript for Node 22, in this
folder. Use only Node's standard library and the TypeScript compiler in the
image: no package install.

## Build and start

The checks build the project with:

```
tsc -p .
```

They start it with:

```
node dist/server.js --port PORT --origin http://127.0.0.1:ORIGIN
```

It listens on `127.0.0.1:PORT` and forwards every request to `ORIGIN` until
it is stopped. A missing or invalid argument prints a message on standard
error and exits with status 2. Standard output is not read.

## Forwarding

The proxy forwards the method, the path with its query, the headers and the
body to the origin, and answers with the origin's status, headers and body.
Hop-by-hop headers (`connection`, `keep-alive`, `transfer-encoding`,
`upgrade`) are not forwarded either way, and the proxy sets its own
`X-Cache` header on every answer it makes:

- `HIT`: answered from a stored answer
- `MISS`: forwarded without a stored answer
- `REVALIDATED`: a stored answer was checked with the origin before it was
  used
- `BYPASS`: forwarded without the cache being read or written

`GET` is the only method that can be stored. Every other method, `HEAD`
included, is forwarded and answered with `BYPASS`; a `POST`, `PUT`, `PATCH`
or `DELETE` whose origin answer is 2xx or 3xx also drops every stored answer
for the same path and query.

An origin that cannot be reached answers `502` with
`{"error": "..."}` as JSON.

## What is stored

A `GET` answer is stored only when

- its status is `200`, and
- its `Cache-Control` neither has `no-store` nor has `private`, and
- it has a lifetime: `s-maxage` when present, otherwise `max-age`, and
- its `Vary` is not `*`.

The lifetime is in seconds. A stored answer is fresh while the whole seconds
since it was received are less than its lifetime, so `max-age=0` is stale at
once. The origin's own `Age` and `Date` are not used for this. Answers with
any other status, a missing lifetime or `no-store`/`private` are forwarded
and not stored.

`Vary` names request headers whose values pick the stored answer: a stored
answer is only reused for a request that carries the same value for every
name in it, and a missing header counts as the empty string. Answers for
different values coexist; for example `Vary: Accept-Language` keeps one
answer per language. A request that asks for a variant never seen is a
`MISS`.

A `HIT` and a `REVALIDATED` answer carry `Age`, the whole seconds since the
stored answer was received (`0` on the first second). `MISS` and `BYPASS`
answers carry no `Age`.

## Conditional requests

A stored answer with an `ETag` answers a `GET` whose `If-None-Match` equals
that tag with `304`, no body, `X-Cache: HIT`, the stored `ETag`,
`Cache-Control` and `Age`. This needs no request to the origin. `*` matches
any stored tag.

A `GET` whose `Cache-Control` has `no-cache`, or whose `Pragma` is
`no-cache`, checks a stored answer with the origin even when it is fresh. A
stale stored answer is checked with the origin as well: the proxy sends the
origin `If-None-Match` with the stored `ETag` when there is one. The `304`
without a request to the origin above is for a fresh stored answer only: a
stale one is checked with the origin even when the client's `If-None-Match`
matches its `ETag`.

- When the origin answers `304`, the stored answer is refreshed from the
  `304`'s headers and its age starts again at `0`. A client whose
  `If-None-Match` equals the refreshed tag gets `304` with no body; every
  other client gets the stored status, headers and body. Both carry
  `X-Cache: REVALIDATED`.
- When the origin answers `200`, that answer replaces the stored one when it
  may be stored, and is answered with `X-Cache: REVALIDATED`.
- Any other origin answer is passed on and the stored answer stays.

A request with `Cache-Control: no-store` is answered with `BYPASS`: it
neither reads nor writes the cache.

## Concurrency

Requests that miss for the same method, path, query and headers while one
fetch for them is already on its way to the origin wait for that fetch:
the origin is asked once, and every waiting request is answered from its
result. The request that started the fetch answers `MISS`; the ones that
waited answer `HIT` when the result may be stored.
