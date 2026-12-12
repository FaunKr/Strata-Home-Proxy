# Access-log analyser

Build a command-line analyser for web-server access logs with Python 3, in
this folder. Use only Python's standard library: the machine has no internet.

## Build and run

The checks build the project with:

```
python3 -m compileall -q .
```

They run it with:

```
python3 -m accesslog [OPTIONS] [FILE ...]
```

`accesslog` is the package they start. With no `FILE`, or with `-`, it reads
standard input; several files are read in the order given. Standard output is
the report, standard error only a message for a bad invocation.

## Records

By default (`--format nginx`) every line is one record in nginx's combined
format:

```
127.0.0.1 - - [10/Oct/2026:13:55:36 +0000] "GET /a?b=1 HTTP/1.1" 200 123 "-" "curl/8.0"
```

The quoted fields may contain backslash escapes (`\"`, `\\`). A request of
`-` (a malformed request line) is still a record, with method `-` and path
`-`. A `-` in the byte count means 0.

With `--format json`, every line is one JSON object:

- `time`: required, ISO 8601 with a UTC offset, such as
  `2026-10-10T13:55:36+02:00` or `2026-10-10T11:55:36Z`
- `remote_addr`, `method`, `path`, `status`: required; `status` is a number
- `bytes`: optional number, `0` when missing
- `user_agent`: optional, empty when missing

Other keys are ignored. A line that is not a record, blank lines included,
is *skipped*: it counts in `skipped` and in no other number, and it never
makes the run fail. A status outside 100-599 is not a record: that line is
skipped too.

The path is the request target without its query string (`/a?b=1` is `/a`);
every count, bucket, prefix and top list uses that path.

## Filters

- `--since TIME` keeps records at or after `TIME`; `--until TIME` keeps
  records strictly before it. `TIME` is ISO 8601 with a UTC offset. Without
  one the invocation is refused.
- `--method LIST` keeps the listed methods, comma-separated, compared
  exactly (`GET,POST`).
- `--status LIST` keeps the listed status codes: comma-separated codes
  (`404`), inclusive ranges (`500-599`) and classes (`2xx`). A code outside
  100-599 or an unknown shape is refused.
- `--path-prefix PREFIX` keeps records whose path starts with `PREFIX`.

Filters combine: a record must match every one given.

## Report

Standard output is one JSON object (`--output json`, the default):

```
{
  "records": 12,
  "matched": 7,
  "skipped": 2,
  "bytes": 1234,
  "statuses": {"200": 4, "404": 3},
  "methods": {"GET": 6, "POST": 1}
}
```

`records` is every parsed record before the filters, `matched` the records
the filters kept, `skipped` the lines that were not records, and `bytes` the
sum over matching records. `statuses` and `methods` count the matching
records, with their keys sorted: statuses as decimal strings in numeric
order, methods alphabetically.

`--bucket SIZE` adds a time series, with `SIZE` one of `1m`, `5m`, `15m`,
`1h` or `1d`:

```
"buckets": [{"start": "2026-10-10T13:55:00Z", "count": 3, "bytes": 90}]
```

Buckets are aligned to UTC (`1h` starts on the hour, `1d` at midnight) and
hold the matching records' instants; a bucket with no record is left out and
the rest stay in time order. `start` is in UTC with a `Z`.

`--top FIELD` adds a list, with `FIELD` one of `ip`, `path`, `method`,
`status` or `ua`:

```
"top": {"field": "path", "items": [{"value": "/a", "count": 4}]}
```

Items are ordered by count, highest first, and among equal counts by value,
smallest first. `--top-n N` (default 5) is how many items are kept; `N` is at
least 1. A missing user agent is the empty string.

`--output csv` prints one table instead of the JSON object, and needs
exactly one of `--bucket` and `--top`:

```
start,count,bytes
2026-10-10T13:55:00Z,3,90
```

```
value,count
/a,4
```

Fields that need quoting are quoted as CSV does, with a header line first
and one line per row.

## Refusals

An unknown option or value, a time without an offset, a file that cannot be
read, or `--output csv` without exactly one of `--bucket` and `--top` prints
a message on standard error, prints nothing on standard output and exits
with status 2.
