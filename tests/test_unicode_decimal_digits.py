"""Regression tests for #325: non-ASCII decimal digits in numeric fields."""

from decimal import Decimal

import pytest

from formatparse import findall, parse, search

ARABIC = str.maketrans("0123456789", "٠١٢٣٤٥٦٧٨٩")
FULLWIDTH = str.maketrans("0123456789", "０１２３４５６７８９")

CASES = [
    ("F", "1.2", Decimal("1.2")),
    ("f", "1.2", 1.2),
    ("e", "1.2e3", 1200.0),
    ("E", "1.2E3", 1200.0),
    ("g", "123", 123),
    ("G", "123", 123),
    ("%", "50%", 0.5),
    ("n", "1234", 1234),
    ("g", "9223372036854775808", 9223372036854775808),
]


@pytest.mark.parametrize("table", [ARABIC, FULLWIDTH], ids=["arabic", "fullwidth"])
@pytest.mark.parametrize("spec, text, expected", CASES)
def test_non_ascii_digits_match_ascii(spec, text, expected, table):
    pattern = "{x:" + spec + "}"
    result = parse(pattern, text.translate(table))
    assert result is not None
    assert result["x"] == expected
    assert type(result["x"]) is type(parse(pattern, text)["x"])


@pytest.mark.parametrize("table", [ARABIC, FULLWIDTH], ids=["arabic", "fullwidth"])
def test_search_span_is_in_characters(table):
    text = "v=" + "1.2".translate(table) + ";"
    result = search("v={x:f};", text)
    assert result is not None
    assert result["x"] == 1.2
    assert result.spans["x"] == (2, 5)


@pytest.mark.parametrize("table", [ARABIC, FULLWIDTH], ids=["arabic", "fullwidth"])
def test_repeated_field_compares_across_digit_sets(table):
    result = parse("{x:f} {x:f}", "1.2".translate(table) + " 1.2")
    assert result is not None
    assert result["x"] == 1.2


def test_findall_mixed_digits():
    rows = findall("{x:g};", "123;" + "456".translate(ARABIC) + ";")
    assert [r["x"] for r in rows] == [123, 456]
