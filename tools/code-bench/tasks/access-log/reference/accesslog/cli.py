"""The command line: read the logs, filter, write the report."""

import argparse
import json
import sys

from .records import read_line
from .report import BUCKETS, BadOption, Filters, report, write_csv


def parser():
    found = argparse.ArgumentParser(
        prog="accesslog", description="Summarise access logs."
    )
    found.add_argument("files", nargs="*", metavar="FILE")
    found.add_argument("--format", choices=("nginx", "json"), default="nginx")
    found.add_argument("--since")
    found.add_argument("--until")
    found.add_argument("--method")
    found.add_argument("--status")
    found.add_argument("--path-prefix")
    found.add_argument("--bucket", choices=tuple(BUCKETS))
    found.add_argument("--top", choices=("ip", "path", "method", "status", "ua"))
    found.add_argument("--top-n", type=int, default=5, dest="top_n")
    found.add_argument("--output", choices=("json", "csv"), default="json")
    return found


def lines(files):
    """Every line of the files in order; `-` is standard input."""
    if not files:
        yield from sys.stdin
        return
    for path in files:
        if path == "-":
            yield from sys.stdin
            continue
        with open(path, encoding="utf-8", errors="replace") as handle:
            yield from handle


def main(argv):
    args = parser().parse_args(argv)
    try:
        if args.top_n < 1:
            raise BadOption("--top-n must be at least 1")
        if args.output == "csv" and (args.bucket is None) == (args.top is None):
            raise BadOption("--output csv needs exactly one of --bucket and --top")
        filters = Filters(
            since=args.since,
            until=args.until,
            methods=args.method,
            statuses=args.status,
            prefix=args.path_prefix,
        )
        records, skipped = [], 0
        for line in lines(args.files):
            record = read_line(line, args.format)
            if record is None:
                skipped += 1
            else:
                records.append(record)
    except (BadOption, OSError) as error:
        print(f"accesslog: {error}", file=sys.stderr)
        return 2

    result = report(
        records,
        skipped,
        filters,
        bucket=args.bucket,
        top=args.top,
        top_n=args.top_n,
    )
    if args.output == "csv":
        write_csv(result, sys.stdout)
    else:
        sys.stdout.write(json.dumps(result, ensure_ascii=False) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
