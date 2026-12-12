"""Reading one line of a log into a record."""

import json
import re
from dataclasses import dataclass
from datetime import UTC, datetime, timedelta, timezone

MONTHS = {
    name: number
    for number, name in enumerate(
        ("Jan", "Feb", "Mar", "Apr", "May", "Jun",
         "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"),
        start=1,
    )
}

# nginx's combined format: remote address, two dashes, the time in brackets,
# the request in quotes, status and bytes, then the referer and the agent in
# quotes. The quoted fields may hold escaped characters.
NGINX = re.compile(
    r'^(?P<ip>\S+) \S+ \S+ \[(?P<time>[^\]]+)\] '
    r'"(?P<request>(?:[^"\\]|\\.)*)" '
    r'(?P<status>[0-9]{3}) (?P<bytes>[0-9]+|-) '
    r'"(?P<referer>(?:[^"\\]|\\.)*)" '
    r'"(?P<agent>(?:[^"\\]|\\.)*)"$'
)
NGINX_TIME = re.compile(
    r"^(?P<day>[0-9]{2})/(?P<month>[A-Za-z]{3})/(?P<year>[0-9]{4}):"
    r"(?P<hour>[0-9]{2}):(?P<minute>[0-9]{2}):(?P<second>[0-9]{2}) "
    r"(?P<sign>[+-])(?P<offhour>[0-9]{2}):?(?P<offminute>[0-9]{2})$"
)


@dataclass(frozen=True)
class Record:
    when: datetime
    ip: str
    method: str
    path: str
    status: int
    size: int
    agent: str


class BadLine(ValueError):
    """A line that is not a record."""


def unescape(text):
    """nginx's escapes in a quoted field: `\\"`, `\\\\` and `\\xHH`."""
    out = []
    i = 0
    while i < len(text):
        char = text[i]
        if char != "\\" or i + 1 == len(text):
            out.append(char)
            i += 1
            continue
        following = text[i + 1]
        if following == "x" and i + 3 < len(text):
            try:
                out.append(chr(int(text[i + 2:i + 4], 16)))
            except ValueError:
                out.append("\\x")
                i += 2
                continue
            i += 4
            continue
        out.append(following)
        i += 2
    return "".join(out)


def strip_query(target):
    return target.split("?", 1)[0]


def parse_time(text):
    """An ISO 8601 time with a UTC offset, as UTC."""
    try:
        when = datetime.fromisoformat(text)
    except ValueError as error:
        raise BadLine(f"time {text!r}: {error}") from error
    if when.tzinfo is None:
        raise BadLine(f"time {text!r} carries no offset")
    return when.astimezone(UTC)


def parse_nginx_time(text):
    found = NGINX_TIME.match(text)
    if not found:
        raise BadLine(f"time {text!r}")
    month = MONTHS.get(found.group("month"))
    if month is None:
        raise BadLine(f"month {found.group('month')!r}")
    offset = found.group("sign")
    sign = 1 if offset == "+" else -1
    minutes = sign * (
        int(found.group("offhour")) * 60 + int(found.group("offminute"))
    )
    return datetime(
        int(found.group("year")),
        month,
        int(found.group("day")),
        int(found.group("hour")),
        int(found.group("minute")),
        int(found.group("second")),
        tzinfo=timezone(timedelta(minutes=minutes)),
    ).astimezone(UTC)


def nginx_record(line):
    found = NGINX.match(line)
    if not found:
        raise BadLine("not an nginx combined line")
    when = parse_nginx_time(found.group("time"))
    request = unescape(found.group("request"))
    if request == "-":
        method, path = "-", "-"
    else:
        parts = request.split()
        if len(parts) < 2 or not parts[0] or not parts[1]:
            raise BadLine("no method and path in the request")
        method, path = parts[0], strip_query(parts[1])
    status = int(found.group("status"))
    if not 100 <= status <= 599:
        raise BadLine(f"status {status}")
    size = 0 if found.group("bytes") == "-" else int(found.group("bytes"))
    return Record(
        when=when,
        ip=found.group("ip"),
        method=method,
        path=path,
        status=status,
        size=size,
        agent=unescape(found.group("agent")),
    )


def _text(obj, key, required=True):
    value = obj.get(key)
    if value is None and not required:
        return ""
    if not isinstance(value, str):
        raise BadLine(f"{key} is not a string")
    return value


def _number(obj, key, default=None):
    value = obj.get(key, default)
    if value is None:
        raise BadLine(f"{key} is missing")
    if isinstance(value, bool) or not isinstance(value, int):
        raise BadLine(f"{key} is not a number")
    return value


def json_record(line):
    try:
        obj = json.loads(line)
    except ValueError as error:
        raise BadLine(f"JSON: {error}") from error
    if not isinstance(obj, dict):
        raise BadLine("JSON is not an object")
    when = parse_time(_text(obj, "time"))
    method = _text(obj, "method")
    path = strip_query(_text(obj, "path"))
    status = _number(obj, "status")
    if not 100 <= status <= 599:
        raise BadLine(f"status {status}")
    size = _number(obj, "bytes", default=0)
    if size < 0:
        raise BadLine(f"bytes {size}")
    return Record(
        when=when,
        ip=_text(obj, "remote_addr"),
        method=method,
        path=path,
        status=status,
        size=size,
        agent=_text(obj, "user_agent", required=False),
    )


READERS = {"nginx": nginx_record, "json": json_record}


def read_line(line, fmt):
    """The record a line holds, or None when it holds none."""
    line = line.rstrip("\r\n")
    if not line.strip():
        return None
    try:
        return READERS[fmt](line)
    except (BadLine, ValueError):
        return None
