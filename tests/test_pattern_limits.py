import pytest

from formatparse import compile


@pytest.mark.parametrize(
    "spec, constraint",
    [
        ("1001d", "Width"),
        ("9" * 40 + "d", "Width"),
        (".1001s", "Precision"),
        ("." + "9" * 40 + "s", "Precision"),
    ],
)
def test_out_of_range_width_or_precision(spec, constraint):
    with pytest.raises(
        ValueError, match=rf"{constraint} .*exceeds maximum allowed 1000"
    ):
        compile("{x:" + spec + "}")


@pytest.mark.parametrize(
    "spec, width, precision",
    [
        ("1000d", 1000, None),
        (".1000s", None, 1000),
        ("0" * 40 + "1000d", 1000, None),
        ("." + "0" * 40 + "1000s", None, 1000),
        ("5.2f", 5, 2),
        ("d", None, None),
    ],
)
def test_valid_width_and_precision_constraints(spec, width, precision):
    constraints = compile("{x:" + spec + "}").field_constraints[0]
    assert constraints["width"] == width
    assert constraints["precision"] == precision
