# Cron next-run tool

Build a command-line tool in Rust, in this folder, that parses a five-field
cron expression and names the times it runs next in a time zone. Use only
Rust's standard library and the machine's zoneinfo database
(`/usr/share/zoneinfo`); the machine has no internet.

## Build and run

The checks build the project with:

```
cargo build --release
```

They run the binary at `target/release/cronnext` in two forms:

```
target/release/cronnext next --expr "*/15 * * * *" --from 2026-10-10T13:52:00Z --count 3 --tz Europe/Berlin
target/release/cronnext explain --expr "0 9 * JAN-MAR MON-FRI"
```

`next` writes one JSON object to standard output:

```
{"runs": ["2026-10-10T14:00:00+02:00", "2026-10-10T14:15:00+02:00", "2026-10-10T14:30:00+02:00"]}
```

`explain` writes one JSON object too:

```
{"expression": "0 9 * JAN-MAR MON-FRI",
 "fields": {
   "minute": {"text": "0", "values": [0]},
   "hour": {"text": "9", "values": [9]},
   "day_of_month": {"text": "*", "values": [1, 2, "…", 31]},
   "month": {"text": "JAN-MAR", "values": [1, 2, 3]},
   "day_of_week": {"text": "MON-FRI", "values": [1, 2, 3, 4, 5]}}}
```

(The `"…"` stands for the values in between; the real answer lists every
value.) `text` is the field as written, and `values` are its values in
increasing order, each once. `day_of_week` normalises its values: `7` is
listed as `0`, and a plain `*` lists 0 to 6. Standard output is only the
JSON; a refusal writes a message on standard error.

## Expressions

Five fields separated by spaces: minute, hour, day of month, month, day of
week. Each field is a comma-separated list of items:

- `*` every value
- `n` one value
- `a-b` every value from `a` to `b`, both included
- `*/s` every `s`-th value, starting at the field's first value
- `a-b/s` every `s`-th value in `a-b`, starting at `a`

`s` is at least 1, `a` is at most `b`, and every value lies in its field's
range: minute 0-59, hour 0-23, day of month 1-31, month 1-12, day of week
0-7. In the month field `JAN` to `DEC` name 1 to 12, and in the day-of-week
field `SUN` to `SAT` name 0 to 6, case-insensitively. `7` is Sunday too, and
both `0` and `7` are the same day. A name takes its numeric value in a
range, so `MON-SUN` is `1-0`: it runs backwards and is refused.

An item that is none of these forms, a value outside its range, a backward
range and a step of 0 are refused. A step on a bare value (`5/2`) is none of
these forms either and is refused.

A day of week `n` is the day `n` of the week with Sunday as 0. A day
matches the expression when it matches the day-of-month field, or when it
matches the day-of-week field, or both, unless exactly one of those two
fields is written as `*`: then only the other one counts. `*/2` is not `*`
here; only the plain `*` leaves the other field alone.

## Next run times

`--from` is an instant in RFC 3339 with `Z` or a numeric offset, and `--tz`
is a zone name under `/usr/share/zoneinfo` (`UTC` when omitted). Runs are
in local time in that zone and strictly after `--from`: a run at the same
minute as `--from` is not named. `--count` is how many runs are named, from
1 to 100, 1 by default.

Each run is the earlier instant when a local time happens twice, and local
times that do not exist are skipped, as the zone's offset rules say. Every
`runs` entry is the local wall-clock time with the zone's offset at that
instant (`+00:00` in UTC), seconds always `00`.

A missing or invalid option, an expression that is refused, a time without
an offset and a zone the machine does not know print a message on standard
error, print nothing on standard output and exit with status 2.

An expression that never runs within ten years, such as `0 0 30 2 *`, prints
a message on standard error, prints nothing on standard output and exits with
status 1.
