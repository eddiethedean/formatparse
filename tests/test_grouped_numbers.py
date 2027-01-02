"""Comma-grouped numbers in ``d``, ``f`` and ``F`` fields (#310)."""

from decimal import Decimal

from formatparse import findall, parse


def test_parse_grouped_integer():
    assert parse("{:,d}", "1,234,567")[0] == 1234567
    assert parse("{:,d}", "-1,234")[0] == -1234
    assert parse("{:,d}", "1234")[0] == 1234


def test_parse_grouped_integer_rejects_bad_groups():
    assert parse("{:,d}", "1,23") is None
    assert parse("{:,d}", "1234,567") is None


def test_parse_grouped_float_and_decimal():
    assert parse("{:,.2f}", "1,234.50")[0] == 1234.5
    assert parse("{:,.2F}", "1,234.50")[0] == Decimal("1234.50")
    assert parse("{:,.0f}", "1,234")[0] == 1234.0


def test_findall_grouped_integer():
    assert [r[0] for r in findall("{:,d}", "a 1,234 b 5,678,901")] == [1234, 5678901]


def test_findall_grouped_integer_does_not_split_mid_run():
    assert [r[0] for r in findall("{:,d}", "1,2345")] == [1, 2345]


def test_grouped_integer_ignores_non_ascii_digits():
    assert parse("{:,d}", "\u0661\u0662\u0663") is None
    assert list(findall("{:,d}", "\u0661\u0662\u0663")) == []


def test_format_output_round_trips():
    assert parse("{:,d}", format(1234567, ",d"))[0] == 1234567
    assert parse("{:,.2f}", format(1234567.5, ",.2f"))[0] == 1234567.5
