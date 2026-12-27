"""ParseResult.field_spans exposes named field spans only, in Python character indices."""

from formatparse import compile, parse, search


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


def test_compiled_trailing_text_spans():
    parser = compile("{name} | {message}")
    for message in ("", "🚀 | more\ntext", "x" * 4096):
        prefix = "É |   "
        text = prefix + message
        match = parser.parse(text, evaluate_result=False)
        assert match.span == (0, len(text))
        for result in (parser.parse(text), match.evaluate_result()):
            assert result.named == {"name": "É", "message": message}
            assert result.span == (0, len(text))
            assert result.spans == {"name": (0, 1), "message": (len(prefix), len(text))}
    assert parser.parse("É |") is None


def test_compiled_trailing_positional_text():
    parser = compile("ID={:d}:{}")
    text = "id=42:雪:more"
    assert parser.parse(text, case_sensitive=True) is None
    result = parser.parse(text)
    assert result.fixed == (42, "雪:more")
    assert result.spans == {0: (3, 5), 1: (6, len(text))}
