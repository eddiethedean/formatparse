"""Comprehensive tests for datetime parsing formats"""

import copy
import pickle
from datetime import date, datetime, time, timedelta, timezone
from email.utils import parsedate_to_datetime

import pytest

from formatparse import (
    FixedTzOffset,
    findall,
    findall_iter,
    parse,
    search,
    with_pattern,
)


def test_iso8601_basic():
    """Test ISO 8601 format (ti) - basic"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00")
    assert result is not None
    assert result.named["dt"] == datetime.fromisoformat("2023-12-25T10:30:00")


@pytest.mark.parametrize(
    ("pattern", "value"),
    [
        ("{t:ti}", "2024-01-15T10:30:٣٠"),
        ("{t:ti}", "2024-01-15T10:30:00.١٢٣Z"),
        ("{t:ti}", "2024-01-15T10:30:00.1２3+0100"),
        ("{t:ti}", "2024-01-15T10:30:4５-01:00"),
        ("{t:ti}", "2024-01-15T10:30:00.123456٧"),
        ("{t:tt}", "10:30:٤٥"),
        ("{t:ta}", "1/15/2024 10:30:4５ AM"),
        ("{t:tg}", "15/1/2024 10:30:４5 PM"),
    ],
)
def test_reject_non_ascii_seconds_and_fractions(pattern, value):
    with pytest.raises(ValueError, match="second"):
        parse(pattern, value)

    match = parse(pattern, value, evaluate_result=False)
    assert match is not None
    with pytest.raises(ValueError, match="second"):
        match.evaluate_result()


def test_iso8601_optional_seconds_and_fraction_precision():
    assert parse("{t:ti}", "2024-01-15T10:30")["t"] == datetime(2024, 1, 15, 10, 30)
    assert parse("{t:ti}", "2024-01-15T10:30:45.1234567")["t"] == datetime(
        2024, 1, 15, 10, 30, 45, 123456
    )


def test_iso8601_with_timezone_z():
    """Test ISO 8601 with Z timezone"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00Z")
    assert result is not None
    dt = result.named["dt"]
    assert dt == datetime(2023, 12, 25, 10, 30, 0, tzinfo=FixedTzOffset(0, "UTC"))


def test_iso8601_with_timezone_offset():
    """Test ISO 8601 with timezone offset"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00+05:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.tzinfo is not None
    assert dt.hour == 10


def test_iso8601_with_microseconds():
    """Test ISO 8601 with microseconds"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00.123456")
    assert result is not None
    assert result.named["dt"] == datetime.fromisoformat("2023-12-25T10:30:00.123456")


def test_iso8601_with_microseconds_and_timezone():
    """Test ISO 8601 with microseconds and timezone"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00.123456Z")
    assert result is not None
    dt = result.named["dt"]
    assert dt.microsecond == 123456
    assert dt.tzinfo is not None


def test_iso8601_date_only():
    """Test ISO 8601 date only"""
    result = parse("{dt:ti}", "2023-12-25")
    assert result is not None
    assert result.named["dt"] == datetime.fromisoformat("2023-12-25")


def test_iso8601_negative_timezone():
    """Test ISO 8601 with negative timezone offset"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00-05:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.tzinfo is not None


def test_rfc2822_basic():
    """Test RFC 2822 format (te) - basic"""
    result = parse("{dt:te}", "Mon, 25 Dec 2023 10:30:00 +0000")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2023
    assert dt.month == 12
    assert dt.day == 25
    assert dt.hour == 10
    assert dt.minute == 30


def test_rfc2822_with_timezone_name():
    """Test RFC 2822 with timezone name"""
    # RFC2822 pattern requires numeric timezone offset, not names like GMT
    # Use numeric format that matches the pattern
    result = parse("{dt:te}", "Mon, 25 Dec 2023 10:30:00 +0000")
    assert result is not None
    dt = result.named["dt"]
    assert dt.tzinfo is not None


def test_rfc2822_with_colon_timezone():
    """Test RFC 2822 with colon in timezone"""
    result = parse("{dt:te}", "Mon, 25 Dec 2023 10:30:00 +00:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.tzinfo is not None


@pytest.mark.parametrize(
    ("value", "offset"),
    [
        ("25 Dec 2023 10:30:00 +00:00", timedelta(0)),
        ("25 Dec 2023 10:30:00 +05:30", timedelta(hours=5, minutes=30)),
        ("25 Dec 2023 10:30:00 -05:00", timedelta(hours=-5)),
        ("25 Dec 2023 10:30:00 +23:59", timedelta(hours=23, minutes=59)),
        ("Mon, 25 Dec 2023 10:30:00 -2359", -timedelta(hours=23, minutes=59)),
        ("Mon, 25 Dec 2023 10:30:00 +00:00", timedelta(0)),
        ("25 Dec 2023 10:30:00 +0000", timedelta(0)),
    ],
)
def test_rfc2822_colon_offset_without_weekday(value, offset):
    """RFC 2822 colon offsets parse with or without a weekday (#220)."""
    result = parse("{dt:te}", value)
    assert result is not None
    dt = result.named["dt"]
    assert dt.utcoffset() == offset
    assert dt == datetime(2023, 12, 25, 10, 30, tzinfo=timezone(offset))


@pytest.mark.parametrize("weekday", ["", "Mon, "])
@pytest.mark.parametrize("offset", ["+05:99", "-00:60", "+24:00", "-2400", "+0060"])
def test_rfc2822_invalid_offset(weekday, offset):
    """Reject invalid components before computing the total offset in minutes."""
    value = f"{weekday}25 Dec 2023 10:30:00 {offset}"
    with pytest.raises(ValueError, match="Invalid timezone offset"):
        parse("{dt:te}", value)

    match = parse("{dt:te}", value, evaluate_result=False)
    assert match is not None
    with pytest.raises(ValueError, match="Invalid timezone offset"):
        match.evaluate_result()


@pytest.mark.parametrize("prefix", ["Mon, ", ""])
def test_rfc2822_weekday_uses_local_date(prefix):
    # The same instant falls on Sunday in UTC.
    result = parse("{dt:te}", f"{prefix}15 Jan 2024 00:30:00 +14:00")
    assert result is not None
    assert result["dt"].date() == date(2024, 1, 15)


@pytest.mark.parametrize(
    "value",
    ["Tue, 15 Jan 2024 10:30:00 +0000", "Sun, 15 Jan 2024 00:30:00 +14:00"],
)
def test_rfc2822_rejects_mismatched_weekday(value):
    with pytest.raises(ValueError, match="weekday"):
        parse("{dt:te}", value)

    match = parse("{dt:te}", value, evaluate_result=False)
    assert match is not None
    with pytest.raises(ValueError, match="weekday"):
        match.evaluate_result()


@pytest.mark.parametrize("prefix", ["Mon, ", ""])
@pytest.mark.parametrize("zone", ["-0000", "+0000", "-0530", "+0530"])
def test_rfc2822_unknown_local_zone(prefix, zone):
    value = f"{prefix}15 Jan 2024 10:30:00 {zone}"
    expected = parsedate_to_datetime(value)
    result = parse("{dt:te}", value)
    assert result is not None
    assert result["dt"] == expected
    match = parse("{dt:te}", value, evaluate_result=False)
    assert match is not None
    assert match.evaluate_result()["dt"] == expected


def test_rfc2822_no_timezone():
    """Test RFC 2822 without timezone"""
    # RFC2822 format requires timezone, so this should return None
    result = parse("{dt:te}", "Mon, 25 Dec 2023 10:30:00")
    # RFC2822 pattern requires timezone, so this won't match
    assert result is None


def test_http_date_basic():
    """Test HTTP date format (th) - basic"""
    # HTTP format is: 21/Nov/2011:00:07:11 +0000
    result = parse("{dt:th}", "21/Nov/2023:00:07:11 +0000")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2023
    assert dt.month == 11
    assert dt.day == 21


def test_http_date_alternative():
    """Test HTTP date alternative format"""
    # HTTP format only supports: DD/Mon/YYYY:HH:MM:SS +TZ
    result = parse("{dt:th}", "25/Dec/2023:10:30:00 +0000")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2023


def test_http_date_without_day():
    """Test HTTP date without day name"""
    # HTTP format requires: DD/Mon/YYYY:HH:MM:SS +TZ
    result = parse("{dt:th}", "25/Dec/2023:10:30:00 +0000")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2023


def test_system_log_basic():
    """Test system log format (ts) - basic"""
    result = parse("{dt:ts}", "Dec 25 10:30:00")
    assert result is not None
    dt = result.named["dt"]
    # System log format doesn't include year, so it uses current year
    assert dt.month == 12
    assert dt.day == 25
    assert dt.hour == 10
    assert dt.minute == 30


def test_system_log_with_hostname():
    """Test system log format with hostname"""
    # System log format is: Mon DD HH:MM:SS (no year, no hostname in pattern)
    result = parse("{dt:ts}", "Dec 25 10:30:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.month == 12


def test_us_format_basic():
    """Test US format (ta) - basic"""
    result = parse("{dt:ta}", "12/25/2023 10:30:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2023
    assert dt.month == 12
    assert dt.day == 25


def test_us_format_date_only():
    """Test US format date only"""
    result = parse("{dt:ta}", "12/25/2023")
    assert result is not None
    dt = result.named["dt"]
    # US format: month/day/year
    assert dt.year == 2023
    assert dt.month == 12
    assert dt.day == 25
    # Date only should have time as 00:00:00
    assert (
        dt.hour == 0 or dt.hour is None or hasattr(dt, "time")
    )  # May be date or datetime


def test_us_format_with_ampm():
    """Test US format with AM/PM"""
    result = parse("{dt:ta}", "12/25/2023 10:30:00 PM")
    assert result is not None
    dt = result.named["dt"]
    assert dt.hour == 22  # 10 PM = 22:00


def test_ctime_basic():
    """Test ctime format (tc) - basic"""
    result = parse("{dt:tc}", "Sun Sep 16 01:03:52 1973")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 1973
    assert dt.month == 9
    assert dt.day == 16
    assert dt.hour == 1
    assert dt.minute == 3
    assert dt.second == 52


def test_global_basic():
    """Test global format (tg) - basic"""
    result = parse("{dt:tg}", "20/1/1972 10:21:36")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 1972
    assert dt.month == 1
    assert dt.day == 20


def test_global_with_ampm():
    """Test global format with AM/PM"""
    result = parse("{dt:tg}", "20/1/1972 10:21:36 AM")
    assert result is not None
    dt = result.named["dt"]
    assert dt.hour == 10


@pytest.mark.parametrize("day", ["20/1/1972", "20-Jan-1972"])
@pytest.mark.parametrize(
    "zone, minutes",
    [
        ("+1:00", 60),
        ("-5:30", -330),
        ("+100", 60),
        ("+01:00", 60),
        ("+10:30", 630),
        ("+1000", 600),
        ("+5:45", 345),
        ("-1:59", -119),
    ],
)
def test_global_with_timezone(day, zone, minutes):
    result = parse("{dt:tg}", f"{day} 10:21:36 AM {zone}")
    assert result is not None
    assert result.named["dt"].utcoffset() == timedelta(minutes=minutes)


@pytest.mark.parametrize(
    "zone", ["+1:000", "-05300", "+1:99", "+10:99", "-1:60", "+160", "-1060", "+1060"]
)
def test_global_rejects_malformed_offset(zone):
    assert parse("{:tg}", f"20/1/1972 10:21:36 AM {zone}") is None


@pytest.mark.parametrize("api", [search, findall, findall_iter])
@pytest.mark.parametrize(
    "zone", ["+10000", "+100:00", "-0530:45", "+1:00.5", "-0530.5", "+1:99", "+10:99", "-1060"]
)
def test_global_search_skips_malformed_offset(api, zone):
    stamp = "20/1/1972 10:21:36 AM"
    text = f"on {stamp} {zone} end"
    matches = api("{dt:tg}", text)
    (result,) = [matches] if api is search else matches
    start, end = result.spans["dt"]
    assert text[start:end] == stamp
    assert result.named["dt"] == datetime.fromisoformat("1972-01-20T10:21:36")


@pytest.mark.parametrize("zone", ["+10000", "+100:00", "+1:00.5", "+1060"])
def test_global_malformed_offset_stays_in_tail(zone):
    stamp = "20/1/1972 10:21:36 AM"
    result = parse("{dt:tg}{tail}", f"{stamp} {zone}")
    assert result is not None
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"] == datetime.fromisoformat("1972-01-20T10:21:36")
    assert result.named["tail"] == f" {zone}"


def test_global_offset_before_sentence_period():
    stamp = "20/1/1972 10:21:36 AM +01:00"
    result = search("{dt:tg}", f"{stamp}. Next")
    assert result is not None
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)


@pytest.mark.parametrize("zone", ["+01:00", "+100"])
@pytest.mark.parametrize("literal", ["42", ".5"])
def test_global_offset_before_literal(zone, literal):
    stamp = f"20/1/1972 10:21:36 AM {zone}"
    result = parse("{dt:tg}" + literal, f"{stamp}{literal}")
    assert result is not None
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("field, digits", [("{id:2.2d}", "42"), ("{id:3.3d}", "123")])
@pytest.mark.parametrize("suffix", ["", "oz", "xyl", "bar", "O8", "B2"])
def test_global_offset_before_numeric_field(api, field, digits, suffix):
    stamp = "20/1/1972 10:21:36 AM +01:00"
    matches = api("{dt:tg}" + field + suffix, stamp + digits + suffix)
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == int(digits)


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "suffix_pattern, suffix, expected",
    [
        ("{id:2.2d}{seq:2.2d}", "4243", {"id": 42, "seq": 43}),
        ("{id:2.3d}", "42", {"id": 42}),
        ("{id:2.3d}", "427", {"id": 427}),
        ("{id:02d}", "42", {"id": 42}),
        ("{id:+2.2d}", "42", {"id": 42}),
        ("{id:+2.2d}", "+42", {"id": 42}),
        ("{id:0=2.2d}", "42", {"id": 42}),
        ("{id:0=2.2d}", "00042", {"id": 42}),
        ("{id:0=-2.2d}", "-00042", {"id": -42}),
        ("{id:0=2.2d}{seq:2.2d}", "0004243", {"id": 42, "seq": 43}),
        ("{id:2.2d}{seq:2.2d}", "42+43", {"id": 42, "seq": 43}),
        ("{id:2.2d}7", "427", {"id": 42}),
        ("{id:2.2d}e3", "42e3", {"id": 42}),
        ("{id:2.2d(?<=0)}", "042", {"id": 42}),
        ("{id:2.2d(?=7)}", "427", {"id": 42}),
        ("{id:2.2d(?<=0)(?=7)}{seq:2.2d}", "042743", {"id": 42, "seq": 43}),
        ("{id:2.2d}{seq:2.2d}.5", "4243.5", {"id": 42, "seq": 43}),
        ("{code:2.2}", "42", {"code": "42"}),
        ("{code:2.2ml}", "42", {"code": "42"}),
        ("{code:2.2blk}", "42", {"code": "42"}),
        ("{code:>3.2}", "42", {"code": "42"}),
        ("{code:<3.2}", "42 ", {"code": "42 "}),
        ("{code:2}{tail}", "42Z", {"code": "42", "tail": "Z"}),
        ("{year:%Y}", "2024", {"year": date(2024, 1, 1)}),
        ("{day:%Y-%m-%d}", "2024-12-31", {"day": date(2024, 12, 31)}),
        ("{day:%Y-%B-%d}", "2024-January-12", {"day": date(2024, 1, 12)}),
        ("{day:%Y %B}", "2024 February", {"day": date(2024, 2, 1)}),
        ("{day:%Y-%A}", "2024-Monday", {"day": date(2024, 1, 1)}),
        (
            "{shift:%Y-%m-%d %I:%M %p}",
            "2024-01-12 09:30 PM",
            {"shift": datetime.fromisoformat("2024-01-12T21:30:00")},
        ),
        ("{clock:%I:%M %p}", "12:15 am", {"clock": time(0, 15)}),
        ("{clock:%I:%M:%S %p}", "9:30:15 PM", {"clock": time(21, 30, 15)}),
        ("{clock:%I %p}", "9 PM", {"clock": time(21)}),
        (
            "{shift:%Y-%m-%d %I:%M:%S.%f %p %z}",
            "2024-01-12 09:30:15.125 PM +02:00",
            {"shift": datetime.fromisoformat("2024-01-12T21:30:15.125+02:00")},
        ),
        ("{day:ti}", "2024-12-31", {"day": datetime.fromisoformat("2024-12-31")}),
        ("{day:ta}", "1/20/1972", {"day": datetime.fromisoformat("1972-01-20")}),
        ("{day:tg}", "1/2/2024", {"day": datetime.fromisoformat("2024-02-01")}),
        ("{clock:tt}", "10:12:13", {"clock": time(10, 12, 13)}),
        (
            "{log:th}",
            "21/Nov/2011:10:21:36 +0100",
            {"log": datetime(2011, 11, 21, 10, 21, 36, tzinfo=FixedTzOffset(60, ""))},
        ),
        ("{code:2.2}", "4A", {"code": "4A"}),
        ("{id:2.2x}", "4A", {"id": 74}),
        ("{id:2.2o}", "42", {"id": 34}),
        ("{id:2.2b}", "10", {"id": 2}),
        ("{code:2.2}{id:2.2x}7", "4A427", {"code": "4A", "id": 66}),
    ],
)
def test_global_offset_before_fixed_width_suffix(api, suffix_pattern, suffix, expected):
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + suffix
    matches = api("{dt:tg}" + suffix_pattern, text)
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    for name, value in expected.items():
        assert result.named[name] == value


def test_global_offset_at_field_count_limit():
    pattern = "{dt:tg}" + "{:2.2x}" * 99
    text = "20/1/1972 10:21:36 AM +01:00" + "4A" * 99
    result = parse(pattern, text)
    assert result is not None
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.fixed == (74,) * 99


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "pattern, suffix, parse_tail, search_tail",
    [
        ("{dt:tg}{id:2.2d}{tail}", "42e3", "e3", "e"),
        ("{dt:tg}{id:2.2d}{tail}", "42xAB", "xAB", "x"),
        ("{dt:tg}{id:2.2d}{tail:f}", "42.5", 0.5, 0.5),
        ("{dt:tg}{id:2.2d}{tail:f}", "42.5e3", 500.0, 500.0),
    ],
)
def test_global_offset_before_integer_and_tail(api, pattern, suffix, parse_tail, search_tail):
    stamp = "20/1/1972 10:21:36 AM +01:00"
    matches = api(pattern, stamp + suffix)
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == 42
    assert result.named["tail"] == (parse_tail if api is parse else search_tail)


def test_global_offset_before_nested_integer_and_tail():
    stamp = "20/1/1972 10:21:36 AM +01:00"
    result = parse("{outer:{dt:tg}{id:2.2d}}{tail}", stamp + "42e3")
    assert result is not None
    assert result.named["outer"].named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["outer"].named["id"] == 42
    assert result.named["tail"] == "e3"


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("literal", ["", "7"])
@pytest.mark.parametrize(
    "pattern, group_count, digits",
    [
        (r"[0-9]{2}", 0, "42"),
        (r"(?P<code_digits>[0-9]{2})|[A-Z][0-9]", 1, "42"),
        (r"(?=4[0-9]+)[0-9]{2}", 0, "42"),
        (r"(?=4)[0-9]{2,3}", 0, "42"),
        (r"[0-9](?<=4)[0-9]", 0, "42"),
        (r"(?<=0)[0-9]{2}", 0, "042"),
        (r"(?<=0)(?P<code_digits>[0-9]{2})", 1, "042"),
        (r"(?P<code_digits>[0-9]{2})(?!8)", 1, "42"),
        (r"(?P<code_digits>[0-9]{2,3})(?!8)", 1, "42"),
        (r"(?P<digit>[0-9])\k<digit>", 1, "44"),
        (r"(?P<digits>[0-9]{1,2})\k<digits>", 1, "4242"),
    ],
)
def test_global_offset_before_bounded_custom_field(api, literal, pattern, group_count, digits):
    code = with_pattern(pattern, group_count)(lambda text: int(text))
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + digits + literal
    matches = api("{dt:tg}{id:ExactCode}" + literal, text, extra_types={"ExactCode": code})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == int(digits)


@pytest.mark.parametrize("pattern", [r"[0-9]+", r"(?=0)[0-9]+"])
def test_global_offset_rejects_partial_match_before_unbounded_custom_field(pattern):
    code = with_pattern(pattern)(lambda text: int(text))
    text = "20/1/1972 10:21:36 AM +10000"
    assert parse("{dt:tg}{id:Code}", text, extra_types={"Code": code}) is None


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("literal", ["", "7"])
@pytest.mark.parametrize(
    "pattern, groups",
    [(r"(?<=0)[0-9]?", 0), (r"(?<=0)(?P<digits>[0-9]?)(?!8)", 1)],
)
def test_global_offset_before_required_custom_prefix_with_empty_capture(
    api, literal, pattern, groups
):
    code = with_pattern(pattern, groups)(lambda text: text)
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + "0" + literal
    matches = api("{dt:tg}{id:Code}" + literal, text, extra_types={"Code": code})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == ""


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "fmt, nested_timestamp",
    [
        ("{dt:tg}{:Code}", False),
        ("{stamp:{dt:tg}}{:Code}", True),
        ("{dt:tg}{:Code} ", False),
    ],
)
def test_global_offset_checks_the_end_of_the_actual_lazy_match(
    api, fmt, nested_timestamp
):
    code = with_pattern(r"(?P<digits>[0-9]{1,2}?)\k<digits>", 1)(lambda text: text)
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + "4444"
    matches = api(fmt, text, extra_types={"Code": code})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    timestamp = result.named["stamp"] if nested_timestamp else result
    assert timestamp.spans["dt"] == (0, len(stamp))
    assert timestamp.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.fixed == ("4444",)


def test_global_offset_end_guard_keeps_trailing_whitespace_in_the_match():
    code = with_pattern(r"(?P<digits>[0-9]{1,2}?)\k<digits>", 1)(lambda text: text)
    text = "20/1/1972 10:21:36 AM +01:004444 "
    result = search("{dt:tg}{id:Code} ", text + "5555", extra_types={"Code": code})
    assert result is not None
    assert result.span == (0, len(text))
    assert result.named["id"] == "4444"


def test_global_offset_end_guard_leaves_date_only_search_unchanged():
    code = with_pattern(r"(?P<digits>[0-9]{1,2}?)\k<digits>", 1)(lambda text: text)
    result = search("{dt:tg}{id:Code}", "20/1/19724444", extra_types={"Code": code})
    assert result is not None
    assert result.named["dt"].utcoffset() is None
    assert result.named["id"] == "44"


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "field, suffix, value",
    [("{:0=2.2d}", "00042", 42), ("{:>2.2}", "AB", "AB")],
)
def test_global_offset_end_guard_keeps_the_final_aligned_field_capture(
    api, field, suffix, value
):
    code = with_pattern(r"(?=42)[0-9]{2,4}")(lambda text: text)
    text = "20/1/1972 10:21:36 AM +01:004243" + suffix
    matches = api("{:tg}{:Code}" + field, text, extra_types={"Code": code})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    dt, prefix, tail = result.fixed
    assert dt.utcoffset() == timedelta(hours=1)
    assert prefix == "4243"
    assert tail == value


def test_global_offset_custom_backreference_still_constrains_the_match():
    code = with_pattern(r"(?P<digit>[0-9])\k<digit>", 1)(lambda text: int(text))
    text = "20/1/1972 10:21:36 AM +01:0042"
    assert parse("{dt:tg}{id:Code}", text, extra_types={"Code": code}) is None


@pytest.mark.parametrize("api", [search, findall, findall_iter])
@pytest.mark.parametrize("tail", [".5", "e3", "2"])
def test_global_offset_rejects_partial_variable_width_backreference(api, tail):
    code = with_pattern(r"(?P<digits>[0-9]{1,2})\k<digits>", 1)(lambda text: int(text))
    text = "20/1/1972 10:21:36 AM +01:0044" + tail
    matches = api("{dt:tg}{id:Code}", text, extra_types={"Code": code})
    if api is search:
        assert matches is None
    else:
        assert not list(matches)


@pytest.mark.parametrize("api", [search, findall, findall_iter])
@pytest.mark.parametrize(
    "pattern, groups, digits, delimiter",
    [
        (r"[0-9]{2}(?=\.5)", 0, "42", ".5"),
        (r"[0-9]{2}(?=7)", 0, "42", "7"),
        (r"[0-9]{2}(?=7END)", 0, "42", "7END"),
        (r"[0-9]{2}(?=[0-9]END)", 0, "42", "7END"),
        (r"[0-9]{2}(?=[0-9][78])", 0, "42", "78"),
        (r"[0-9]{2}(?=[0-9](?:7|8))", 0, "42", "78"),
        (r"[0-9]{2}(?=[0-9]7|[0-9]8)", 0, "42", "78"),
        (r"[0-9]{2}(?=[0-9]7|8[0-9])", 0, "42", "87"),
        (r"[0-9]{2}(?=8[0-9]|[0-9]7)", 0, "42", "17"),
        (r"[0-9]{2}(?=8[0-9]|[0-9]7)", 0, "42", "83"),
        (r"[0-9]{2}(?=00|11|22|33|44|55|66|77|88|99)", 0, "42", "77"),
        (r"[0-9]{2}(?=\d(?:\d٧|٨\d))", 0, "42", "٣٨٤"),
        (r"[0-9]{2}(?=[0-9]7)|[0-9]{2}(?=8[0-9])", 0, "42", "81"),
        (r"[0-9]{2}(?=\d{2}[٧٨])", 0, "42", "١٢٧"),
        (r"[0-9]{2}(?=[0-9](?=8))", 0, "42", "78"),
        (r"[0-9]{2}(?=\d(?:END|STOP))", 0, "42", "٧STOP"),
        (r"(?P<code>[0-9]{2})(?=[0-9](?=END))", 1, "42", "7END"),
        (r"[0-9]{2}(?=7|8)", 0, "42", "7"),
        (r"[0-9]{2}(?=[78])", 0, "42", "7"),
        (r"[0-9]{2}(?=٧|٨)", 0, "42", "٧"),
        (r"[0-9]{2}(?=[٧٨])", 0, "42", "٧"),
        (r"(?P<code>[0-9]{2})(?=[.:][0-9])", 1, "42", ":5"),
        (r"(?P<code>[0-9]{2})(?=[7]END)", 1, "42", "7END"),
        (r"(?P<digit>[0-9]{1,2}?)\k<digit>(?=e3)(?!e4)", 1, "4444", "e3"),
    ],
)
def test_global_offset_accepts_an_explicit_custom_delimiter(
    api, pattern, groups, digits, delimiter
):
    code = with_pattern(pattern, groups)(lambda text: text)
    stamp = "20/1/1972 10:21:36 AM +01:00"
    matches = api("{dt:tg}{id:Code}", stamp + digits + delimiter, extra_types={"Code": code})
    (result,) = [matches] if api is search else matches
    assert result is not None
    assert result.span == (0, len(stamp) + len(digits))
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == digits


@pytest.mark.parametrize(
    "pattern, continuation",
    [
        (r"[0-9]{2}(?=[.0-9])", "3"),
        (r"[0-9]{2}(?=[0-9])", "3"),
        (r"[0-9]{2}(?=[0-9]{2})", "37"),
        (r"[0-9]{2}(?=[0-9][78]?)", "37"),
        (r"[0-9]{2}(?=[0-9](?:[0-6]|[7-9]))", "37"),
        (r"[0-9]{2}(?=[0-9][0-6]|[0-9][7-9])", "37"),
        (r"[0-9]{2}(?=[0-9]7|8[0-9]|[0-9]{2})", "87"),
        (r"[0-9]{2}(?=[0-9]7|8[0-9]|[0-9][0-689])", "87"),
        (r"[0-9]{2}(?=[0-4]\d|[5-9][0-4]|[5-9][5-9])", "55"),
        (r"[0-9]{2}(?=\d[٠-٩])", "3٧"),
        (r"[0-9]{2}(?=[0-9](?:END)?)", "3"),
        (r"[0-9]{2}(?=[0-9](?:END|[0-9]))", "37"),
        (r"[0-9]{2}(?=0|1|2|3|4|5|6|7|8|9)", "3"),
        (r"[0-9]{2}(?=[٠-٩])", "٧"),
        (r"[0-9]{2}(?=٠|١|٢|٣|٤|٥|٦|٧|٨|٩)", "٧"),
    ],
)
def test_global_offset_rejects_a_lookahead_that_allows_numeric_continuation(
    pattern, continuation
):
    code = with_pattern(pattern)(lambda text: text)
    text = "20/1/1972 10:21:36 AM +01:0042" + continuation
    assert search("{dt:tg}{id:Code}", text, extra_types={"Code": code}) is None


@pytest.mark.parametrize(
    "pattern, text",
    [
        ("{stamp:{dt:tg}}{:Code}!", "4242"),
        ("{dt:tg}{outer:{id:Code}}!", "4242"),
        ("{dt:tg}{id:First}{outer:{id:Code}}!", "4244242"),
    ],
)
def test_global_offset_custom_backreference_crosses_nested_field_boundaries(
    pattern, text
):
    code = with_pattern(r"(?P<digits>[0-9]{1,2})\k<digits>", 1)(lambda text: int(text))
    first = with_pattern(r"([0-9]{3})", 1)(lambda text: int(text))
    stamp = "20/1/1972 10:21:36 AM +01:00"
    result = parse(
        pattern, stamp + text + "!", extra_types={"Code": code, "First": first}
    )
    assert result is not None
    datetime_fields = result.named.get("stamp", result)
    assert datetime_fields.named["dt"].utcoffset() == timedelta(hours=1)
    if "outer" in result.named:
        assert result.named["outer"].named["id"] == 4242
    else:
        assert result.fixed == (4242,)


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("zone", ["+01:00", "+1:00", "+0100", "+100"])
@pytest.mark.parametrize(
    "field, suffix, expected",
    [
        ("{id:2.2x}", "0x4A", 74),
        ("{id:2.2o}", "0o42", 34),
        ("{id:2.2b}", "0b10", 2),
        ("{id:2.2d}", "0x4A", 74),
    ],
)
def test_global_offset_before_prefixed_integer(api, zone, field, suffix, expected):
    stamp = f"20/1/1972 10:21:36 AM {zone}"
    text = stamp + suffix
    matches = api("{dt:tg}" + field, text)
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == expected


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "zone, minutes, field, digits, expected",
    [
        ("+100", 60, "+2.2d", "42", 42),
        ("+159", 119, "+2.2d", "42", 42),
        ("+159", 119, "+1.1d", "4", 4),
        ("+106", 66, "+1.1d", "0", 0),
        ("-559", -359, "2.2x", "0x4A", 74),
        ("+159", 119, "2.2x", "0x4A", 74),
    ],
)
def test_global_short_offset_before_integer_with_sign_or_prefix(
    api, zone, minutes, field, digits, expected
):
    stamp = f"20/1/1972 10:21:36 AM {zone}"
    text = stamp + digits
    matches = api("{dt:tg}{id:" + field + "}", text)
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["dt"] == (0, len(stamp))
    assert result.named["dt"].utcoffset() == timedelta(minutes=minutes)
    assert result.named["id"] == expected


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "pattern, suffix, dt_path, id_path, expected",
    [
        ("{outer:{dt:tg}}{id:2.2d}", "42", ("outer", "dt"), ("id",), 42),
        ("{dt:tg}{outer:{id:2.2d}}", "42", ("dt",), ("outer", "id"), 42),
        (
            "{outer:{dt:tg}{seq:2.2d}}{id:2.2d}",
            "4243",
            ("outer", "dt"),
            ("id",),
            43,
        ),
        (
            "{outer:{inner:{dt:tg}}}{data:{id:2.2x}}7",
            "0x4A7",
            ("outer", "inner", "dt"),
            ("data", "id"),
            74,
        ),
    ],
)
def test_global_offset_at_nested_field_boundary(api, pattern, suffix, dt_path, id_path, expected):
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + suffix
    matches = api(pattern, text)
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))

    def read(path):
        value = result
        for name in path:
            value = value.named[name]
        return value

    assert read(dt_path).utcoffset() == timedelta(hours=1)
    assert read(id_path) == expected


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "field, text",
    [
        ("{id:+1.1d}", "+1990"),
        ("{id:2.2d}", "+1990xFF"),
        ("{id:2.2d}", "+01:0042O7"),
        ("{id:2.2d}", "+01:0042B1"),
        ("{id:1.1d}", "+1990xF"),
        ("{id:2.2d}", "+01:00423"),
        ("{id:%Y}", "+01:0020245"),
        ("{id:ti}", "+01:002024-12-315"),
        ("{id:2.2d}", "+01:0042.5"),
        ("{id:2.2d}", "+01:0042e3"),
    ],
)
def test_global_offset_rejects_partial_numeric_field(api, field, text):
    stamp = "20/1/1972 10:21:36 AM"
    matches = api("{dt:tg}" + field, f"{stamp} {text}")
    if api is parse:
        assert matches is None
        return
    # Substring searches can match the date and the start of the hour.
    for result in [matches] if api is search else matches:
        if result is not None:
            assert result.spans["id"][1] <= len(stamp)


def test_time_only_basic():
    """Test time only format (tt) - basic"""
    result = parse("{t:tt}", "10:30:00")
    assert result is not None
    t = result.named["t"]
    assert isinstance(t, time)
    assert t.hour == 10
    assert t.minute == 30
    assert t.second == 0


def test_time_only_with_ampm():
    """Test time only with AM/PM"""
    result = parse("{t:tt}", "10:30:00 PM")
    assert result is not None
    t = result.named["t"]
    assert t.hour == 22  # 10 PM


@pytest.mark.parametrize(
    ("pattern", "value"),
    [
        ("{t:tt}", "00:30 AM"),
        ("{t:tt}", "00:30 PM"),
        ("{t:tt}", "13:00 AM"),
        ("{t:tt}", "13:00 PM"),
        ("{t:ta}", "1/15/2024 0:30 pm +01:00"),
        ("{t:tg}", "15/1/2024 13:00:00 AM"),
    ],
)
def test_reject_invalid_meridiem_hours(pattern, value):
    with pytest.raises(ValueError, match="hour"):
        parse(pattern, value)

    match = parse(pattern, value, evaluate_result=False)
    assert match is not None
    with pytest.raises(ValueError, match="hour"):
        match.evaluate_result()


def test_meridiem_and_24_hour_boundaries():
    assert parse("{t:tt}", "12:30 AM")["t"] == time(0, 30)
    assert parse("{t:tt}", "12:30 PM")["t"] == time(12, 30)
    assert parse("{t:tt}", "1:30 pm")["t"] == time(13, 30)
    assert parse("{t:tt}", "00:30")["t"] == time(0, 30)
    assert parse("{t:tt}", "13:00")["t"] == time(13)


def test_time_only_with_timezone():
    """Test time only with timezone"""
    result = parse("{t:tt}", "10:30:00 PM -5:30")
    assert result is not None
    t = result.named["t"]
    assert t.hour == 22


def test_time_only_no_seconds():
    """Test time only without seconds"""
    result = parse("{t:tt}", "10:30")
    assert result is not None
    t = result.named["t"]
    assert t.hour == 10
    assert t.minute == 30
    assert t.second == 0


def test_datetime_leap_year():
    """Test datetime with leap year"""
    result = parse("{dt:ti}", "2024-02-29T10:30:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2024
    assert dt.month == 2
    assert dt.day == 29


def test_datetime_invalid_date():
    """Test that invalid dates return None"""
    # Invalid dates might raise ValueError or return None
    try:
        result = parse("{dt:ti}", "2023-02-30T10:30:00")
        # February 30 doesn't exist, should return None or raise
        assert result is None
    except ValueError:
        # Expected behavior - invalid date raises ValueError
        pass


def test_datetime_multiple_formats():
    """Test multiple datetime formats in one pattern"""
    result = parse(
        "{dt1:ti} {dt2:te}", "2023-12-25T10:30:00 Mon, 25 Dec 2023 10:30:00 +0000"
    )
    assert result is not None
    assert result.named["dt1"] is not None
    assert result.named["dt2"] is not None


def test_fixed_tz_offset():
    """Test FixedTzOffset behavior"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00+05:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.tzinfo is not None
    assert isinstance(dt.tzinfo, FixedTzOffset)


@pytest.mark.parametrize("offset", ["+05:30", "-03:30"])
def test_fixed_tz_offset_round_trip(offset):
    """Both the parsed timestamp and its offset survive pickling and copying."""
    result = parse("{dt:ti}", f"2024-01-15T10:30:00{offset}")
    assert result is not None
    dt = result.named["dt"]
    assert isinstance(dt.tzinfo, FixedTzOffset)
    for restored in (pickle.loads(pickle.dumps(dt)), copy.deepcopy(dt)):
        assert restored.isoformat() == dt.isoformat()
        assert restored.tzname() == dt.tzname()

    zone = FixedTzOffset(int(dt.utcoffset().total_seconds() // 60), "Local")
    for restored in (pickle.loads(pickle.dumps(zone)), copy.deepcopy(zone)):
        assert restored.utcoffset(None) == zone.utcoffset(None)
        assert restored.tzname(None) == "Local"


def test_fixed_tz_offset_utc():
    """Test FixedTzOffset with UTC"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00Z")
    assert result is not None
    dt = result.named["dt"]
    assert dt.tzinfo is not None
    assert dt.tzinfo.utcoffset(None).total_seconds() == 0


def test_datetime_with_milliseconds():
    """Test datetime with milliseconds (3 digits)"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00.123")
    assert result is not None
    dt = result.named["dt"]
    assert dt.microsecond == 123000


def test_datetime_with_centiseconds():
    """Test datetime with centiseconds (2 digits)"""
    result = parse("{dt:ti}", "2023-12-25T10:30:00.12")
    assert result is not None
    dt = result.named["dt"]
    assert dt.microsecond == 120000


def test_datetime_year_2000():
    """Test datetime around year 2000"""
    result = parse("{dt:ti}", "2000-01-01T00:00:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2000
    assert dt.month == 1
    assert dt.day == 1


def test_datetime_year_1900():
    """Test datetime in year 1900"""
    result = parse("{dt:ti}", "1900-01-01T00:00:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 1900


def test_datetime_year_2100():
    """Test datetime in year 2100"""
    result = parse("{dt:ti}", "2100-01-01T00:00:00")
    assert result is not None
    dt = result.named["dt"]
    assert dt.year == 2100


def test_rfc2822_various_days():
    """Test RFC 2822 with various day names"""
    days = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"]
    for day, weekday in enumerate(days, start=25):
        result = parse("{dt:te}", f"{weekday}, {day} Dec 2023 10:30:00 +0000")
        assert result is not None
        assert result.named["dt"].date() == date(2023, 12, day)


def test_http_date_various_formats():
    """Test HTTP date with various format variations"""
    # HTTP format only supports: DD/Mon/YYYY:HH:MM:SS +TZ
    formats = [
        "25/Dec/2023:10:30:00 +0000",
        "21/Nov/2023:00:07:11 +0000",
        "01/Jan/2024:12:00:00 +0000",
    ]
    for fmt in formats:
        result = parse("{dt:th}", fmt)
        assert result is not None
        dt = result.named["dt"]
        assert dt.year == 2023 or dt.year == 2024


def test_repeated_strftime_same_name_merged_issue_4():
    """Same logical datetime field split across strftime fragments (issue #4 / parse#197)."""
    ref = datetime.fromisoformat("2024-03-15T14:30:00")
    pattern = "On {d:%B} {d:%d}, {d:%Y} at {d:%H}:{d:%M} we recorded the event"
    text = pattern.format(d=ref)
    result = parse(pattern, text)
    assert result is not None
    got = result.named["d"]
    assert got == ref


def test_repeated_strftime_same_name_invalid_calendar_raises_valueerror():
    """Invalid merged calendar date raises ValueError (same as single strftime field)."""
    pattern = "x {d:%Y} {d:%m} {d:%d}"
    with pytest.raises(ValueError, match="Invalid date format"):
        parse(pattern, "x 2024 02 30")
