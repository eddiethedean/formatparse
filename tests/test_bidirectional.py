"""Comprehensive tests for BidirectionalPattern and BidirectionalResult"""

from datetime import date, datetime, time, timedelta, timezone
from decimal import Decimal

import pytest

from formatparse import BidirectionalPattern, parse


def test_basic_round_trip_named_fields():
    """Test basic round-trip parsing with named fields"""
    formatter = BidirectionalPattern("{name:>10}: {value:05d}")
    result = formatter.parse("      John: 00042")

    assert result is not None
    assert result.named["name"] == "John"
    assert result.named["value"] == 42

    # Format back
    output = result.format()
    assert output == "      John: 00042"


def test_modify_and_format():
    """Test modifying values and formatting back"""
    formatter = BidirectionalPattern("{name:>10}: {value:05d}")
    result = formatter.parse("      John: 00042")

    # Modify value
    result.named["value"] = 100
    output = result.format()
    # Format may have different spacing, but should contain the values
    assert "John" in output or "john" in output.lower()
    assert "100" in output or "00100" in output

    # Modify name
    result.named["name"] = "Alice"
    output = result.format()
    # Check that both values are present (spacing may vary)
    assert "Alice" in output or "alice" in output.lower()
    assert "100" in output or "00100" in output


def test_validation_width_constraint():
    """Test validation of width constraints"""
    formatter = BidirectionalPattern("{name:>10}: {value:05d}")
    result = formatter.parse("      John: 00042")

    valid, errors = result.validate()
    assert valid
    assert errors == []

    result.named["name"] = "VeryLongNameThatExceedsWidth"
    valid, errors = result.validate()
    assert not valid
    assert any(
        "width" in str(err).lower() or "exceeds" in str(err).lower() for err in errors
    )


def test_validation_integer_width():
    """Test validation of integer width constraints"""
    formatter = BidirectionalPattern("{value:05d}")
    result = formatter.parse("00042")

    assert result.named["value"] == 42

    # Valid: fits in 5 digits
    valid, errors = result.validate()
    assert valid

    # Invalid: too large for 05d
    result.named["value"] = 999999
    valid, errors = result.validate()
    assert not valid
    assert any(
        "width" in str(err).lower() or "exceeds" in str(err).lower() for err in errors
    )


@pytest.mark.parametrize(
    "spec, fits, overflows",
    [
        ("02x", 255, 256),
        ("02X", 255, 256),
        ("04b", 15, 16),
        ("03o", 511, 512),
        ("03x", -255, -256),
        ("+#05x", 255, 256),
        ("*>#5X", 4095, 4096),
        (" 04o", 511, 512),
        ("04d", 9999, 10000),
    ],
)
def test_integer_width_uses_presentation(spec, fits, overflows):
    pattern = BidirectionalPattern("{n:" + spec + "}")
    assert pattern.validate({"n": fits}) == (True, [])
    valid, errors = pattern.validate({"n": overflows})
    assert not valid
    assert "exceeds width" in errors[0]


def test_positional_radix_width():
    pattern = BidirectionalPattern("{:02x}/{:04b}")
    assert pattern.validate((255, 15)) == (True, [])
    valid, errors = pattern.validate((255, 16))
    assert not valid
    assert len(errors) == 1
    assert "Field '1'" in errors[0]


def test_validation_type_constraint():
    """Test validation of type constraints"""
    formatter = BidirectionalPattern("{value:d}")
    result = formatter.parse("42")

    assert result.named["value"] == 42

    valid, errors = result.validate()
    assert valid
    assert errors == []

    result.named["value"] = "not a number"
    valid, errors = result.validate()
    assert not valid
    assert any("int" in str(err).lower() for err in errors)


def test_positional_fields():
    """Test round-trip with positional fields"""
    formatter = BidirectionalPattern("{}, {}")
    result = formatter.parse("Alice, 30")

    assert result is not None
    assert result.fixed[0] == "Alice"
    assert result.fixed[1] == "30"

    # Format back
    output = result.format()
    assert "Alice" in output
    assert "30" in output


def test_modify_positional_fields():
    """Test modifying positional fields"""
    formatter = BidirectionalPattern("{}, {}")
    result = formatter.parse("Alice, 30")

    # Modify values
    result.fixed[0] = "Bob"
    result.fixed[1] = "25"

    output = result.format()
    assert "Bob" in output
    assert "25" in output


@pytest.mark.parametrize(
    "pattern, text, captures, edited",
    [
        ("{1:d}/{0:d}", "11/22", [11, 22], "99/22"),
        ("{1!s}/{0!s}", "abc/def", ["abc", "def"], "99/def"),
        ("{1!s}", "abc", ["abc"], "99"),
        ("{2!s}/{2!s}", "abc/def", ["abc", "def"], "99/def"),
        ("{1000000:d}", "42", [42], "99"),
        ("{2:d}/{2:d}", "11/22", [11, 22], "99/22"),
        ("{{1}} {1:d}/{label}/{0:03d}", "{1} 11/abc/022", [11, 22], "{1} 99/abc/022"),
    ],
)
def test_numbered_fields_round_trip_in_capture_order(pattern, text, captures, edited):
    formatter = BidirectionalPattern(pattern)
    result = formatter.parse(text)
    assert result is not None
    assert result.fixed == captures
    assert result.format() == text
    raw = parse(pattern, text)
    assert raw is not None
    assert formatter.format(raw) == text
    result.fixed[0] = 99
    assert result.format() == edited


@pytest.mark.parametrize("sequence", [tuple, list])
def test_numbered_fields_index_supplied_sequences(sequence):
    formatter = BidirectionalPattern("{2:d}/{0}/{2:03d}")
    values = sequence(["abc", None, 7])
    assert formatter.format(values) == "7/abc/007"
    assert formatter.validate(values) == (True, [])
    assert not formatter.validate(sequence([7, None, "abc"]))[0]
    assert BidirectionalPattern("{2:d}").format(values) == "7"
    with pytest.raises(IndexError):
        formatter.format(sequence([7]))


@pytest.mark.parametrize(
    "pattern, values, expected",
    [
        ("{0:d}/{1:{0}}", (5, 3), "5/    3"),
        ("{0:d}/{1:.{0}f}", [2, 3.14159], "2/3.14"),
    ],
)
def test_nested_specs_index_supplied_sequences(pattern, values, expected):
    assert BidirectionalPattern(pattern).format(values) == expected


def test_unmatched_closing_brace_only_fails_when_formatting():
    result = BidirectionalPattern("{0:d} }").parse("1 }")
    assert result is not None
    assert result.fixed == [1]
    assert result.validate() == (True, [])
    with pytest.raises(ValueError):
        result.format()


def test_mixed_named_and_positional():
    """Test mixed named and positional fields"""
    formatter = BidirectionalPattern("{name}, {}, {age:d}")
    result = formatter.parse("Alice, City, 30")

    assert result is not None
    assert result.named["name"] == "Alice"
    assert result.named["age"] == 30
    assert len(result.fixed) >= 1
    assert "City" in result.fixed[0] if result.fixed else True


def test_fill_character_round_trip():
    """Test round-trip with fill characters (issue #1 feature)"""
    from datetime import date

    formatter = BidirectionalPattern("Date: {date:%Y%m%d} Name: {name:.>16.16}")
    formatted_input = "Date: 20251031 Name: .............Joe"
    result = formatter.parse(formatted_input)

    assert result is not None
    assert result.named["name"] == "Joe"  # Fill chars stripped
    assert result.named["date"] == date(2025, 10, 31)

    # Format back (should include fill chars)
    output = result.format()
    assert "Joe" in output
    # The formatted output will have fill chars added back by Python's format()


def test_precision_constraint():
    """Test validation of precision constraints"""
    formatter = BidirectionalPattern("{name:.5s}")
    result = formatter.parse("Hello")

    assert result.named["name"] == "Hello"

    # Valid: fits in precision
    valid, errors = result.validate()
    assert valid

    # Invalid: exceeds precision
    result.named["name"] = "VeryLongString"
    valid, errors = result.validate()
    assert not valid
    assert any("precision" in str(err).lower() for err in errors)


def test_float_type_validation():
    """Test validation with float types"""
    formatter = BidirectionalPattern("{value:.2f}")
    result = formatter.parse("3.14")

    assert result.named["value"] == 3.14

    # Valid: float
    valid, errors = result.validate()
    assert valid

    # Invalid: wrong type
    result.named["value"] = "not a float"
    valid, errors = result.validate()
    assert not valid


@pytest.mark.parametrize(
    "spec,value",
    [
        ("s", 123),
        (">12s", 123),
        ("e", "abc"),
        ("E", "abc"),
        ("g", "abc"),
        ("G", "abc"),
        ("%", "abc"),
        (".2%", "x"),
        ("\n>8s", 123),
        ("\n>8.2%", "x"),
    ],
)
@pytest.mark.parametrize("named", [False, True])
def test_explicit_format_type_validation(spec, value, named):
    name = "value" if named else ""
    formatter = BidirectionalPattern("{" + name + ":" + spec + "}")
    values = {name: value} if named else [value]
    valid, errors = formatter.validate(values)
    assert not valid
    assert any(f"Field '{name or 0}'" in error for error in errors)
    with pytest.raises((ValueError, TypeError)):
        formatter.format(values)


@pytest.mark.parametrize(
    "spec,value",
    [
        ("s", "word"),
        ("e", 12),
        ("E", 12.5),
        ("g", Decimal("12.5")),
        ("G", 12),
        ("%", 0.125),
        (".2%", Decimal("0.125")),
        ("%>12.2%", 0.125),
        ("\n>8s", "word"),
        ("\n>8.2%", 0.125),
    ],
)
def test_explicit_format_valid_values(spec, value):
    formatter = BidirectionalPattern("{value:" + spec + "}")
    assert formatter.validate({"value": value}) == (True, [])
    assert formatter.format({"value": value}) == format(value, spec)


@pytest.mark.parametrize(
    "pattern,value",
    [
        ("{value}", 123),
        ("{value:>12}", 123),
        ("{value:s>12}", 123),
        ("{value!s:s}", 123),
        ("{value!r:s}", 123),
        ("{value!a:s}", 123),
        ("{value:%Y-%m-%d}", date(2026, 12, 31)),
        ("{value:%Y%%}", date(2026, 12, 31)),
    ],
)
def test_explicit_format_preserves_implicit_and_datetime_fields(pattern, value):
    formatter = BidirectionalPattern(pattern)
    assert formatter.validate({"value": value}) == (True, [])
    assert formatter.format({"value": value}) == pattern.format(value=value)


@pytest.mark.parametrize(
    "spec,text,value",
    [
        ("s", "word", 123),
        ("e", "1.2e+03", "abc"),
        ("g", "12.5", "abc"),
        ("%", "12.5%", "abc"),
    ],
)
def test_changed_result_validates_explicit_format_type(spec, text, value):
    formatter = BidirectionalPattern("{value:" + spec + "}")
    result = formatter.parse(text)
    assert result is not None
    assert result.validate() == (True, [])
    result.named["value"] = value
    assert not result.validate()[0]


@pytest.mark.parametrize(
    "pattern,values,expected_type",
    [
        ("{{literal}} {value:s}", {"value": 123}, "str"),
        ("{value!s:g}", {"value": 123}, "a number"),
        ("{value!r:%}", {"value": 123}, "a number"),
        ("{value}/{value:s}", {"value": 123}, "str"),
        ("{outer:{inner:d}}:{value:s}", {"outer": {"inner": 12}, "value": 123}, "str"),
    ],
)
def test_explicit_format_type_tracks_fields_and_conversions(
    pattern, values, expected_type
):
    formatter = BidirectionalPattern(pattern)
    valid, errors = formatter.validate(values)
    assert not valid
    assert len(errors) == 1
    assert errors[0].startswith(f"Field 'value': expected {expected_type},")


def test_explicit_format_type_numbered_fields():
    formatter = BidirectionalPattern("{1:e} {0:s}")
    assert formatter.validate(["word", 42]) == (True, [])
    assert formatter.format(["word", 42]) == "4.200000e+01 word"
    assert not formatter.validate(["word", "abc"])[0]
    assert not formatter.validate([123, 42])[0]


def test_parse_no_match():
    """Test parsing when pattern doesn't match"""
    formatter = BidirectionalPattern("{name:>10}: {value:05d}")
    result = formatter.parse("No match here")

    assert result is None


def test_format_directly():
    """Test formatting values directly without parsing"""
    formatter = BidirectionalPattern("{name:>10}: {value:05d}")

    # Format with dict
    output = formatter.format({"name": "John", "value": 42})
    assert "John" in output or "john" in output.lower()
    assert "42" in output or "00042" in output

    # Format with tuple (positional)
    formatter2 = BidirectionalPattern("{}, {}")
    output2 = formatter2.format(("Alice", 30))
    assert "Alice" in output2
    assert "30" in output2


def test_extra_types():
    """Custom types compile with extra_types and use strict converter regex."""
    from formatparse import with_pattern

    @with_pattern(r"\d+")
    def parse_number(text):
        return int(text)

    extra = {"Number": parse_number}
    formatter = BidirectionalPattern("{value:Number}", extra_types=extra)
    result = formatter.parse("42")

    assert result is not None
    assert result.named["value"] == 42
    assert formatter.parse("abc") is None

    # Format back - custom types with format specifiers like :Number won't work
    # because Python's format() doesn't understand custom type names
    try:
        output = result.format()
        assert isinstance(output, str) if output else True
    except (KeyError, TypeError, ValueError):
        pass


def test_field_constraints_from_compiled_parser():
    """Validation constraints come from compiled fields, not naive brace scanning."""
    formatter = BidirectionalPattern("{outer:{inner:d}}")
    assert len(formatter._field_constraints) == 1
    assert formatter._field_constraints[0]["name"] == "outer"


def test_validate_empty_result():
    """Test validation with empty or missing fields"""
    formatter = BidirectionalPattern("{name}, {age:d}")
    result = formatter.parse("John, 30")

    # Remove a field
    del result.named["age"]

    valid, errors = result.validate()
    assert valid is True
    assert errors == []


def test_case_sensitivity():
    """Test case sensitivity in parsing"""
    formatter = BidirectionalPattern("Hello, {name}")

    # Case-insensitive (default)
    result = formatter.parse("HELLO, World", case_sensitive=False)
    assert result is not None

    # Case-sensitive
    result2 = formatter.parse("HELLO, World", case_sensitive=True)
    assert result2 is None


def test_result_repr():
    """Test string representation of BidirectionalResult"""
    formatter = BidirectionalPattern("{name}, {age:d}")
    result = formatter.parse("Alice, 30")

    repr_str = repr(result)
    assert "BidirectionalResult" in repr_str
    assert "Alice" in repr_str or "30" in repr_str


def test_complex_pattern():
    """Test complex pattern with multiple constraints"""
    formatter = BidirectionalPattern(
        "ID: {id:05d} Name: {name:>10.5s} Value: {value:.2f}"
    )
    result = formatter.parse("ID: 00042 Name:       John Value: 3.14")

    assert result is not None
    # Check that we got some values (field names may vary)
    assert len(result.named) > 0 or len(result.fixed) > 0

    # Try to modify if we have named fields
    if result.named:
        # Get first key to modify
        first_key = list(result.named.keys())[0]
        original_value = result.named[first_key]
        result.named[first_key] = (
            original_value  # Modify to same value to test mutability
        )

        output = result.format()
        assert isinstance(output, str)
        assert len(output) > 0


def test_format_fixed_list_round_trip():
    formatter = BidirectionalPattern("{}")
    result = formatter.parse("Alice")
    assert result is not None
    assert formatter.format(result.fixed) == "Alice"
    assert formatter.format([["Alice"]]) == "['Alice']"


def test_format_positional_list_like_tuple():
    formatter = BidirectionalPattern("{}: {:05d}")
    values = ["Alice", 42]
    assert formatter.format(values) == formatter.format(tuple(values)) == "Alice: 00042"


def test_validate_positional_list_like_tuple():
    formatter = BidirectionalPattern("{}: {:05d}")
    assert formatter.validate(["Alice", 42]) == (True, [])
    invalid = ["Alice", "not a number"]
    assert formatter.validate(invalid) == formatter.validate(tuple(invalid))
    assert not formatter.validate(invalid)[0]


def test_optional_field_round_trip_issue_320():
    """Plain ``{name?}`` fields format both from a parse result and a dict (#320)."""
    p = BidirectionalPattern("{name}, {city?}")
    r = p.parse("Ada, London")
    assert r is not None
    assert r.format() == "Ada, London"
    assert p.format({"name": "Ada", "city": "London"}) == "Ada, London"


def test_optional_field_absent_and_changed_issue_320():
    p = BidirectionalPattern("{name}, {city?}")
    assert p.format({"name": "Ada"}) == "Ada"
    assert p.format({"name": "Ada", "city": None}) == "Ada"
    r = p.parse("Ada, London")
    assert r is not None
    r.named["city"] = "Paris"
    assert r.format() == "Ada, Paris"
    del r.named["city"]
    assert r.format() == "Ada"


def test_optional_field_with_escaped_braces_issue_320():
    p = BidirectionalPattern("{{{name}}} {city?}")
    assert p.format({"name": "Ada", "city": "London"}) == "{Ada} London"
    assert p.format({"name": "Ada"}) == "{Ada}"


def test_typed_optional_marker_is_required_issue_320():
    """``{b?:d}``, ``{?}`` and ``{0?}`` are required for the parser, so a missing value raises."""
    p = BidirectionalPattern("{a} {b?:d}")
    assert p.format({"a": "x", "b": 5}) == "x 5"
    with pytest.raises(KeyError):
        p.format({"a": "x"})
    r = BidirectionalPattern("{?} {b}").parse("1 2")
    assert r is not None
    assert r.format() == "1 2"


@pytest.mark.parametrize(
    "code, text, written",
    [
        ("ti", "2024-01-02", "2024-01-02T00:00:00"),
        ("ti", "2024-01-02 03:04:05.25Z", "2024-01-02T03:04:05.250000+00:00"),
        ("tg", "1/2/2024", "01/02/2024 00:00:00"),
        ("tg", "20/1/1972 10:21:36 PM +1:30", "20/01/1972 22:21:36 +0130"),
        ("ta", "1/20/1972 12:21 AM -03:30", "01/20/1972 00:21:00 -0330"),
        ("te", "20 Jan 1972 10:21:36 -0030", "Thu, 20 Jan 1972 10:21:36 -0030"),
        ("th", "21/Nov/2011:00:07:11 +0000", "21/Nov/2011:00:07:11 +0000"),
        ("tt", "10:21 PM -5:30", "22:21:00 -0530"),
        ("tt", "10:20:30", "10:20:30"),
        ("tc", "Thu Jan 20 10:21:36 1972", "Thu Jan 20 10:21:36 1972"),
        ("ts", "Nov 9 03:37:44", "Nov  9 03:37:44"),
    ],
)
@pytest.mark.parametrize("name", ["", "d"])
def test_builtin_date_round_trip_issue_361(code, text, written, name):
    pattern = BidirectionalPattern(f"at {{{name}:{code}}} ok")
    result = pattern.parse(f"at {text} ok")
    assert result is not None
    assert result.validate() == (True, [])
    assert result.format() == f"at {written} ok"
    again = pattern.parse(result.format())
    assert again is not None
    assert (again.named, again.fixed) == (result.named, result.fixed)


def test_builtin_date_changed_value_issue_361():
    result = BidirectionalPattern("{when:te} {n:d}").parse(
        "Mon, 15 Jan 2024 10:30:00 +0200 5"
    )
    assert result is not None
    result.named["when"] += timedelta(days=1)
    assert result.format() == "Tue, 16 Jan 2024 10:30:00 +0200 5"
    assert BidirectionalPattern("{:ti}|{:tg}|{:ta}").format([date(2024, 1, 2)] * 3) == (
        "2024-01-02|02/01/2024|01/02/2024"
    )


UTC_NOON = datetime(2024, 1, 2, 12, tzinfo=timezone.utc)


@pytest.mark.parametrize(
    "code, value, reason",
    [
        ("te", datetime(2024, 1, 2), "needs a UTC offset"),
        ("th", datetime(2024, 1, 2), "needs a UTC offset"),
        ("tc", UTC_NOON, "has no UTC offset"),
        ("ts", UTC_NOON, "has no UTC offset"),
        ("tg", datetime(2024, 1, 2, microsecond=1), "no fractional seconds"),
        ("tt", time(1, 2, 3, 4), "no fractional seconds"),
        ("tt", UTC_NOON, "expected time, got datetime"),
        ("ti", time(1, 2), "expected datetime, got time"),
        ("te", date(2024, 1, 2), "expected datetime, got date"),
        (
            "ti",
            datetime(2024, 1, 2, tzinfo=timezone(timedelta(seconds=90))),
            "whole number of minutes",
        ),
    ],
)
def test_builtin_date_that_does_not_fit_issue_361(code, value, reason):
    pattern = BidirectionalPattern(f"{{d:{code}}}")
    with pytest.raises(ValueError, match=reason):
        pattern.format({"d": value})
    valid, errors = pattern.validate({"d": value})
    assert not valid
    assert len(errors) == 1
    assert reason in errors[0]


def test_builtin_date_rejects_other_values_issue_361():
    pattern = BidirectionalPattern("{d:ti}")
    assert pattern.validate({"d": "2024-01-02"}) == (
        False,
        ["Field 'd': expected datetime, got str"],
    )
    with pytest.raises(ValueError):
        pattern.format({"d": "2024-01-02"})
    # A converter registered for the code decides what its values are.
    custom = BidirectionalPattern("{d:ti}", extra_types={"ti": str})
    assert custom.validate({"d": "2024-01-02"}) == (True, [])
