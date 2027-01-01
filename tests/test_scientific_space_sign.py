"""Regression tests for #323: ``{: e}`` reads positive values."""

import pytest

from formatparse import compile as fp_compile
from formatparse import findall, parse, search


@pytest.mark.parametrize("pattern", ["{: e}", "{: .2E}", "{: E}"])
@pytest.mark.parametrize("value", [42, -42, 0])
def test_space_sign_round_trips(pattern, value):
    text = pattern.format(value)
    assert fp_compile(pattern).is_match(text)
    assert parse(pattern, text)[0] == float(value)


def test_issue_examples():
    assert parse("{: e}", " 4.200000e+01")[0] == 42.0
    assert parse("{: .2E}", " 4.20E+01")[0] == 42.0


def test_both_letter_cases_and_deferred_conversion():
    assert parse("{: e}", " 1.5e+02")[0] == 150.0
    assert parse("{: E}", " 1.5E+02")[0] == 150.0
    assert fp_compile("{: e}").parse(" 1.5e+02")[0] == 150.0


def test_scan_positive_and_negative():
    assert search("v={: e}", "v= 4.2e+01")[0] == 42.0
    assert [r[0] for r in findall("{: e};", " 1.0e+00; 2.0e+00;-3.0e+00;")] == [
        1.0,
        2.0,
        -3.0,
    ]
