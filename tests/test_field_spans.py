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


def test_compiled_leading_text_spans():
    parser = compile("{message} END")
    for message in ("x" * 4096, "雪é🚀" * 2048 + " END more"):
        for suffix in (" END", " end"):
            text = message + suffix
            match = parser.parse(text, evaluate_result=False)
            assert match.span == (0, len(text))
            for result in (parser.parse(text), match.evaluate_result()):
                assert result.named == {"message": message}
                assert result.span == (0, len(text))
                assert result.spans == {"message": (0, len(message))}
        assert parser.parse(message + " end", case_sensitive=True) is None
        assert parser.parse(message + " END not-final") is None
        assert parser.parse(message + " BEND") is None


def test_compiled_leading_text_before_integer_spans():
    parser = compile("{message} {id:d}")
    for message in ("x" * 4096, "雪é🚀" * 2048 + " 123 words"):
        for number, value in (("42", 42), ("-42", -42)):
            text = message + " " + number
            match = parser.parse(text, evaluate_result=False)
            assert match.span == (0, len(text))
            for result in (parser.parse(text), match.evaluate_result()):
                assert result.named == {"message": message, "id": value}
                assert type(result.named["id"]) is int
                assert result.spans == {
                    "message": (0, len(message)),
                    "id": (len(message) + 1, len(text)),
                }
        assert parser.parse(message + " 42 not-final") is None
        assert parser.parse(message + " invalid") is None

    # A detached sign or non-breaking space is not part of the leading message.
    for text, value, id_span in (
        ("a - 42", -42, (2, 6)),
        ("a\u00a0 42", 42, (3, 5)),
    ):
        match = parser.parse(text, evaluate_result=False)
        for result in (parser.parse(text), match.evaluate_result()):
            assert result.named == {"message": "a", "id": value}
            assert result.spans == {"message": (0, 1), "id": id_span}
