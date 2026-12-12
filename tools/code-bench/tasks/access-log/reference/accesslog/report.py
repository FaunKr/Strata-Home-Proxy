"""Filters, the report, and its JSON and CSV forms."""

import csv
from collections import Counter
from datetime import UTC, datetime, timedelta

BUCKETS = {
    "1m": timedelta(minutes=1),
    "5m": timedelta(minutes=5),
    "15m": timedelta(minutes=15),
    "1h": timedelta(hours=1),
    "1d": timedelta(days=1),
}


class BadOption(ValueError):
    """A filter or a report option that cannot be read."""


def parse_statuses(text):
    """A status filter: codes, `a-b` ranges and `nxx` classes."""
    ranges = []
    for item in text.split(","):
        item = item.strip()
        if not item:
            raise BadOption(f"status list {text!r}")
        try:
            if len(item) == 3 and item[1:].lower() == "xx" and item[0].isdigit():
                start, end = int(item[0]) * 100, int(item[0]) * 100 + 99
            elif "-" in item:
                left, right = item.split("-", 1)
                start, end = int(left), int(right)
            else:
                start = end = int(item)
        except ValueError as error:
            raise BadOption(f"status {item!r}") from error
        if not (100 <= start <= end <= 599):
            raise BadOption(f"status {item!r}")
        ranges.append((start, end))
    return ranges


def parse_moment(text):
    """An ISO 8601 time with a UTC offset."""
    try:
        when = datetime.fromisoformat(text)
    except ValueError as error:
        raise BadOption(f"time {text!r}") from error
    if when.tzinfo is None:
        raise BadOption(f"time {text!r} carries no offset")
    return when.astimezone(UTC)


class Filters:
    def __init__(self, since=None, until=None, methods=None, statuses=None, prefix=None):
        self.since = parse_moment(since) if since else None
        self.until = parse_moment(until) if until else None
        self.methods = set(methods.split(",")) if methods else None
        self.statuses = parse_statuses(statuses) if statuses else None
        self.prefix = prefix

    def keeps(self, record):
        if self.since is not None and record.when < self.since:
            return False
        if self.until is not None and record.when >= self.until:
            return False
        if self.methods is not None and record.method not in self.methods:
            return False
        if self.statuses is not None and not any(
            start <= record.status <= end for start, end in self.statuses
        ):
            return False
        return self.prefix is None or record.path.startswith(self.prefix)


def _utc(when):
    return when.strftime("%Y-%m-%dT%H:%M:%SZ")


def bucket_start(when, size):
    """The start of the UTC bucket `when` falls in."""
    seconds = int(when.timestamp())
    width = int(size.total_seconds())
    return datetime.fromtimestamp(seconds - seconds % width, UTC)


def top_value(record, field):
    if field == "ip":
        return record.ip
    if field == "path":
        return record.path
    if field == "method":
        return record.method
    if field == "status":
        return str(record.status)
    return record.agent


def report(records, skipped, filters, bucket=None, top=None, top_n=5):
    matched = [record for record in records if filters.keeps(record)]
    result = {
        "records": len(records),
        "matched": len(matched),
        "skipped": skipped,
        "bytes": sum(record.size for record in matched),
        "statuses": {
            str(code): count
            for code, count in sorted(Counter(r.status for r in matched).items())
        },
        "methods": dict(sorted(Counter(r.method for r in matched).items())),
    }
    if bucket is not None:
        size = BUCKETS[bucket]
        counts = Counter()
        sizes = Counter()
        for record in matched:
            start = bucket_start(record.when, size)
            counts[start] += 1
            sizes[start] += record.size
        result["buckets"] = [
            {"start": _utc(start), "count": counts[start], "bytes": sizes[start]}
            for start in sorted(counts)
        ]
    if top is not None:
        counts = Counter(top_value(record, top) for record in matched)
        items = sorted(counts.items(), key=lambda pair: (-pair[1], pair[0]))
        result["top"] = {
            "field": top,
            "items": [{"value": value, "count": count} for value, count in items[:top_n]],
        }
    return result


def write_csv(result, out):
    writer = csv.writer(out, lineterminator="\n")
    if "buckets" in result:
        writer.writerow(["start", "count", "bytes"])
        for bucket in result["buckets"]:
            writer.writerow([bucket["start"], bucket["count"], bucket["bytes"]])
        return
    writer.writerow(["value", "count"])
    for item in result["top"]["items"]:
        writer.writerow([item["value"], item["count"]])
