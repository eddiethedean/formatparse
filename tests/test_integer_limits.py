"""Signed integer limits and radix prefixes (issue #186)."""

import pytest

from formatparse import parse


@pytest.mark.parametrize(
    "code, spelling",
    [
        ("d", "d"),
        ("i", "d"),
        ("b", "b"),
        ("b", "#b"),
        ("o", "o"),
        ("o", "#o"),
        ("x", "x"),
        ("X", "#X"),
        ("d", "#x"),
    ],
)
def test_signed_integer_limits(code, spelling):
    """Apply the sign before checking the 64-bit range, including after a prefix."""
    pattern = "{n:" + code + "}"
    for value in (-(2**63), -(2**63) + 1, 2**63 - 1):
        assert parse(pattern, format(value, spelling))["n"] == value
    for value in (-(2**63) - 1, 2**63):
        with pytest.raises(ValueError, match="Invalid integer"):
            parse(pattern, format(value, spelling))


def test_integer_sign_before_padding():
    """Padding between the sign and the digits does not change the lower limit."""
    assert parse("{n:d}", "- 9223372036854775808")["n"] == -(2**63)
    assert parse("{n:*=23d}", "-***9223372036854775808")["n"] == -(2**63)


def test_hexadecimal_leading_zero_and_b():
    """In a hex field the B in 0B is a digit."""
    assert parse("{n:x}", "0B")["n"] == 11
    assert parse("{n:X}", "-0b1")["n"] == -177
