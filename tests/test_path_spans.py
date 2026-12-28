"""Capture paths use the input coordinates of the result being inspected."""

import pytest

import formatparse as fp


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    "pattern",
    ["👤 {person:{name}|{age:d}}", "👤 {person[name]}|{person[age]:d}"],
)
def test_person_paths(pattern, deferred):
    text = "👤 Ada|32"
    result = fp.compile(pattern).parse(text, evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()

    expected = {("person", "name"): (2, 5), ("person", "age"): (6, 8)}
    person = result.named["person"]
    if isinstance(person, fp.ParseResult):
        expected[("person",)] = (2, 8)
        assert result.field_spans == {"person": (2, 8)}
        assert person.field_spans == {"name": (0, 3), "age": (4, 6)}
        assert person.path_spans == {("name",): (0, 3), ("age",): (4, 6)}
    else:
        assert result.field_spans == {"person[name]": (2, 5), "person[age]": (6, 8)}
    assert person["age"] == 32
    assert result.path_spans == expected
    assert text[slice(*result.path_spans["person", "age"])] == "32"


@pytest.mark.parametrize("deferred", [False, True])
def test_multilevel_search_uses_original_character_offsets(deferred):
    pattern = "👤 {record:{city}→{person:{name}|{age:d}}};"
    text = "👤 A→B|1; 🧭 👤 雪→e\u0301|0032; end"
    start = text.index("雪")
    result = fp.search(
        pattern,
        text,
        pos=text.index("🧭"),
        endpos=text.index(" end"),
        evaluate_result=not deferred,
    )
    if deferred:
        result = result.evaluate_result()
    assert result.path_spans == {
        ("record",): (start, start + 9),
        ("record", "city"): (start, start + 1),
        ("record", "person"): (start + 2, start + 9),
        ("record", "person", "name"): (start + 2, start + 4),
        ("record", "person", "age"): (start + 5, start + 9),
    }
    assert text[slice(*result.path_spans["record", "person", "age"])] == "0032"
    record = result.named["record"]
    assert record.path_spans["person", "age"] == (5, 9)
    assert record.named["person"].field_spans["age"] == (3, 7)


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize("deferred", [False, True])
def test_bracketed_spans_across_apis(api, deferred):
    pattern = "雪{log.id[0][age.years]:d}"
    result = api(pattern, "雪007", evaluate_result=not deferred)
    if api in (fp.findall, fp.findall_iter):
        result = next(iter(result))
    if deferred:
        result = result.evaluate_result()
    assert result.spans == result.field_spans == {"log.id[0][age.years]": (1, 4)}
    assert result.path_spans == {("log.id", "0", "age.years"): (1, 4)}


def test_nested_bracket_paths_are_capture_metadata():
    calls = []

    @fp.with_pattern(r"\d+")
    def number(value):
        calls.append(value)
        return int(value)

    text = "📋Ada|0032"
    result = fp.parse(
        "📋{row[person]:{full.name}|{attrs[age]:Number}}", text, {"Number": number}
    )
    expected = {
        ("row", "person"): (1, 9),
        ("row", "person", "full.name"): (1, 4),
        ("row", "person", "attrs", "age"): (5, 9),
    }
    assert result.path_spans == expected
    result.path_spans.clear()
    result.named["row"].clear()
    assert result.path_spans == expected
    assert calls == ["0032"]


@pytest.mark.parametrize("api", [fp.findall, fp.findall_iter])
@pytest.mark.parametrize("pattern", ["{:d}", "{:{:d}}"])
def test_scan_positional_paths(api, pattern):
    results = list(api(pattern, "🚀1 雪22"))
    assert len(results) == 2
    for result, span in zip(results, [(1, 2), (4, 6)]):
        assert result.spans == {0: span}
        assert result.field_spans == {}
        expected = {(0,): span}
        if pattern == "{:{:d}}":
            expected[(0, 0)] = span
        assert result.path_spans == expected


@pytest.mark.parametrize("deferred", [False, True])
def test_composed_parser_and_literal_dotted_name_are_distinct(deferred):
    child = fp.composed_type(fp.compile("{age:d}"))
    result = fp.parse(
        "{person.age:d}|{person:Child}",
        "1|002",
        {"Child": child},
        evaluate_result=not deferred,
    )
    if deferred:
        result = result.evaluate_result()
    assert result.path_spans == {
        ("person.age",): (0, 1),
        ("person",): (2, 5),
        ("person", "age"): (2, 5),
    }


def test_empty_omitted_and_repeated_captures():
    assert fp.parse("{a[b]}", "").path_spans == {("a", "b"): (0, 0)}
    assert fp.parse("{a}|{b?}", "x").path_spans == {("a",): (0, 1)}
    assert fp.parse("{x:d}|{x:d}", "01|1").path_spans == {("x",): (3, 4)}
    assert fp.ParseResult([], {"name": "Ada"}).path_spans == {}


def test_deferred_nested_captures_keep_callers_converter():
    @fp.with_pattern(r"\d+")
    def first(value):
        return "first"

    @fp.with_pattern(r"\d+")
    def second(value):
        return "second"

    def match(converter):
        return fp.parse(
            "雪{row:{age:Age}}", "雪032", {"Age": converter}, evaluate_result=False
        )

    a, b = match(first), match(second)
    assert a.evaluate_result()["row"]["age"] == "first"
    result = b.evaluate_result()
    assert result["row"]["age"] == "second"
    assert result.path_spans["row", "age"] == (1, 4)
    override = b.evaluate_result(extra_types={"Age": int})
    assert override["row"]["age"] == 32
    assert override.path_spans == result.path_spans


def test_converter_returning_an_unrelated_result_has_no_child_captures():
    unrelated = fp.parse("{long}", "not the capture")

    @fp.with_pattern(r"\d+")
    def lookup(value):
        return unrelated

    result = fp.parse("{code:Lookup}", "42", {"Lookup": lookup})
    assert result.path_spans == {("code",): (0, 2)}

    child = fp.composed_type(fp.compile("{value:d}"))
    raw = fp.parse("x={code:Child}", "x=42", {"Child": child}, evaluate_result=False)
    result = raw.evaluate_result(extra_types={"Child": lookup})
    assert result.path_spans == {("code",): (2, 4)}
