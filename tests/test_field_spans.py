"""ParseResult.field_spans exposes named field spans only, in Python character indices."""

from formatparse import parse, search


def test_field_spans_named_only():
    result = parse("{x:d}", "42")

    assert result.spans == {"x": (0, 2)}
    assert result.field_spans == {"x": (0, 2)}


def test_field_spans_positional_only():
    result = parse("{}", "42")

    assert result.spans == {0: (0, 2)}
    assert result.field_spans == {}


def test_field_spans_mixed_pattern():
    result = parse("{}:{name}", "42:abc")

    assert result.spans == {0: (0, 2), "name": (3, 6)}
    assert result.field_spans == {"name": (3, 6)}


def test_field_spans_use_python_character_indices():
    result = search("value={value:d}", "é雪🚀 value=42")

    assert result.spans["value"] == (10, 12)
    assert result.field_spans == {"value": (10, 12)}
