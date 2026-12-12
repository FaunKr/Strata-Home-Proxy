"""Black-box checks of the access-log analyser.

The checks run `python3 -m accesslog` in the project folder, as TASK.md names
it, and read only its output.
"""

import csv
import io
import json
import subprocess
import sys

import pytest


@pytest.fixture(scope="session", autouse=True)
def built():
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


def run(*args, stdin=None):
    """The analyser's answer: its status, standard output and error."""
    return subprocess.run(
        [sys.executable, "-m", "accesslog", *args],
        input=stdin,
        capture_output=True,
        text=True,
        timeout=30,
    )


def answer(*args, stdin=None):
    result = run(*args, stdin=stdin)
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def log(*lines):
    return "\n".join(lines) + "\n"


def nginx(when, method="GET", path="/a", status=200, size=10, agent="curl/8.0", ip="10.0.0.1"):
    return (
        f'{ip} - - [{when}] "{method} {path} HTTP/1.1" {status} {size} '
        f'"-" "{agent}"'
    )


def write(tmp_path, text, name="access.log"):
    path = tmp_path / name
    path.write_text(text, encoding="utf-8")
    return str(path)


def test_a_nginx_log_is_summarised(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:13:55:36 +0000", "GET", "/a?b=1", 200, 100),
            nginx("10/Oct/2026:13:56:00 +0000", "POST", "/b", 201, 20),
            nginx("10/Oct/2026:13:57:00 +0000", "GET", "/a", 404, "-", "wget"),
        ),
    )
    result = answer(path)
    assert result == {
        "records": 3,
        "matched": 3,
        "skipped": 0,
        "bytes": 120,
        "statuses": {"200": 1, "201": 1, "404": 1},
        "methods": {"GET": 2, "POST": 1},
    }


def test_a_json_log_is_summarised_with_its_own_fields(tmp_path):
    path = write(
        tmp_path,
        log(
            json.dumps({
                "time": "2026-10-10T13:55:36+02:00",
                "remote_addr": "10.0.0.1",
                "method": "GET",
                "path": "/a?x=1",
                "status": 200,
                "bytes": 7,
                "user_agent": "curl",
                "extra": "ignored",
            }),
            json.dumps({
                "time": "2026-10-10T11:56:00Z",
                "remote_addr": "10.0.0.2",
                "method": "DELETE",
                "path": "/b",
                "status": 204,
            }),
        ),
        name="access.jsonl",
    )
    result = answer("--format", "json", path)
    assert result["records"] == 2
    assert result["bytes"] == 7
    assert result["statuses"] == {"200": 1, "204": 1}
    assert result["methods"] == {"DELETE": 1, "GET": 1}


def test_a_broken_line_is_counted_and_left_out(tmp_path):
    path = write(
        tmp_path,
        "not a line\n"
        + nginx("10/Oct/2026:13:55:36 +0000")
        + "\n\n"
        + "{\"time\": \"nonsense\"}\n"
        + nginx("10/Oct/2026:13:55:36 +0000", status=99)
        + "\n",
    )
    result = answer(path)
    assert (result["records"], result["matched"], result["skipped"]) == (1, 1, 4)


def test_a_record_without_bytes_counts_zero(tmp_path):
    path = write(
        tmp_path,
        log(json.dumps({
            "time": "2026-10-10T11:00:00Z",
            "remote_addr": "10.0.0.1",
            "method": "GET",
            "path": "/a",
            "status": 200,
        })),
        name="access.jsonl",
    )
    result = answer("--format", "json", path)
    assert result["bytes"] == 0


def test_the_filters_leave_out_records_they_do_not_match(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:13:55:36 +0000", "GET", "/api/a", 200, 1),
            nginx("10/Oct/2026:13:55:37 +0000", "GET", "/api/b", 500, 2),
            nginx("10/Oct/2026:13:55:38 +0000", "POST", "/api/c", 200, 4),
            nginx("10/Oct/2026:13:55:39 +0000", "GET", "/other", 200, 8),
        ),
    )
    result = answer(
        "--method", "GET", "--status", "2xx", "--path-prefix", "/api", path
    )
    assert (result["records"], result["matched"], result["bytes"]) == (4, 1, 1)
    assert result["statuses"] == {"200": 1}
    assert result["methods"] == {"GET": 1}


def test_the_time_window_includes_since_and_excludes_until(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000"),
            nginx("10/Oct/2026:10:01:00 +0000"),
            nginx("10/Oct/2026:10:02:00 +0000"),
        ),
    )
    result = answer(
        "--since", "2026-10-10T10:01:00Z", "--until", "2026-10-10T10:02:00Z", path
    )
    assert (result["records"], result["matched"]) == (3, 1)


def test_a_non_utc_timestamp_is_read_as_an_instant(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:13:55:36 +0200"),
            nginx("10/Oct/2026:11:55:36 +0000"),
            nginx("10/Oct/2026:11:55:35 +0000"),
        ),
    )
    result = answer(
        "--since", "2026-10-10T11:55:36Z",
        "--until", "2026-10-10T11:55:37Z",
        "--bucket", "1h",
        path,
    )
    assert result["matched"] == 2
    assert result["buckets"] == [
        {"start": "2026-10-10T11:00:00Z", "count": 2, "bytes": 20}
    ]


def test_buckets_align_to_utc_and_leave_empty_ones_out(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:59:59 +0000", size=5),
            nginx("10/Oct/2026:11:00:00 +0000", size=7),
            nginx("10/Oct/2026:11:59:00 +0000", size=11),
        ),
    )
    result = answer("--bucket", "1h", path)
    assert result["buckets"] == [
        {"start": "2026-10-10T10:00:00Z", "count": 1, "bytes": 5},
        {"start": "2026-10-10T11:00:00Z", "count": 2, "bytes": 18},
    ]


def test_the_top_list_breaks_ties_by_value(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", path="/b"),
            nginx("10/Oct/2026:10:00:01 +0000", path="/a"),
            nginx("10/Oct/2026:10:00:02 +0000", path="/b"),
            nginx("10/Oct/2026:10:00:03 +0000", path="/a"),
            nginx("10/Oct/2026:10:00:04 +0000", path="/c"),
        ),
    )
    result = answer("--top", "path", "--top-n", "2", path)
    assert result["top"] == {
        "field": "path",
        "items": [{"value": "/a", "count": 2}, {"value": "/b", "count": 2}],
    }


def test_the_path_loses_its_query_string(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", path="/a?x=1"),
            nginx("10/Oct/2026:10:00:01 +0000", path="/a?x=2"),
            nginx("10/Oct/2026:10:00:02 +0000", path="/a"),
        ),
    )
    result = answer("--top", "path", "--path-prefix", "/a", path)
    assert result["top"]["items"] == [{"value": "/a", "count": 3}]


def test_the_top_list_counts_a_method(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", "POST", status=201),
            nginx("10/Oct/2026:10:00:01 +0000", "GET", status=201),
            nginx("10/Oct/2026:10:00:02 +0000", "GET", status=500),
        ),
    )
    assert answer("--top", "method", path)["top"]["items"] == [
        {"value": "GET", "count": 2},
        {"value": "POST", "count": 1},
    ]


def test_the_top_list_counts_a_status(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", "POST", status=201),
            nginx("10/Oct/2026:10:00:01 +0000", "GET", status=201),
            nginx("10/Oct/2026:10:00:02 +0000", "GET", status=500),
        ),
    )
    assert answer("--top", "status", path)["top"]["items"] == [
        {"value": "201", "count": 2},
        {"value": "500", "count": 1},
    ]


def test_the_top_list_counts_an_address(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", ip="10.0.0.2"),
            nginx("10/Oct/2026:10:00:01 +0000", ip="10.0.0.1"),
            nginx("10/Oct/2026:10:00:02 +0000", ip="10.0.0.2"),
        ),
    )
    assert answer("--top", "ip", path)["top"] == {
        "field": "ip",
        "items": [
            {"value": "10.0.0.2", "count": 2},
            {"value": "10.0.0.1", "count": 1},
        ],
    }


def test_a_method_list_keeps_every_listed_method(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", "GET"),
            nginx("10/Oct/2026:10:00:01 +0000", "POST"),
            nginx("10/Oct/2026:10:00:02 +0000", "DELETE"),
        ),
    )
    result = answer("--method", "GET,POST", path)
    assert (result["records"], result["matched"]) == (3, 2)
    assert result["methods"] == {"GET": 1, "POST": 1}


def test_several_files_are_read_in_the_order_given(tmp_path):
    first = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", path="/a", size=1),
            nginx("10/Oct/2026:10:00:01 +0000", path="/b", size=2),
        ),
        name="first.log",
    )
    second = write(
        tmp_path,
        log(nginx("10/Oct/2026:10:00:02 +0000", path="/c", size=4)),
        name="second.log",
    )
    result = answer(
        first,
        "-",
        second,
        stdin=log(nginx("10/Oct/2026:10:00:03 +0000", path="/d", size=8)),
    )
    assert (result["records"], result["matched"], result["bytes"]) == (4, 4, 15)
    assert answer("--top", "path", first, second)["top"]["items"] == [
        {"value": "/a", "count": 1},
        {"value": "/b", "count": 1},
        {"value": "/c", "count": 1},
    ]


def test_the_5m_15m_and_1d_buckets_align_to_utc(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:02:00 +0000", size=1),
            nginx("10/Oct/2026:10:07:00 +0000", size=2),
            nginx("10/Oct/2026:23:59:00 +0000", size=4),
            nginx("11/Oct/2026:00:01:00 +0000", size=8),
        ),
    )
    assert answer("--bucket", "5m", path)["buckets"] == [
        {"start": "2026-10-10T10:00:00Z", "count": 1, "bytes": 1},
        {"start": "2026-10-10T10:05:00Z", "count": 1, "bytes": 2},
        {"start": "2026-10-10T23:55:00Z", "count": 1, "bytes": 4},
        {"start": "2026-10-11T00:00:00Z", "count": 1, "bytes": 8},
    ]
    assert answer("--bucket", "15m", path)["buckets"] == [
        {"start": "2026-10-10T10:00:00Z", "count": 2, "bytes": 3},
        {"start": "2026-10-10T23:45:00Z", "count": 1, "bytes": 4},
        {"start": "2026-10-11T00:00:00Z", "count": 1, "bytes": 8},
    ]
    assert answer("--bucket", "1d", path)["buckets"] == [
        {"start": "2026-10-10T00:00:00Z", "count": 3, "bytes": 7},
        {"start": "2026-10-11T00:00:00Z", "count": 1, "bytes": 8},
    ]


def test_statuses_are_listed_in_numeric_order(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:00 +0000", status=500),
            nginx("10/Oct/2026:10:00:01 +0000", status=200),
            nginx("10/Oct/2026:10:00:02 +0000", status=404),
        ),
    )
    assert list(answer(path)["statuses"]) == ["200", "404", "500"]


def test_csv_prints_the_buckets(tmp_path):
    path = write(
        tmp_path,
        log(
            nginx("10/Oct/2026:10:00:10 +0000"),
            nginx("10/Oct/2026:10:01:10 +0000"),
        ),
    )
    result = run("--bucket", "1m", "--output", "csv", path)
    assert result.returncode == 0, result.stderr
    rows = list(csv.reader(io.StringIO(result.stdout)))
    assert rows[0] == ["start", "count", "bytes"]
    assert rows[1:] == [
        ["2026-10-10T10:00:00Z", "1", "10"],
        ["2026-10-10T10:01:00Z", "1", "10"],
    ]


def test_csv_quotes_a_value_with_a_comma(tmp_path):
    path = write(
        tmp_path,
        log(nginx("10/Oct/2026:10:00:00 +0000", path="/a,b")),
    )
    result = run("--top", "path", "--output", "csv", path)
    assert result.returncode == 0, result.stderr
    rows = list(csv.reader(io.StringIO(result.stdout)))
    assert rows == [["value", "count"], ["/a,b", "1"]]


def test_csv_needs_exactly_one_table(tmp_path):
    path = write(tmp_path, log(nginx("10/Oct/2026:10:00:00 +0000")))
    for args in ((), ("--bucket", "1m", "--top", "path")):
        result = run("--output", "csv", *args, path)
        assert result.returncode == 2, (args, result.stdout)
        assert result.stderr
        assert result.stdout == ""


def test_a_bad_option_is_refused(tmp_path):
    path = write(tmp_path, log(nginx("10/Oct/2026:10:00:00 +0000")))
    for args in (
        ("--status", "2x"),
        ("--status", "600"),
        ("--status", "500-400"),
        ("--top-n", "0"),
        ("--top", "referer"),
        ("--bucket", "2m"),
        ("--format", "apache"),
        ("--since", "2026-10-10T10:00:00"),
        ("--until", "yesterday"),
    ):
        result = run(*args, path)
        assert result.returncode == 2, (args, result.stdout)
        assert result.stderr, args
        assert result.stdout == ""


def test_a_missing_file_is_an_error(tmp_path):
    result = run(str(tmp_path / "missing.log"))
    assert result.returncode == 2
    assert result.stderr
    assert result.stdout == ""


def test_standard_input_is_read_without_a_file(tmp_path):
    text = log(
        nginx("10/Oct/2026:10:00:00 +0000"),
        nginx("10/Oct/2026:10:00:01 +0000"),
    )
    assert answer(stdin=text)["matched"] == 2
    assert answer("-", stdin=text)["matched"] == 2


def test_a_missing_request_is_still_a_record(tmp_path):
    path = write(
        tmp_path,
        log('10.0.0.1 - - [10/Oct/2026:10:00:00 +0000] "-" 400 5 "-" "-"'),
    )
    result = answer("--top", "method", path)
    assert (result["records"], result["matched"]) == (1, 1)
    assert result["top"]["items"] == [{"value": "-", "count": 1}]


def test_an_escaped_quote_in_the_request_and_agent_is_read(tmp_path):
    path = write(
        tmp_path,
        log(
            r'10.0.0.1 - - [10/Oct/2026:10:00:00 +0000] '
            r'"GET /a\"b HTTP/1.1" 200 5 "-" "agent/\"quoted\""'
        ),
    )
    result = answer("--top", "ua", path)
    assert result["top"]["items"] == [{"value": 'agent/"quoted"', "count": 1}]
    assert answer("--top", "path", path)["top"]["items"] == [
        {"value": '/a"b', "count": 1}
    ]
