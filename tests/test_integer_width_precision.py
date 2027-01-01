"""Integer (and radix) fields with both width and precision (GitHub #82, parse#107)."""

import pytest

from formatparse import parse, search


def test_issue82_hex_white_six_nibbles_three_fields():
    r = parse("#{:2.2x}{:2.2x}{:2.2x}", "#FFFFFF")
    assert r is not None
    assert r.fixed == (255, 255, 255)


def test_issue82_decimal_six_digits_three_fields():
    r = parse("{:2.2d}{:2.2d}{:2.2d}", "123456")
    assert r is not None
    assert r.fixed == (12, 34, 56)


def test_issue82_decimal_four_digits_insufficient_for_three_fields():
    assert parse("{:2.2d}{:2.2d}{:2.2d}", "9999") is None


def test_issue82_hex_four_nibbles_insufficient_for_three_fields():
    assert parse("#{:2.2x}{:2.2x}{:2.2x}", "#FFFF") is None


def test_issue82_hex_three_nibbles_insufficient_for_three_fields():
    assert parse("#{:2.2x}{:2.2x}{:2.2x}", "#FFF") is None


def test_issue82_binary_adjacent_bounded():
    r = parse("{:2.2b}{:2.2b}", "1111")
    assert r is not None
    assert r.fixed == (3, 3)


def test_issue82_octal_adjacent_bounded():
    r = parse("{:2.2o}{:2.2o}", "7777")
    assert r is not None
    assert r.fixed == (63, 63)


def test_issue82_zero_pad_width_and_precision():
    r = parse("v:{n:02.2d}", "v:99")
    assert r is not None
    assert r.named["n"] == 99
    assert parse("v:{n:02.2d}", "v:999") is None


def test_issue82_width_2_precision_5_allows_three_digit_decimal():
    r = parse("n:{n:2.5d}", "n:999")
    assert r is not None
    assert r.named["n"] == 999


def test_issue82_regression_leading_space_decimal_still_allowed():
    r = parse("x:{a:2.2d}", "x:  99")
    assert r is not None
    assert r.named["a"] == 99


@pytest.mark.parametrize(
    "spec", ["04x", "04X", "+06x", "#06x", "06o", "#08o", "010b", "#012b"]
)
@pytest.mark.parametrize("value", [0, 1, 10, 171, 255])
def test_zero_padded_radix_round_trip(spec, value):
    """Zero padding keeps the digits of the base (issue #169)."""
    pattern = f"{{x:{spec}}}"
    text = pattern.format(x=value)
    assert parse(pattern, text).named["x"] == value
    assert search(pattern, f"n = {text};").named["x"] == value


@pytest.mark.parametrize(
    "pattern, text",
    [
        ("{x:04b}", "0021"),
        ("{x:04o}", "0099"),
        ("{x:04x}", "00fg"),
        ("{x:04d}", "00ff"),
    ],
)
def test_zero_padded_radix_rejects_other_digits(pattern, text):
    assert parse(pattern, text) is None


def test_zero_padded_radix_keeps_width_limit():
    assert parse("{a:02x}{b:02x}", "ff0a").named == {"a": 255, "b": 10}
    assert parse("{x:02x}", "fff") is None


def test_zero_padded_hex_after_datetime_offset():
    result = parse("{dt:tg}{id:04x}", "20/1/1972 10:21:36 AM +01:0000ff")
    assert result.named["id"] == 255


@pytest.mark.parametrize("spec", ["#06x", "#06X", "#08o", "#012b"])
@pytest.mark.parametrize("value", [0, 10, 255])
def test_prefixed_radix_between_datetime_offset_and_literal(spec, value):
    pattern = f"{{dt:tg}}{{id:{spec}}}!"
    text = f"20/1/1972 10:21:36 AM +01:00{value:{spec}}!"
    result = parse(pattern, text)
    assert result is not None
    assert result.named["id"] == value
