"""Python-facing result spans count Python string characters, not UTF-8 bytes."""

import pytest

from formatparse import compile, findall, parse, parse_batch, search, with_pattern


@with_pattern(r"[^;]+")
def parse_text(value):
    return value


@pytest.mark.parametrize(
    "text",
    [
        "planet",  # ASCII
        "é",  # accented BMP character
        "雪界",  # CJK characters
        "🚀🌍",  # supplementary-plane characters
        "e\u0301",  # combining sequence: two Python characters
    ],
    ids=["ascii", "accented", "cjk", "emoji", "combining"],
)
def test_parse_spans_use_python_character_indices(text):
    result = parse("{value}", text)

    assert result.named["value"] == text
    assert result.spans["value"] == (0, len(text))
    assert result.span == (0, len(text))


def test_multiple_field_spans_with_mixed_unicode():
    result = parse("{left}|{right}", "é|🚀")

    assert result.spans["left"] == (0, 1)
    assert result.spans["right"] == (2, 3)


def test_empty_field_span_after_unicode_prefix():
    result = parse("🚀A:{value}!", "🚀A:!")

    assert result.named["value"] == ""
    assert result.spans["value"] == (3, 3)


def test_top_level_search_span_after_unicode_prefix():
    result = search("value={value:d}", "é雪🚀 value=42")

    assert result.spans["value"] == (10, 12)


def test_compiled_parser_parse_span():
    result = compile("{value}").parse("é雪🚀")

    assert result.spans["value"] == (0, 3)
    assert result.span == (0, 3)


def test_compiled_parser_search_span_after_unicode_prefix():
    result = compile("value={value:d}").search("é雪🚀 value=42")

    assert result.spans["value"] == (10, 12)


def test_findall_spans_after_unicode_prefix():
    results = list(findall("{value:d}", "🚀1 雪22"))

    assert [result.spans["value"] for result in results] == [(1, 2), (4, 6)]


def test_compiled_parser_findall_iter_spans_after_unicode_prefix():
    results = list(compile("{value:d}").findall_iter("🚀1 雪22"))

    assert [result.spans["value"] for result in results] == [(1, 2), (4, 6)]


def test_parse_batch_spans_use_python_character_indices():
    results = parse_batch("{value}", ["é", "🚀", "e\u0301"])

    assert [result.spans["value"] for result in results] == [(0, 1), (0, 1), (0, 2)]


def test_nested_parse_spans_use_python_character_indices():
    result = parse("{outer:{inner}}", "é🚀")

    assert result.named["outer"].spans["inner"] == (0, 2)
    assert result.named["outer"].span == (0, 2)


def test_non_evaluated_search_match_span_uses_python_character_indices():
    result = search("value={value:d}", "é雪🚀 value=42", evaluate_result=False)

    assert result.span == (4, 12)


def test_compiled_non_evaluated_result_keeps_character_spans_when_evaluated():
    match = compile("{value}").parse("é雪🚀", evaluate_result=False)

    assert match.span == (0, 3)
    result = match.evaluate_result()
    assert result.spans["value"] == (0, 3)


def test_compiled_findall_iter_non_evaluated_match_spans():
    matches = list(compile("{value:d}").findall_iter("🚀1 雪22", evaluate_result=False))

    assert [match.span for match in matches] == [(1, 2), (4, 6)]


def test_findall_non_evaluated_spans_use_python_character_indices():
    matches = list(findall("ID:{value};", "🚀 ID:é; 雪 ID:漢;", evaluate_result=False))

    assert [match.span for match in matches] == [(2, 7), (10, 15)]


def test_findall_python_conversion_fallback_spans_use_character_indices():
    results = list(
        findall(
            "ID:{value:Text};",
            "🚀 ID:é; 雪 ID:漢;",
            extra_types={"Text": parse_text},
        )
    )

    assert [result.spans["value"] for result in results] == [(5, 6), (13, 14)]


@pytest.mark.parametrize("api", ["module", "compiled"])
@pytest.mark.parametrize(
    ("pattern", "expected_key", "expected_spans"),
    [
        ("ID:{value:d}", "value", [(5, 6), (12, 14)]),
        ("ID:{:d}", 0, [(5, 6), (12, 14)]),
    ],
    ids=["named", "positional"],
)
def test_deferred_findall_evaluation_preserves_unicode_capture_spans(
    api, pattern, expected_key, expected_spans
):
    text = "🚀 ID:1 雪 ID:22"
    if api == "module":
        matches = findall(pattern, text, evaluate_result=False)
    else:
        matches = compile(pattern).findall_iter(text, evaluate_result=False)

    matches = list(matches)
    assert [match.span for match in matches] == [(2, 6), (9, 14)]
    for match in matches:
        first = match.evaluate_result()
        second = match.evaluate_result()
        assert first.spans[expected_key] == second.spans[expected_key]
    assert [
        match.evaluate_result().spans[expected_key] for match in matches
    ] == expected_spans
