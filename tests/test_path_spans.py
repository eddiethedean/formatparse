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


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize("deferred", [False, True])
def test_same_name_in_different_scopes_uses_its_own_capture(api, deferred):
    pattern = "👤 {record:{id:d}|{child:{id:d}}}"
    text = "👤 12|345"
    result = api(pattern, text, evaluate_result=not deferred)
    if api in (fp.findall, fp.findall_iter):
        result = next(iter(result))
    if deferred:
        result = result.evaluate_result()
    record = result["record"]
    assert record["id"] == 12
    assert record["child"]["id"] == 345
    assert record.spans == {"id": (0, 2), "child": (3, 6)}
    assert result.path_spans["record", "id"] == (2, 4)
    assert result.path_spans["record", "child", "id"] == (5, 8)


@pytest.mark.parametrize("deferred", [False, True])
def test_composed_child_reusing_parent_name_keeps_parent_capture(deferred):
    child = fp.composed_type(fp.compile("{u:d}-{n}"))
    result = fp.parse("{n:P}", "2024-01-02", {"P": child}, evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()
    assert result["n"].named == {"u": 2024, "n": "01-02"}
    assert result.path_spans == {
        ("n",): (0, 10),
        ("n", "u"): (0, 4),
        ("n", "n"): (5, 10),
    }


def test_composed_capture_cannot_shadow_normalized_bracket_name():
    child = fp.composed_type(fp.compile("{order_id:d}"))
    result = fp.parse("{order[id]:d}|{item:Child}", "12|345", {"Child": child})
    assert result["order"]["id"] == 12
    assert result.path_spans["order", "id"] == (0, 2)
    assert result.path_spans["item", "order_id"] == (3, 6)


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize("deferred", [False, True])
def test_bracket_sibling_preserves_earlier_child_capture(api, deferred):
    pattern = "{person:{age:d}}|{person[name]};"
    result = api(pattern, "32|Ada;", evaluate_result=not deferred)
    if api in (fp.findall, fp.findall_iter):
        result = next(iter(result))
    if deferred:
        result = result.evaluate_result()
    assert result.path_spans == {
        ("person",): (0, 2),
        ("person", "age"): (0, 2),
        ("person", "name"): (3, 6),
    }


def test_bracket_sibling_preserves_composed_child_below_dictionary():
    child = fp.composed_type(fp.compile("{age:d}"))
    result = fp.parse(
        "{row[person]:Child}|{row[person][name]}", "32|Ada", {"Child": child}
    )
    assert result.path_spans["row", "person", "age"] == (0, 2)
    assert result.path_spans["row", "person", "name"] == (3, 6)


@pytest.mark.parametrize(
    ("pattern", "text", "span"),
    [
        ("x={code:Child}", "x=42", (2, 4)),
        ("{p?}:{n}|{n}|{code:Child}", "a|a|42", (4, 6)),
        ("x={row:{code:Child}}", "x=42", (2, 4)),
    ],
)
def test_same_length_unrelated_override_has_no_child_spans(pattern, text, span):
    child = fp.composed_type(fp.compile("{value:d}"))
    raw = fp.parse(pattern, text, {"Child": child}, evaluate_result=False)
    unrelated = fp.parse("B{tag}", "BY")
    result = raw.evaluate_result(extra_types={"Child": lambda _: unrelated})
    path = ("row", "code") if "row" in pattern else ("code",)
    assert result.path_spans[path] == span
    assert path + ("tag",) not in result.path_spans
    assert raw.evaluate_result().path_spans[path + ("value",)] == span


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize("pattern", ["{a[b]:d}|{[a][b]:d}", "{[a][b]:d}|{a[b]:d}"])
def test_equivalent_bracket_paths_keep_last_capture(pattern, deferred):
    parser = fp.compile(pattern)
    for _ in range(32):
        result = parser.parse("01|1", evaluate_result=not deferred)
        if deferred:
            result = result.evaluate_result()
        assert result.path_spans == {("a", "b"): (3, 4)}
        assert set(result.field_spans) == {"a[b]", "[a][b]"}


def test_mixed_paths_keep_last_capture_for_shared_leaf():
    result = fp.parse("{person:{age:d}|{id:d}}|{person[age]:d}", "32|123|45")
    assert result.path_spans["person", "age"] == (7, 9)
    assert result.path_spans["person", "id"] == (3, 6)


def test_composed_override_supplies_its_own_child_paths():
    child = fp.composed_type(fp.compile("{value:d}"))
    replacement = fp.composed_type(fp.compile("0{digits:d}"))
    raw = fp.parse("x={code:Child}", "x=042", {"Child": child}, evaluate_result=False)
    changed = raw.evaluate_result(extra_types={"Child": replacement})
    assert changed.path_spans == {("code",): (2, 5), ("code", "digits"): (3, 5)}
    assert raw.evaluate_result().path_spans["code", "value"] == (2, 5)


def test_child_name_does_not_change_optional_layout_selection():
    parser = fp.compile("{prefix?}:{id:d}|{child:{id:d}}|{id:d}")
    for text in ("1|234|1", "tag:1|234|1"):
        result = parser.parse(text)
        assert result["id"] == 1
        assert result["child"]["id"] == 234
        assert text[slice(*result.path_spans["child", "id"])] == "234"
        assert result.path_spans[("id",)] == (len(text) - 1, len(text))


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
def test_dynamic_regex_uses_one_snapshot_for_matching_and_capture_indices(api):
    class Code:
        reads = 0
        count_reads = 0

        @property
        def pattern(self):
            self.reads += 1
            return r"(\d+)" if self.reads <= 2 else r"(\d)(\d+)"

        @property
        def regex_group_count(self):
            self.count_reads += 1
            return 1 if self.reads <= 2 else 2

        def __call__(self, text):
            return int(text)

    code = Code()
    # Keep each API's first lookup cold. Subsequent calls cover a warm hit
    # and a change to the number of groups between calls.
    pattern = api.__name__ + ":{code:SnapshotCode}|{name}|{desc};"
    text = api.__name__ + ":12|Ada|last;"
    for call in range(1, 5):
        result = api(pattern, text, extra_types={"SnapshotCode": code})
        if api in (fp.findall, fp.findall_iter):
            result = next(iter(result))
        assert result.named == {"code": 12, "name": "Ada", "desc": "last"}
        assert text[slice(*result.path_spans[("name",)])] == "Ada"
        assert text[slice(*result.path_spans[("desc",)])] == "last"
        assert code.reads == code.count_reads == call


@pytest.mark.parametrize(
    ("pattern", "text", "path"),
    [
        ("雪{data:Code}", "雪042", ("data",)),
        ("{:d}|{:Code}", "7|042", (1,)),
        ("x={row:{data:Code}}", "x=042", ("row", "data")),
        ("{p?}:{x}|{x}|{row[data]:Code}", "a|a|042", ("row", "data")),
    ],
)
def test_plain_converter_replaced_by_composed_parser(pattern, text, path):
    @fp.with_pattern(r"\d+")
    def plain(value):
        return value

    raw = fp.parse(pattern, text, {"Code": plain}, evaluate_result=False)
    child = fp.composed_type(fp.compile("0{number:d}"))
    result = raw.evaluate_result(extra_types={"Code": child})
    assert result.path_spans[path] == (len(text) - 3, len(text))
    assert result.path_spans[path + ("number",)] == (len(text) - 2, len(text))
    assert path + ("number",) not in raw.evaluate_result().path_spans


@pytest.mark.parametrize("deferred", [False, True])
def test_composed_subclass_inherits_child_paths(deferred):
    class Child(fp.ComposedType):
        pass

    converter = Child(fp.compile("0{number:d}"))
    result = fp.parse(
        "雪{code:Child}", "雪042", {"Child": converter}, evaluate_result=not deferred
    )
    if deferred:
        result = result.evaluate_result()
    assert result["code"]["number"] == 42
    assert result.path_spans == {("code",): (1, 4), ("code", "number"): (2, 4)}


def test_composed_subclass_replacing_call_does_not_expose_unrelated_spans():
    class Lookup(fp.ComposedType):
        def __call__(self, text):
            return fp.parse("B{tag}", "BY")

    converter = Lookup(fp.compile("{number:d}"))
    result = fp.parse("雪{code:Child}", "雪42", {"Child": converter})
    assert result.path_spans == {("code",): (1, 3)}


def _first_match(api, pattern, text, **kwargs):
    result = api(pattern, text, **kwargs)
    return next(iter(result)) if api in (fp.findall, fp.findall_iter) else result


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize("kind", ["ml", "blk"])
def test_deferred_composition_uses_unfolded_capture(api, kind):
    pattern = "雪{body:" + kind + "}!"
    text = "雪A\\\n123!"
    raw = _first_match(api, pattern, text, evaluate_result=False)
    child = fp.composed_type(fp.compile("{prefix:ml}{tail:3d}"))
    result = raw.evaluate_result(extra_types={kind: child})
    assert result["body"]["tail"] == 123
    assert result["body"].path_spans[("tail",)] == (3, 6)
    assert text[slice(*result.path_spans["body", "tail"])] == "123"
    eager = _first_match(api, pattern, text, extra_types={kind: child})
    assert result.path_spans == eager.path_spans
    assert raw.evaluate_result()["body"] == "A123"


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
def test_deferred_builtin_keeps_composed_converter(api):
    types = {"d": fp.composed_type(fp.compile("0{n:d}"))}
    raw = _first_match(api, "{x:d}", "042", extra_types=types, evaluate_result=False)
    result = raw.evaluate_result()
    assert result["x"]["n"] == 42
    assert result.path_spans == {("x",): (0, 3), ("x", "n"): (1, 3)}
    assert raw.evaluate_result(extra_types={"d": int}).path_spans == {("x",): (0, 3)}


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize(
    ("pattern", "text"),
    [
        ("雪{day:%m}-{day:%d}", "雪01-01"),
        ("雪{day:%Y}-{day:%m}-{day:%d}", "雪2024-02-29"),
    ],
)
def test_deferred_datetime_spans_all_fragments(api, pattern, text):
    eager = _first_match(api, pattern, text)
    raw = _first_match(api, pattern, text, evaluate_result=False)
    result = raw.evaluate_result()
    assert result["day"] == eager["day"]
    assert result.path_spans == eager.path_spans == {("day",): (1, len(text))}
    assert result.field_spans == result.spans == eager.field_spans


def test_deferred_search_merges_interleaved_dates_independently():
    text = "🕗2024/2023/02/10/29/30"
    pattern = "{a:%Y}/{b:%Y}/{a:%m}/{b:%m}/{a:%d}/{b:%d}"
    raw = fp.search(pattern, text, pos=1, evaluate_result=False)
    result = raw.evaluate_result()
    assert result["a"].isoformat() == "2024-02-29"
    assert result["b"].isoformat() == "2023-10-30"
    assert result.path_spans == {("a",): (1, 19), ("b",): (6, 22)}


def test_invalid_merged_date_fails_only_on_evaluation():
    raw = fp.parse("{day:%Y}-{day:%m}-{day:%d}", "2024-02-30", evaluate_result=False)
    with pytest.raises(ValueError, match="Invalid date format"):
        raw.evaluate_result()


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    ("pattern", "path"), [("{x}", ("x",)), ("{row[x]}", ("row", "x")), ("{}", (0,))]
)
def test_empty_capture_keeps_composed_child_spans(pattern, path, deferred):
    types = {"s": fp.composed_type(fp.compile("{part}"))}
    result = fp.parse(pattern, "", types, evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()
    assert result.path_spans == {path: (0, 0), path + ("part",): (0, 0)}


@pytest.mark.parametrize(
    "api", [fp.parse, fp.search, fp.findall, fp.findall_iter, fp.parse_batch]
)
@pytest.mark.parametrize("key", ["Code", "d"])
def test_deferred_composed_converter_with_narrower_pattern(api, key):
    pattern = "{x:" + key + "}"
    child = fp.with_pattern(r"\d{3}")(fp.composed_type(fp.compile("0{n:d}")))
    text = ["042"] if api is fp.parse_batch else "042"

    def match(converter, deferred):
        result = api(
            pattern, text, extra_types={key: converter}, evaluate_result=not deferred
        )
        if api is fp.parse_batch:
            return result[0]
        return next(iter(result)) if api in (fp.findall, fp.findall_iter) else result

    # A plain converter and a composed parser can share one compiled regex.
    plain = fp.with_pattern(r"\d{3}")(lambda text: text)
    assert match(plain, False)["x"] == "042"
    raw = match(child, True)
    result = raw.evaluate_result()
    assert result["x"]["n"] == 42
    expected = {("x",): (0, 3), ("x", "n"): (1, 3)}
    assert result.path_spans == match(child, False).path_spans == expected
    assert raw.evaluate_result(extra_types={key: int}).path_spans == {("x",): (0, 3)}
    assert raw.evaluate_result().path_spans == result.path_spans


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize(
    "pattern",
    [
        "{row[item]:{n:d}}|{row[item]:{n:d}}",
        "{row[item]:d}|{[row][item]:d}",
    ],
)
def test_deferred_conflicting_bracket_values_reject_match(api, pattern):
    raw = _first_match(api, pattern, "1|2", evaluate_result=False)
    assert raw.evaluate_result() is None
    eager = api(pattern, "1|2")
    if api in (fp.findall, fp.findall_iter):
        assert list(eager) == []
    else:
        assert eager is None


def test_deferred_bracket_comparison_uses_converted_values():
    raw = fp.parse("{a[b]}|{[a][b]}", "ONE|one", evaluate_result=False)
    lower = raw.evaluate_result(extra_types={"s": str.lower})
    assert lower.named == {"a": {"b": "one"}}
    assert lower.path_spans == {("a", "b"): (4, 7)}
    assert raw.evaluate_result() is None


@pytest.mark.parametrize("api", [fp.parse, fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize("deferred", [False, True])
def test_merged_datetime_last_fragment_wins_over_interleaved_alias(api, deferred):
    pattern = "雪{a:%Y}|{[a]:%Y-%m}-{a:%m}"
    text = "雪2024|2024-12-12"
    result = _first_match(api, pattern, text, evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()
    assert result.field_spans == {"a": (1, 16), "[a]": (6, 13)}
    assert result.path_spans == {("a",): (1, 16)}


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    "child", ["{n:d}", "{:d}", "{inner:{n:d}}", "{row[value]:{n:d}}"]
)
def test_repeated_bracketed_children_compare_values_without_offsets(deferred, child):
    field = "{row[item]:" + child + "}"
    result = fp.parse(field + "|" + field, "01|1", evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()
    assert result is not None
    assert result.path_spans["row", "item"] == (3, 4)
    assert set(result.path_spans.values()) == {(3, 4)}
