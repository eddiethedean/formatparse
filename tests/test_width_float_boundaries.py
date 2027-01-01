"""Width-only strings next to padded floats keep their boundaries (#311)."""

import pytest

from formatparse import parse


@pytest.mark.parametrize(
    "pattern, values",
    [
        ("{:1} {:5.1f}", ("A", 1.2)),
        (" {:4} {:2} {:4} {:1} {:12.3f}", ("URUM", " A", "   1", "P", 193030.186)),
    ],
)
def test_padded_float_round_trip(pattern, values):
    text = pattern.format(*values)
    result = parse(pattern, text)
    assert result is not None
    assert result.fixed == values
    assert pattern.format(*result.fixed) == text


@pytest.mark.parametrize(
    "pattern, text, expected",
    [
        ("v: {:3}", "v:     hello", ("hello",)),
        ("name: {:5} {:d}", "name:    Bob   5", ("Bob  ", 5)),
        ("id {:5}", "id\t\tabcde", ("abcde",)),
    ],
)
def test_width_only_strings_without_float_unchanged(pattern, text, expected):
    result = parse(pattern, text)
    assert result is not None
    assert result.fixed == expected
