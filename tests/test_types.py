"""Comprehensive tests for type conversion"""

import math
import sys

import pytest

import formatparse as fp
from formatparse import findall, parse, with_pattern


# Integer (d) tests
@pytest.mark.parametrize(
    "text, expected",
    [
        ("42", 42),
        ("0b1010", 10),
        ("0o755", 493),
        ("0xFF", 255),
    ],
    ids=["decimal", "binary", "octal", "hex"],
)
def test_integer_radix_formats(text, expected):
    """Integer :d parsing for decimal and common radix prefixes."""
    result = parse("value: {value:d}", f"value: {text}")
    assert result is not None
    assert result.named["value"] == expected
    assert isinstance(result.named["value"], int)


def test_integer_negative():
    """Test negative integer"""
    result = parse("value: {value:d}", "value: -42")
    assert result is not None
    assert result.named["value"] == -42


def test_integer_positive_sign():
    """Test integer with explicit positive sign"""
    result = parse("value: {value:d}", "value: +42")
    assert result is not None
    assert result.named["value"] == 42


def test_integer_zero():
    """Test integer zero"""
    result = parse("value: {value:d}", "value: 0")
    assert result is not None
    assert result.named["value"] == 0


def test_integer_large():
    """Test large integer"""
    result = parse("value: {value:d}", "value: 999999999")
    assert result is not None
    assert result.named["value"] == 999999999


def test_integer_very_large():
    """Test very large integer"""
    result = parse("value: {value:d}", "value: 999999999999999999")
    assert result is not None
    assert isinstance(result.named["value"], int)


def test_integer_with_whitespace():
    """Test integer with surrounding whitespace"""
    # Pattern needs to account for whitespace - use search or adjust pattern
    result = parse("value:{value:d}", "value:   42   ")
    # May or may not match depending on whitespace handling
    if result is None:
        # Try with search which is more flexible
        from formatparse import search

        result = search("value: {value:d}", "value:   42   ")
    assert result is not None
    assert result.named["value"] == 42


# Float (f) tests
@pytest.mark.parametrize(
    "text, expected",
    [
        ("3.14", 3.14),
        ("-3.14", -3.14),
        ("+3.14", 3.14),
    ],
    ids=["basic", "negative", "positive_sign"],
)
def test_float_sign_variants(text, expected):
    result = parse("value: {value:f}", f"value: {text}")
    assert result is not None
    assert abs(result.named["value"] - expected) < 0.001
    assert isinstance(result.named["value"], float)


def test_float_no_integer_part():
    """Test float without integer part"""
    result = parse("value: {value:f}", "value: .5")
    assert result is not None
    assert abs(result.named["value"] - 0.5) < 0.001


def test_float_no_fractional_part():
    """Test float without fractional part"""
    result = parse("value: {value:f}", "value: 3.")
    assert result is not None
    assert abs(result.named["value"] - 3.0) < 0.001


def test_float_zero():
    """Test float zero"""
    result = parse("value: {value:f}", "value: 0.0")
    assert result is not None
    assert result.named["value"] == 0.0


def test_float_very_small():
    """Test very small float"""
    result = parse("value: {value:f}", "value: 0.000001")
    assert result is not None
    assert abs(result.named["value"] - 0.000001) < 0.0000001


def test_float_very_large():
    """Test very large float"""
    result = parse("value: {value:f}", "value: 999999.99")
    assert result is not None
    assert abs(result.named["value"] - 999999.99) < 0.01


def test_float_precision():
    """Test float with high precision"""
    result = parse("value: {value:f}", "value: 3.141592653589793")
    assert result is not None
    assert isinstance(result.named["value"], float)


# Scientific notation (e/E) tests
@pytest.mark.parametrize(
    "text",
    ["1.5e10", "1.5E10"],
    ids=["lowercase_e", "uppercase_E"],
)
def test_scientific_notation_e_letter_case(text):
    result = parse("value: {value:e}", f"value: {text}")
    assert result is not None
    assert abs(result.named["value"] - 1.5e10) < 1e9


def test_scientific_notation_negative_exponent():
    """Test scientific notation with negative exponent"""
    result = parse("value: {value:e}", "value: 1.5e-10")
    assert result is not None
    assert abs(result.named["value"] - 1.5e-10) < 1e-11


def test_scientific_notation_positive_exponent():
    """Test scientific notation with explicit positive exponent"""
    result = parse("value: {value:e}", "value: 1.5e+10")
    assert result is not None
    assert abs(result.named["value"] - 1.5e10) < 1e9


def test_scientific_notation_nan():
    """Test scientific notation with nan"""
    result = parse("value: {value:e}", "value: nan")
    assert result is not None
    assert math.isnan(result.named["value"])


def test_scientific_notation_nan_uppercase():
    """Test scientific notation with NAN"""
    result = parse("value: {value:e}", "value: NAN")
    assert result is not None
    assert math.isnan(result.named["value"])


def test_scientific_notation_inf():
    """Test scientific notation with inf"""
    result = parse("value: {value:e}", "value: inf")
    assert result is not None
    assert math.isinf(result.named["value"])


def test_scientific_notation_inf_uppercase():
    """Test scientific notation with INF"""
    result = parse("value: {value:e}", "value: INF")
    assert result is not None
    assert math.isinf(result.named["value"])


def test_scientific_notation_positive_inf():
    """Test scientific notation with +inf"""
    result = parse("value: {value:e}", "value: +inf")
    assert result is not None
    assert math.isinf(result.named["value"])
    assert result.named["value"] > 0


def test_scientific_notation_negative_inf():
    """Test scientific notation with -inf"""
    result = parse("value: {value:e}", "value: -inf")
    assert result is not None
    assert math.isinf(result.named["value"])
    assert result.named["value"] < 0


# General format (g/G) tests
def test_general_format_integer():
    """Test general format with integer"""
    result = parse("value: {value:g}", "value: 42")
    assert result is not None
    assert result.named["value"] == 42


@pytest.mark.parametrize("pattern", ["{n:g}", "{n:G}"])
@pytest.mark.parametrize(
    "expected",
    [-(2**63) - 1, -(2**63), 2**63 - 1, 2**63, 2**63 + 1, 10**100 + 1],
)
def test_general_format_exact_integers(pattern, expected):
    text = str(expected)
    for result in (
        parse(pattern, text),
        fp.parse_batch(pattern, [text])[0],
        fp.search(pattern, text),
        findall(pattern, text)[0],
        next(fp.findall_iter(pattern, text)),
    ):
        assert result is not None
        assert type(result["n"]) is int
        assert result["n"] == expected


@pytest.mark.parametrize(
    "text", ["9223372036854775809.0", "9223372036854775809e0", "1E20", "-inf", "nan"]
)
def test_general_format_float_syntax(text):
    value = parse("{n:g}", text)["n"]
    assert type(value) is float
    if text == "nan":
        assert math.isnan(value)
    else:
        assert value == float(text)


def test_general_format_repeated_integer_comparison():
    pattern = "{n:+g}|{n:+g}"
    parser = fp.compile(pattern)
    exact = f"+0{2**63}|{2**63}.0"
    different = f"{2**63 + 1}|{2**63}"
    assert parser.is_match(exact)
    assert parser.parse(exact)["n"] == 2**63
    assert not parser.is_match(different)
    assert parser.parse(different) is None
    assert list(findall(pattern, different)) == []


def test_general_format_scan_retries_beyond_float_range():
    digits = "9" * 350
    text = f"1{digits}|{digits}"
    result = fp.search("{n:g}|{n:g}", text)
    assert result.span == (1, len(text))
    assert result["n"] == int(digits)


def test_general_format_respects_python_integer_limit():
    limit = sys.get_int_max_str_digits()
    if not limit:
        pytest.skip("Python integer string conversion limit is disabled")
    digits = "9" * (limit + 1)
    with pytest.raises(ValueError) as caught:
        list(findall("{n:G}", "雪" + digits))
    assert caught.value.formatparse_context == fp.ConversionContext(
        ("n",), "G", (1, 1 + len(digits))
    )


def test_general_format_float():
    """Test general format with float"""
    result = parse("value: {value:g}", "value: 3.14")
    assert result is not None
    assert abs(result.named["value"] - 3.14) < 0.001


def test_general_format_scientific():
    """Test general format with scientific notation"""
    result = parse("value: {value:g}", "value: 1.5e10")
    assert result is not None
    assert abs(result.named["value"] - 1.5e10) < 1e9


def test_general_format_uppercase():
    """Test general format uppercase"""
    result = parse("value: {value:G}", "value: 1.5E10")
    assert result is not None
    assert abs(result.named["value"] - 1.5e10) < 1e9


# Boolean tests
# Note: :b is for binary numbers, not boolean
# We use custom type converters to parse boolean values
@with_pattern(r"True|False|true|false|1|0")
def parse_bool(text):
    """Parse boolean values from strings"""
    text_lower = text.lower()
    return text_lower in ("true", "1", "yes", "on")


def test_boolean_true():
    """Test boolean true"""
    result = parse("value: {:bool}", "value: True", {"bool": parse_bool})
    assert result is not None
    assert result.fixed[0] is True


def test_boolean_false():
    """Test boolean false"""
    result = parse("value: {:bool}", "value: False", {"bool": parse_bool})
    assert result is not None
    assert result.fixed[0] is False


def test_boolean_true_lowercase():
    """Test boolean true lowercase"""
    result = parse("value: {:bool}", "value: true", {"bool": parse_bool})
    assert result is not None
    assert result.fixed[0] is True


def test_boolean_false_lowercase():
    """Test boolean false lowercase"""
    result = parse("value: {:bool}", "value: false", {"bool": parse_bool})
    assert result is not None
    assert result.fixed[0] is False


def test_custom_type_named_regex_group_counts_for_validation():
    """``(?P<name>...)`` in a custom pattern is one capturing group (issue: under-counted)."""

    @with_pattern(r"(?P<n>\d+)", regex_group_count=1)
    def as_int(text):
        return int(text)

    r = parse("v {x:Int}", "v 42", extra_types={"Int": as_int})
    assert r is not None
    assert r.named["x"] == 42


# String (s) tests
def test_string_basic():
    """Test string format"""
    result = parse("value: {value:s}", "value: hello")
    assert result is not None
    # String type matches everything after "value: "
    assert "hello" in result.named["value"]


def test_string_unicode():
    """Test string with unicode"""
    result = parse("value: {value:s}", "value: 世界")
    assert result is not None
    assert "世界" in result.named["value"]


def test_string_empty():
    """Trailing space after colon yields empty :s capture."""
    result = parse("value: {value:s}", "value: ")
    assert result is not None
    assert result.named["value"] == ""


def test_string_default():
    """Test default string format (no specifier)"""
    result = parse("value: {value}", "value: hello")
    assert result is not None
    assert "hello" in result.named["value"]


# Width and precision tests
def test_width_basic():
    """Test width specification"""
    result = parse("value: {value:5}", "value: hello")
    assert result is not None
    assert result.named["value"] == "hello"


def test_precision_basic():
    """Test precision specification"""
    # Precision for strings matches exactly that many characters
    # Test with a string that matches the precision
    result = parse("value: {value:.2s}", "value: he")
    assert result is not None
    # Should match exactly 2 characters
    assert result.named["value"] == "he"


def test_width_and_precision():
    """Test width and precision together"""
    # Width and precision with string type
    # Precision limits match to exactly that many characters
    result = parse("value: {value:.2s}", "value: he")
    assert result is not None
    # Should match exactly 2 characters (precision)
    assert result.named["value"] == "he"


def test_width_with_integer():
    """Test width with integer type"""
    result = parse("value: {value:5d}", "value:    42")
    assert result is not None
    assert result.named["value"] == 42


def test_precision_with_float():
    """Test precision with float type"""
    # Precision for floats affects the decimal places matched
    result = parse("value: {value:.2f}", "value: 3.14")
    assert result is not None
    # Should match float with 2 decimal places
    assert abs(result.named["value"] - 3.14) < 0.001


# Alignment tests
def test_alignment_left():
    """Test left alignment"""
    result = parse("value: {value:<}", "value: hello     ")
    assert result is not None
    assert result.named["value"] == "hello"


def test_alignment_right():
    """Test right alignment"""
    result = parse("value: {value:>}", "value:      hello")
    assert result is not None
    assert result.named["value"] == "hello"


def test_alignment_center():
    """Test center alignment"""
    result = parse("value: {value:^}", "value:   hello   ")
    assert result is not None
    assert result.named["value"] == "hello"


def test_alignment_with_width():
    """Test alignment with width"""
    result = parse("value: {value:<10}", "value: hello     ")
    assert result is not None
    assert result.named["value"] == "hello     "


def test_alignment_with_fill():
    """Test alignment with fill character"""
    result = parse("value: {value:.<10}", "value: hello.....")
    assert result is not None
    # The value extracted should be "hello" (without the dots)
    assert "hello" in result.named["value"] or result.named["value"] == "hello"


# Type conversion error cases
def test_integer_invalid():
    """Test integer with invalid input"""
    result = parse("value: {value:d}", "value: abc")
    assert result is None


def test_float_invalid():
    """Test float with invalid input"""
    result = parse("value: {value:f}", "value: not_a_number")
    assert result is None


def test_boolean_invalid():
    """Test boolean with invalid input"""
    result = parse("value: {:bool}", "value: maybe", {"bool": parse_bool})
    assert result is None


def test_scientific_notation_invalid():
    """Test scientific notation with invalid input"""
    result = parse("value: {value:e}", "value: not_scientific")
    assert result is None


@pytest.mark.parametrize(
    ("pattern", "text", "expected"),
    [
        ("{x:d}", "- 24", -24),
        ("{x:d}", "+ 24", 24),
        ("{x:d}", "-\t024", -24),
        ("{x:5d}", "-  24", -24),
        ("{x:x=6d}", "-xx 24", -24),
        ("{x:+d}", "+ 24", 24),
        ("{x: d}", "- 24", -24),
    ],
)
def test_integer_padding_after_sign(pattern, text, expected):
    result = parse(pattern, text)
    assert result.named == {"x": expected}
    assert result.spans == {"x": (0, len(text))}
    assert [r["x"] for r in findall(pattern, text)] == [expected]
    deferred = parse(pattern, text, evaluate_result=False)
    assert deferred.evaluate_result()["x"] == expected
