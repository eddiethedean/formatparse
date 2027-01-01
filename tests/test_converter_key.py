"""Regression tests for #318: extra_types keys match the exact presentation code."""

import pytest

import formatparse as fp

PATTERN = "{dec:d}/{hex:x}/{bits:b}"
TEXT = "10/10/10"


def _values(result):
    return result["dec"], result["hex"], result["bits"]


def test_mixed_base_record_defaults():
    assert _values(fp.parse(PATTERN, TEXT)) == (10, 16, 2)


def test_d_override_does_not_change_other_bases():
    assert _values(fp.parse(PATTERN, TEXT, {"d": int})) == (10, 16, 2)


def test_radix_keys_override_their_own_fields():
    assert _values(fp.parse(PATTERN, TEXT, {"x": str, "b": str})) == (10, "10", "10")


def test_deferred_evaluation_uses_exact_keys():
    raw = fp.parse(PATTERN, TEXT, evaluate_result=False)
    assert _values(raw.evaluate_result(extra_types={"d": int})) == (10, 16, 2)
    assert _values(raw.evaluate_result(extra_types={"x": str})) == (10, "10", 2)


@pytest.mark.parametrize(
    "spec, text, key, other_key",
    [
        ("{x:X}", "1F", "X", "x"),
        ("{x:o}", "17", "o", "d"),
        ("{x:i}", "17", "i", "d"),
        ("{x:E}", "1.5E+00", "E", "e"),
        ("{x:G}", "1.5", "G", "g"),
    ],
)
def test_exact_code_overrides_and_lowercase_alias_does_not(spec, text, key, other_key):
    assert fp.parse(spec, text, {key: str})["x"] == text
    assert fp.parse(spec, text, {other_key: str})["x"] != text


def test_repeated_field_with_override():
    result = fp.parse("{a:x}-{a:x}", "1f-1f", {"x": str})
    assert result["a"] == "1f"
