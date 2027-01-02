"""Regression tests for #307: padded signed decimal integers."""

import pytest

from formatparse import findall, parse, search


@pytest.mark.parametrize(
    "pattern", ["{x:8d}", "{x:+8d}", "{x: 8d}"]
)
@pytest.mark.parametrize("value", [1234, -1234, 0])
def test_padded_integer_round_trips(pattern, value):
    text = pattern.format(x=value)
    result = parse(pattern, text)
    assert result is not None
    assert result["x"] == value


def test_issue_examples():
    assert parse("{x:8d}", "   -1234")["x"] == -1234
    assert parse("{x:+8d}", "   +1234")["x"] == 1234
    assert parse("{x:+8d}", "   -1234")["x"] == -1234


def test_adjacent_signed_columns():
    result = parse("{a:5d}{b:5d}", "   12  -12")
    assert result is not None
    assert (result["a"], result["b"]) == (12, -12)


def test_scan_span_includes_leading_padding_for_signed_values():
    result = search("{x:5d}", "a   -12 b")
    assert result is not None
    assert result["x"] == -12
    assert result.spans["x"] == (1, 7)
    assert [r["x"] for r in findall("{x:5d}", "   12  -12")] == [12, -12]
