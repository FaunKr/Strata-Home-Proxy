"""Black-box checks of the cron next-run tool.

The checks build the project with `cargo build --release` and run
`target/release/cronnext`, as TASK.md names it, and read only its output.
"""

import json
import os
import subprocess

import pytest

BINARY = os.path.join("target", "release", "cronnext")


@pytest.fixture(scope="session", autouse=True)
def built():
    """TASK.md's build command: a project that does not compile scores nothing."""
    result = subprocess.run(
        ["cargo", "build", "--release"],
        capture_output=True,
        text=True,
        timeout=300,
    )
    if result.returncode != 0:
        raise RuntimeError(
            "the build failed: " + (result.stdout + result.stderr)[-2000:]
        )


def tool(*args):
    return subprocess.run(
        [BINARY, *args], capture_output=True, text=True, timeout=60
    )


def output(*args):
    result = tool(*args)
    assert result.returncode == 0, result.stderr
    return json.loads(result.stdout)


def runs(expression, start, count=1, zone=None):
    args = ["next", "--expr", expression, "--from", start, "--count", str(count)]
    if zone is not None:
        args += ["--tz", zone]
    return output(*args)["runs"]


def test_the_next_runs_follow_the_minute_field():
    assert runs("*/15 * * * *", "2026-10-10T13:52:00Z", 3) == [
        "2026-10-10T14:00:00+00:00",
        "2026-10-10T14:15:00+00:00",
        "2026-10-10T14:30:00+00:00",
    ]


def test_explain_names_every_field_and_its_values():
    assert output("explain", "--expr", "5,35 8-10 * * *") == {
        "expression": "5,35 8-10 * * *",
        "fields": {
            "minute": {"text": "5,35", "values": [5, 35]},
            "hour": {"text": "8-10", "values": [8, 9, 10]},
            "day_of_month": {"text": "*", "values": list(range(1, 32))},
            "month": {"text": "*", "values": list(range(1, 13))},
            "day_of_week": {"text": "*", "values": list(range(0, 7))},
        },
    }


def test_names_are_read_in_the_month_and_weekday_fields():
    explained = output("explain", "--expr", "0 9 * JAN-MAR MON-FRI")
    assert explained["fields"]["month"]["values"] == [1, 2, 3]
    assert explained["fields"]["day_of_week"]["values"] == [1, 2, 3, 4, 5]
    # 2026-01-02 is a Friday; 09:00 has passed, so Monday the 5th is next.
    assert runs("0 9 * JAN-MAR MON-FRI", "2026-01-02T10:00:00Z", 2) == [
        "2026-01-05T09:00:00+00:00",
        "2026-01-06T09:00:00+00:00",
    ]


def test_a_step_and_a_list_are_read():
    explained = output("explain", "--expr", "5,35 8-10/2 * * *")
    assert explained["fields"]["minute"]["values"] == [5, 35]
    assert explained["fields"]["hour"]["values"] == [8, 10]
    assert runs("5,35 8-10/2 * * *", "2026-10-10T08:00:00Z", 3) == [
        "2026-10-10T08:05:00+00:00",
        "2026-10-10T08:35:00+00:00",
        "2026-10-10T10:05:00+00:00",
    ]


def test_a_step_wider_than_the_field_keeps_its_first_value():
    assert output("explain", "--expr", "*/40 * * * *")["fields"]["minute"]["values"] == [
        0,
        40,
    ]
    assert output("explain", "--expr", "*/100 * * * *")["fields"]["minute"]["values"] == [
        0
    ]


def test_both_restricted_day_fields_are_or_ed():
    # The 13th or a Friday: Jan 2 and 9 are Fridays, then the 13th.
    assert runs("0 0 13 * FRI", "2026-01-01T00:00:00Z", 3) == [
        "2026-01-02T00:00:00+00:00",
        "2026-01-09T00:00:00+00:00",
        "2026-01-13T00:00:00+00:00",
    ]


def test_a_plain_star_leaves_only_the_other_day_field():
    assert runs("0 0 * * FRI", "2026-01-01T00:00:00Z", 2) == [
        "2026-01-02T00:00:00+00:00",
        "2026-01-09T00:00:00+00:00",
    ]
    assert runs("0 0 13 * *", "2026-01-01T00:00:00Z", 2) == [
        "2026-01-13T00:00:00+00:00",
        "2026-02-13T00:00:00+00:00",
    ]


def test_a_step_in_a_day_field_is_restricted_too():
    # Every other day of the month, or a Friday: the 2nd (Friday), the 3rd
    # (an odd day), the 5th, and not the 4th.
    assert runs("0 0 */2 * FRI", "2026-01-01T00:00:00Z", 3) == [
        "2026-01-02T00:00:00+00:00",
        "2026-01-03T00:00:00+00:00",
        "2026-01-05T00:00:00+00:00",
    ]


def test_sunday_is_zero_and_seven():
    for field in ("0", "7", "SUN"):
        assert output("explain", "--expr", f"0 0 * * {field}")["fields"]["day_of_week"][
            "values"
        ] == [0]
    assert runs("0 0 * * 7", "2026-01-01T00:00:00Z", 2) == [
        "2026-01-04T00:00:00+00:00",
        "2026-01-11T00:00:00+00:00",
    ]


def test_the_runs_are_strictly_after_the_given_instant():
    assert runs("0 * * * *", "2026-10-10T13:00:00Z") == [
        "2026-10-10T14:00:00+00:00"
    ]
    assert runs("* * * * *", "2026-10-10T13:00:30Z") == [
        "2026-10-10T13:01:00+00:00"
    ]


def test_a_leap_day_expression_finds_the_next_february_29():
    assert runs("0 0 29 2 *", "2026-01-01T00:00:00Z") == [
        "2028-02-29T00:00:00+00:00"
    ]


def test_a_spring_forward_skips_the_hour_that_does_not_exist():
    assert runs("30 2 * * *", "2026-03-07T00:00:00Z", 3, "America/New_York") == [
        "2026-03-07T02:30:00-05:00",
        "2026-03-09T02:30:00-04:00",
        "2026-03-10T02:30:00-04:00",
    ]


def test_a_fall_back_runs_each_wall_clock_once():
    assert runs("30 1 * * *", "2026-11-01T00:00:00Z", 2, "America/New_York") == [
        "2026-11-01T01:30:00-04:00",
        "2026-11-02T01:30:00-05:00",
    ]


def test_a_repeated_hour_is_skipped_as_a_whole():
    assert runs("* * * * *", "2026-11-01T05:56:00Z", 4, "America/New_York") == [
        "2026-11-01T01:57:00-04:00",
        "2026-11-01T01:58:00-04:00",
        "2026-11-01T01:59:00-04:00",
        "2026-11-01T02:00:00-05:00",
    ]


def test_the_offset_follows_the_zone_across_its_dst_change():
    assert runs("0 12 * * *", "2026-03-28T00:00:00Z", 3, "Europe/Berlin") == [
        "2026-03-28T12:00:00+01:00",
        "2026-03-29T12:00:00+02:00",
        "2026-03-30T12:00:00+02:00",
    ]


def test_utc_runs_carry_a_zero_offset():
    assert runs("0 * * * *", "2026-10-10T13:52:00Z", 2, "UTC") == [
        "2026-10-10T14:00:00+00:00",
        "2026-10-10T15:00:00+00:00",
    ]


def test_a_bad_expression_is_refused():
    for expression in (
        "* * * *",
        "* * * * * *",
        "60 * * * *",
        "* 24 * * *",
        "* * 0 * *",
        "* * * 13 *",
        "* * * * 8",
        "*/0 * * * *",
        "5-1 * * * *",
        "MON * * * *",
        "? * * * *",
        "1,,2 * * * *",
        "0 0 * * MON-SUN",
    ):
        result = tool("next", "--expr", expression, "--from", "2026-01-01T00:00:00Z")
        assert result.returncode == 2, (expression, result.stdout)
        assert result.stderr, expression
        assert result.stdout == ""


def test_a_step_on_a_bare_value_is_refused():
    for expression in ("5/2 * * * *", "* * * JAN/2 *", "0 8/3 * * *"):
        result = tool("next", "--expr", expression, "--from", "2026-01-01T00:00:00Z")
        assert result.returncode == 2, (expression, result.stdout)
        assert result.stderr, expression
        assert result.stdout == ""


def test_an_expression_that_never_runs_exits_one():
    result = tool("next", "--expr", "0 0 30 2 *", "--from", "2026-01-01T00:00:00Z")
    assert result.returncode == 1, result.stdout
    assert result.stderr
    assert result.stdout == ""


def test_a_numeric_offset_in_from_names_the_same_instant():
    assert runs("0 * * * *", "2026-10-10T15:52:00+02:00", 2) == [
        "2026-10-10T14:00:00+00:00",
        "2026-10-10T15:00:00+00:00",
    ]


def test_a_count_of_one_hundred_names_one_hundred_runs():
    found = runs("* * * * *", "2026-10-10T13:59:00Z", 100)
    assert len(found) == 100
    assert found[0] == "2026-10-10T14:00:00+00:00"
    assert found[-1] == "2026-10-10T15:39:00+00:00"


def test_an_unknown_zone_is_refused():
    for zone in ("Mars/Olympus", "../../etc/passwd", "America/Nowhere"):
        result = tool(
            "next", "--expr", "* * * * *", "--from", "2026-01-01T00:00:00Z", "--tz", zone
        )
        assert result.returncode == 2, zone
        assert result.stderr, zone
        assert result.stdout == ""


def test_bad_options_and_times_are_refused():
    for args in (
        ("explain",),
        ("explain", "--expr", "* * * * *", "--tz", "UTC"),
        ("next", "--expr", "* * * * *"),
        ("next", "--expr", "* * * * *", "--from", "2026-01-01T00:00:00Z", "--count", "0"),
        ("next", "--expr", "* * * * *", "--from", "2026-01-01T00:00:00Z", "--count", "101"),
        ("next", "--expr", "* * * * *", "--from", "2026-01-01T00:00:00Z", "--count", "many"),
        ("next", "--expr", "* * * * *", "--from", "2026-01-01T00:00:00"),
        ("next", "--expr", "* * * * *", "--from", "2026-02-30T00:00:00Z"),
        ("next", "--expr", "* * * * *", "--from", "yesterday"),
        ("next", "--expr", "* * * * *", "--from", "2026-01-01T00:00:00Z", "--other"),
        ("later", "--expr", "* * * * *", "--from", "2026-01-01T00:00:00Z"),
    ):
        result = tool(*args)
        assert result.returncode == 2, (args, result.stdout)
        assert result.stderr, args
        assert result.stdout == ""
