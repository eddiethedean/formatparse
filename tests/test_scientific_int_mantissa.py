"""Regression tests for #312: ``:e``/``:E`` accept an integer mantissa."""

import pytest

from formatparse import findall, parse, search


@pytest.mark.parametrize(
    "pattern, text, expected",
    [
        ("{:e}", "1e5", 100000.0),
        ("{:e}", "-2e+3", -2000.0),
        ("{:.0e}", "{:.0e}".format(100000.0), 100000.0),
        ("{:.0E}", "{:.0E}".format(100000.0), 100000.0),
        ("{:e}", "1.5e5", 150000.0),
        ("{:g}", "1e5", 100000.0),
    ],
)
def test_issue_examples(pattern, text, expected):
    result = parse(pattern, text)
    assert result is not None
    assert result.fixed == (expected,)


def test_search_finds_integer_mantissa():
    result = search("temp={:e}", "temp=1e5")
    assert result is not None
    assert result.fixed == (100000.0,)


def test_plain_integer_is_still_rejected():
    assert parse("{:e}", "15") is None


@pytest.mark.parametrize(
    "pattern, value, expected",
    [
        ("{:#.0e}", 42.0, 40.0),
        ("{:#.0E}", 42.0, 40.0),
        ("{:#.0%}", 0.42, 0.42),
    ],
)
def test_alternate_form_trailing_decimal_point(pattern, value, expected):
    text = pattern.format(value)
    assert text.split("e")[0].split("E")[0].split("%")[0].endswith(".")
    assert parse(pattern, text).fixed == (expected,)
    assert search(pattern, text).fixed == (expected,)
    assert [r.fixed for r in findall(pattern, text)] == [(expected,)]
