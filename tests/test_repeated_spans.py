"""All occurrences use the original field name and Python character offsets."""

import pytest

import formatparse as fp


def test_all_spans_for_equal_typed_values():
    parser = fp.compile("{x:d}|{x:d}|{x:d}")
    text = "042|42|0042"
    match = parser.parse(text, evaluate_result=False)
    for result in (
        parser.parse(text),
        match.evaluate_result(),
        match.evaluate_result(),
    ):
        assert result.named == {"x": 42}
        assert result.field_spans == result.spans == {"x": (0, 3)}
        assert result.path_spans == {("x",): (7, 11)}
        assert result.spans_for("x") == [(0, 3), (4, 6), (7, 11)]
        result.spans_for("x").clear()
        assert [text[a:b] for a, b in result.spans_for("x")] == ["042", "42", "0042"]


@pytest.mark.parametrize(
    ("pattern", "text", "end"), [("{x:d}|{x:d}", "42|42", 2), ("{x}|{x}", "猫|猫", 1)]
)
def test_repeated_field_uses_first_span_after_prefix(pattern, text, end):
    parser = fp.compile(pattern)
    assert parser.parse(text).spans["x"] == (0, end)
    assert parser.search("雪:" + text).spans["x"] == (2, 2 + end)


def test_single_missing_and_empty_captures():
    result = fp.parse("{}:{name}", "a:猫")
    assert result.spans_for("name") == [(2, 3)]
    assert result.spans_for("0") == []
    assert result.spans_for("missing") == []
    assert fp.parse("{x}|{y?}", "x").spans_for("y") == []
    assert fp.parse("{x}", "").spans_for("x") == [(0, 0)]


@pytest.mark.parametrize("evaluate", [True, False])
def test_unicode_search_and_iteration_keep_absolute_offsets(evaluate):
    pattern = "[{x}|{x}]"
    parser = fp.compile(pattern)
    text = "猫🙂[猫|猫] 雪[é|é]"
    expected = [[(3, 4), (5, 6)], [(10, 11), (12, 13)]]

    def spans(item):
        result = item if evaluate else item.evaluate_result()
        occurrences = result.spans_for("x")
        assert result.spans["x"] == result.field_spans["x"] == occurrences[0]
        return occurrences

    assert spans(parser.search(text, evaluate_result=evaluate)) == expected[0]
    assert (
        spans(fp.search(pattern, text, pos=8, evaluate_result=evaluate)) == expected[1]
    )
    for results in (
        fp.findall(pattern, text, evaluate_result=evaluate),
        parser.findall_iter(text, evaluate_result=evaluate),
    ):
        assert [spans(item) for item in results] == expected
    batch = fp.parse_batch("{x}|{x}", ["猫|猫", "é|é"], evaluate_result=evaluate)
    assert [spans(item) for item in batch] == [[(0, 1), (2, 3)]] * 2


def test_original_names_and_individual_date_fragments():
    result = fp.parse("{line[id]:d}|{line[id]:d}", "01|1")
    assert result.spans == result.field_spans == {"line[id]": (0, 2)}
    assert result.spans_for("line[id]") == [(0, 2), (3, 4)]
    result = fp.parse("{date:%Y}-{date:%m}-{date:%d}", "2026-01-02")
    assert result.spans == result.field_spans == {"date": (0, 10)}
    assert result.spans_for("date") == [(0, 4), (5, 7), (8, 10)]


def test_interleaved_names_have_independent_spans():
    result = fp.parse("{a:d}:{b:w}:{a:d}:{b:w}", "01:cat:1:cat")
    assert result.spans == result.field_spans == {"a": (0, 2), "b": (3, 6)}
    assert result.spans_for("a") == [(0, 2), (7, 8)]
    assert result.spans_for("b") == [(3, 6), (9, 12)]


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize("child", ["{v:d}", "{:d}", "{inner:{v:d}}", "{row[k]:{v:d}}"])
def test_repeated_nested_values_ignore_spelling_and_spans(child, deferred):
    field = "{a:" + child + "}"
    parser = fp.compile(field + " / " + field)
    result = parser.parse("042 / 42", evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()
    assert result is not None
    assert result.spans["a"] == (0, 3)
    assert result.spans_for("a") == [(0, 3), (6, 8)]
    assert result.path_spans[("a",)] == (6, 8)
    if deferred:
        with pytest.raises(ValueError, match="Repeated name"):
            parser.parse("42 / 43", evaluate_result=False).evaluate_result()
    else:
        assert parser.parse("42 / 43") is None


@pytest.mark.parametrize("scan", [fp.findall, fp.findall_iter])
def test_repeated_nested_scan_skips_conflicts(scan):
    pattern = "[{a:{v:d}} / {a:{v:d}}]"
    text = "雪[42 / 43] [42 / 42] [007 / 7]"
    assert [r["a"]["v"] for r in scan(pattern, text)] == [42, 7]


def test_repeated_names_still_require_equal_values():
    parser = fp.compile("{x:d}|{x:d}")
    assert parser.parse("01|2") is None
    with pytest.raises(ValueError, match="Repeated name"):
        parser.parse("01|2", evaluate_result=False).evaluate_result()


def test_leading_integers_compare_by_value_before_later_fields():
    parser = fp.compile("{x:d}|{x:d}|{y:w}")
    assert parser.parse("0x2a|42|end").named == {"x": 42, "y": "end"}
    assert parser.parse("-0|+0|end").named == {"x": 0, "y": "end"}
    assert parser.parse("0x2a|43|end") is None
    with pytest.raises(ValueError, match="Repeated name"):
        parser.parse("0x2a|43|end", evaluate_result=False).evaluate_result()


def test_deferred_mixed_fields_keep_offsets_after_iteration():
    parser = fp.compile("{x:w}={:d}/{x:w}")
    matches = list(parser.findall_iter("🙂東京=7/東京 雪=42/雪", evaluate_result=False))
    assert len(matches) == 2
    for index in (1, 0, 1):
        result = matches[index].evaluate_result()
        assert result.named == {"x": ("東京", "雪")[index]}
        assert result.fixed == ((7,), (42,))[index]
        assert result.spans_for("x") == ([(1, 3), (6, 8)], [(9, 10), (14, 15)])[index]
        assert result.spans[0] == ((4, 5), (11, 13))[index]
