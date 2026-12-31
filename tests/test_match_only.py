"""Structural matching on compiled parsers (issue #251)."""

from datetime import datetime, timezone

import pytest

import formatparse as fp


@pytest.mark.parametrize("case_sensitive", [False, True])
@pytest.mark.parametrize(
    "pattern, rows",
    [
        ("ID: {id:d}", ["ID: 123", "prefix ID: 123", "id: 5", "ID: 1, ID: 2", ""]),
        ("雪{word:w}!", ["雪猫!", "🙂雪Ö!雪é!", "雪!", ""]),
        ("{name}: {text}", ["A: hello\nworld", "B: ", ": ", ""]),
        ("{id:d}/{note?}", ["1", "2/猫", "2/", "bad"]),
        ("{x}", ["", "🙂", "abc"]),
        ("", ["", "a", "猫🙂"]),
        ("aba", ["aba", "ababa", "ABABA"]),
    ],
)
def test_deferred_parity(pattern, rows, case_sensitive):
    parser = fp.compile(pattern)
    expected = []
    for text in rows:
        full = parser.parse(text, case_sensitive=case_sensitive, evaluate_result=False)
        expected.append(full is not None)
        assert parser.is_match(text, case_sensitive=case_sensitive) is expected[-1]
        hits = list(
            parser.findall_iter(
                text, case_sensitive=case_sensitive, evaluate_result=False
            )
        )
        count = parser.count_matches(text, case_sensitive=case_sensitive)
        assert count == len(hits)
        first = parser.search(
            text, case_sensitive=case_sensitive, evaluate_result=False
        )
        assert (count > 0) == (first is not None)
    mask = parser.match_mask(iter(rows), case_sensitive=case_sensitive)
    assert mask == expected
    assert all(type(item) is bool for item in mask)


def test_defaults_and_empty_batch():
    parser = fp.compile("ID: {id:d}")
    assert parser.is_match("id: 123")
    assert not parser.is_match("prefix ID: 123")
    assert parser.count_matches("ID: 1, id: 2") == 2
    assert parser.match_mask(("ID: 1", "invalid", "id: 2")) == [True, False, True]
    assert parser.match_mask([]) == []


@pytest.mark.parametrize(
    "pattern, valid, invalid",
    [
        ("{x}|{x}", "猫|猫", "猫|犬"),
        ("{x:w}|{x:w}", "Cat|Cat", "Cat|cat"),
        ("{x:d}|{x:d}", "01|1", "1|2"),
        ("{p[id]:d}|{p[id]:d}", "0xA|10", "5|6"),
        ("{x:g}|{x:g}", "1|1.0", "9007199254740993|9007199254740992.0"),
        ("{x:F}|{x:F}", "1.0|1.00", "9007199254740992.0|9007199254740993.0"),
        ("{x:F}|{x:F}", "-0.00|0.0", "nan|-nan"),
        ("{x:F}|{x:F}", "٢.٠|2.0", "1.0|10.0"),
        ("{x:F}|{x:F}", "2.0e+1|20.0", "2.0e-1|20.0"),
        ("{x:f}|{x:f}", "NaN|nan", "-nan|nan"),
        ("{prefix?}:{x:d}|{x:d}", "a:01|1", "a:1|2"),
        ("{child:{x:d}/{x:d}}", "1/1", "1/2"),
    ],
)
def test_repeated_constraints(pattern, valid, invalid):
    # A deferred match can postpone rejection until evaluate_result().
    parser = fp.compile(pattern)
    assert parser.parse(valid, evaluate_result=False).evaluate_result() is not None
    assert parser.parse(invalid) is None
    assert parser.is_match(valid)
    assert not parser.is_match(invalid)
    assert parser.match_mask([invalid, valid]) == [False, True]
    for text in (valid, invalid):
        assert parser.count_matches(text) == len(list(parser.findall_iter(text)))


def test_rejected_repetition_does_not_skip_overlapping_hit():
    parser = fp.compile("{x:d}|{x:d}")
    text = "🙂12|2, 3|4, 05|5"
    matches = parser.findall_iter(text, evaluate_result=False)
    assert sum(m.evaluate_result() is not None for m in matches) == 2
    assert parser.count_matches(text) == 2


def test_custom_patterns_and_overrides_never_call_converters():
    @fp.with_pattern(r"([a-z]+)", regex_group_count=1)
    def word(text):
        pytest.fail("word converter ran")

    @fp.with_pattern(r"[0-9]+")
    def number(text):
        pytest.fail("number converter ran")

    parser = fp.compile("[{x:Token}|{x:Token}]", {"Token": word})
    rows = ["[a|a]", "[a|b]", "[1|1]"]
    assert parser.match_mask(rows) == [True, False, False]
    assert parser.is_match(rows[0])
    assert parser.count_matches(" ".join(rows)) == 1
    override = {"Token": number}
    assert parser.is_match(rows[2], extra_types=override)
    assert parser.match_mask(rows, extra_types=override) == [False, False, True]
    assert parser.count_matches(" ".join(rows), extra_types=override) == 1
    word.pattern = "(猫+)"
    assert parser.match_mask(["[猫|猫]", rows[0]]) == [True, False]


@pytest.mark.parametrize("pattern", ["{d:ti}", "{d:%Y}-{d:%m}-{d:%d}"])
def test_structural_match_can_fail_conversion(pattern):
    parser = fp.compile(pattern)
    bad = "2024-02-31"
    assert parser.is_match(bad)
    assert parser.match_mask([bad, "invalid"]) == [True, False]
    assert parser.count_matches(bad) == 1
    with pytest.raises(ValueError):
        parser.parse(bad)


@pytest.mark.parametrize("pattern", ["a*", "(?=猫)", r"\G", ""])
@pytest.mark.parametrize("text", ["", "aa", "aa🙂猫", "猫猫"])
def test_zero_width_progress(pattern, text):
    @fp.with_pattern(pattern)
    def never(value):
        pytest.fail("converter ran")

    parser = fp.compile("{:Token}", {"Token": never})
    assert parser.count_matches(text) == sum(
        1 for _ in parser.findall_iter(text, evaluate_result=False)
    )


def test_optional_layouts_and_constraints():
    parser = fp.compile("{prefix?}:{x}|{x}")
    assert parser.match_mask(["a:b|a:b", "a:b|c"]) == [True, False]
    assert not fp.compile("{x:>4.4}:{tail?}").is_match("  a :tail")
    with pytest.raises(ValueError, match="conflicts"):
        fp.compile("{person[id]:d}/{person?}").is_match("123/John")
    with pytest.raises(fp.OptionalFieldLimitError):
        fp.compile("{id:d}|{a?}|{b?}|{c?}|{d?}|{e?}|{f?}|{g?}").match_mask(["bad"])


@pytest.mark.parametrize("rows", ["", "abc", b"", b"abc", ["ok", None], 42])
def test_invalid_batch(rows):
    with pytest.raises(TypeError):
        fp.compile("{}").match_mask(rows)


@pytest.mark.parametrize("method", ["is_match", "count_matches", "match_mask"])
@pytest.mark.parametrize("error", ["null byte", "maximum allowed length"])
def test_validation(method, error):
    invalid = "\0" if error == "null byte" else "x" * 10_000_001
    with pytest.raises(ValueError, match=error):
        getattr(fp.compile("{}"), method)(
            ["ok", invalid] if method == "match_mask" else invalid
        )


def test_no_match_wrappers_or_builtin_overrides(monkeypatch):
    import _formatparse

    def forbidden(*args):
        pytest.fail("created a deferred Match or called a converter")

    monkeypatch.setattr(_formatparse, "Match", forbidden)
    parser = fp.compile("{id:d}", {"d": forbidden})
    assert parser.is_match("1")
    assert parser.match_mask(["1", "?", "2"]) == [True, False, True]
    assert parser.count_matches("1,2") == 2


def test_zero_width_with_repeated_captures():
    @fp.with_pattern("a*")
    def never(value):
        pytest.fail("converter ran")

    parser = fp.compile("{x:Token}{x:Token}", {"Token": never})
    assert parser.count_matches("猫🙂") == 3
    assert parser.count_matches("") == 1


@pytest.mark.parametrize(
    "pattern, valid, invalid",
    [
        ("{row[item]:d}|{[row][item]:d}", "01|1", "1|2"),
        ("{[row][item]:d}|{row[item]:d}", "1|01", "2|1"),
        ("{id:d}|{[id]:d}", "1|01", "1|2"),
        ("{r[i]:x}|{[r][i]:d}", "a|10", "10|10"),
        ("{r[i]:d}|{[r][i]:d}|{r[i]:d}", "01|1|1", "1|2|1"),
        ("{child:{r[i]:d}/{[r][i]:d}}", "01/1", "1/2"),
        ("{r[i]:{a[b]:d}}|{[r][i]:{[a][b]:d}}", "01|1", "1|2"),
        ("{r[i]:{a:d}/{b:d}}|{[r][i]:{b:d}/{a:d}}", "01/2|02/1", "1/2|1/2"),
    ],
)
def test_dictionary_aliases_share_repeated_constraints(pattern, valid, invalid):
    parser = fp.compile("ID=" + pattern)
    good, bad = "ID=" + valid, "ID=" + invalid
    assert parser.parse(good) is not None
    assert parser.parse(bad) is None
    assert parser.is_match(good)
    assert not parser.is_match(bad)
    assert parser.match_mask([good, bad]) == [True, False]
    assert parser.count_matches(f"{bad} {good} {bad}") == 1


@pytest.mark.parametrize(
    "child, valid, invalid",
    [
        ("{n:d}", "01|1", "01|2"),
        ("{:d}", "1|01", "1|02"),
        ("{inner:{n:d}}", "01|1", "02|1"),
        ("{row[value]:{n:d}}", "01|1", "01|2"),
        ("{n:d}:{label}", "01:猫|1:猫", "01:猫|1:犬"),
        ("{n:F}", "1.20|1.2", "1.20|1.3"),
    ],
)
def test_repeated_nested_values(child, valid, invalid):
    field = "{r[i]:" + child + "}"
    parser = fp.compile("ID=" + field + "|" + field + "!")
    good, bad = f"ID={valid}!", f"ID={invalid}!"
    assert parser.parse(good, evaluate_result=False).evaluate_result() is not None
    assert parser.parse(bad) is None
    assert parser.is_match(good)
    assert not parser.is_match(bad)
    assert parser.match_mask([bad, good]) == [False, True]
    assert parser.count_matches(f"{good} {bad} {good}") == 2


@pytest.mark.parametrize("name", ["a", "a[b]"])
@pytest.mark.parametrize("case_sensitive", [False, True])
def test_repeated_nested_literals_agree_with_parsing(name, case_sensitive):
    field = "{" + name + ":{x:d}ID{y:d}}"
    parser = fp.compile(field + "|" + field)
    mixed, exact, unequal = "1id2|1ID2", "1ID2|1ID2", "1ID2|1ID3"
    rows = [mixed, exact, unequal]
    expected = [not case_sensitive, True, False]
    options = {"case_sensitive": case_sensitive}
    assert parser.match_mask(rows, **options) == expected
    for row, matches in zip(rows, expected):
        assert parser.is_match(row, **options) is matches
        assert parser.count_matches(row, **options) == int(matches)
        eager = parser.parse(row, **options)
        deferred = parser.parse(row, evaluate_result=False, **options)
        scanned = list(parser.findall_iter(row, **options))
        assert len(scanned) == int(matches)
        if not matches:
            assert eager is None
            if row == mixed:
                assert deferred is None
            elif name == "a":
                with pytest.raises(ValueError, match="Repeated name"):
                    deferred.evaluate_result()
            else:
                assert deferred.evaluate_result() is None
            continue

        (pending,) = parser.findall_iter(row, evaluate_result=False, **options)
        for result in (
            eager,
            deferred.evaluate_result(),
            scanned[0],
            pending.evaluate_result(),
        ):
            child = result["a"] if name == "a" else result["a"]["b"]
            assert child.named == {"x": 1, "y": 2}


@pytest.mark.parametrize(
    "case_sensitive, expected",
    [
        (False, {"x": "one", "y": "twoIDthree"}),
        (True, {"x": "oneidtwo", "y": "three"}),
    ],
)
@pytest.mark.parametrize("evaluate", [False, True])
def test_repeated_nested_ambiguous_delimiter(case_sensitive, expected, evaluate):
    pattern = "{a:{x}ID{y}}|{a:{x}ID{y}}!"
    row = "oneidtwoIDthree|oneidtwoIDthree!"
    parser = fp.compile(pattern)
    assert parser.is_match(row, case_sensitive=case_sensitive)
    assert parser.count_matches(row, case_sensitive=case_sensitive) == 1

    options = {"case_sensitive": case_sensitive, "evaluate_result": evaluate}
    (scanned,) = parser.findall_iter(row, **options)
    (found,) = fp.findall(pattern, row, **options)
    for result in (
        parser.parse(row, **options),
        parser.search(row, **options),
        scanned,
        found,
    ):
        if not evaluate:
            result = result.evaluate_result()
        assert result["a"].named == expected


def test_nested_constraints_inherit_case_sensitivity():
    parser = fp.compile("{x:{a:d}ID{a:d}}")
    rows = ["1id1", "1ID1", "1id2"]
    assert parser.is_match(rows[0])
    assert not parser.is_match(rows[0], case_sensitive=True)
    assert parser.match_mask(rows) == [True, True, False]
    assert parser.match_mask(rows, case_sensitive=True) == [False, True, False]
    assert parser.count_matches(", ".join(rows)) == 2
    assert parser.count_matches(", ".join(rows), case_sensitive=True) == 1


def test_nested_equality_respects_custom_patterns_without_conversion():
    @fp.with_pattern(r"([A-Z]+)", regex_group_count=1)
    def token(text):
        pytest.fail("converter ran")

    field = "{r[i]:{tag:Token}-{n:d}}"
    parser = fp.compile("ID=" + field + "|" + field, {"Token": token})
    rows = ["ID=A-01|A-1", "ID=A-01|a-1", "ID=A-01|A-2"]
    assert parser.match_mask(rows) == [True, False, False]
    assert parser.count_matches(" ".join(rows)) == 1
    assert parser.is_match(rows[0])
    assert not parser.is_match(rows[0], extra_types={"d": token})


@pytest.mark.parametrize(
    "pattern, empty, populated",
    [("{a?}/{[a]:d}", "/1", "z/1"), ("{[a]:d}/{a?}", "1/", "1/z")],
)
def test_optional_alias_omission_and_conflict(pattern, empty, populated):
    parser = fp.compile(pattern)
    assert parser.parse(empty).named == {"a": 1}
    assert parser.is_match(empty)
    assert parser.match_mask([empty, "1"]) == [True, True]
    with pytest.raises(ValueError, match="conflicts"):
        parser.is_match(populated)
    with pytest.raises(ValueError, match="conflicts"):
        parser.match_mask([empty, populated])


@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize(
    "kind, decimal, equal, unequal",
    [
        ("d", "1.00", "1", "2"),
        ("d", "9007199254740993.0", "9007199254740993", "9007199254740992"),
        ("f", "1.50", "1.5", "1.51"),
        (
            "f",
            "0.1000000000000000055511151231257827021181583404541015625",
            "0.1",
            "0.2",
        ),
    ],
)
def test_mixed_decimal_aliases(reverse, kind, decimal, equal, unequal):
    def pair(a, b):
        return f"ID={b}|{a}!" if reverse else f"ID={a}|{b}!"

    parser = fp.compile(pair("{r[i]:F}", "{[r][i]:" + kind + "}"))
    good, bad = pair(decimal, equal), pair(decimal, unequal)
    assert parser.parse(good) is not None
    assert parser.parse(bad) is None
    assert parser.is_match(good)
    assert parser.match_mask([good, bad]) == [True, False]
    assert parser.count_matches(f"{good} {bad}") == 1
    if equal == "0.1":
        assert not parser.is_match(pair("0.1", "0.1"))


@pytest.mark.parametrize(
    "pattern, good, bad",
    [
        ("{a:%Y}-{a:%m}|{[a]:%Y-%m}", "2024-11|2024-11", "2024-11|2024-12"),
        ("{[a]:%Y-%m}|{a:%Y}-{a:%m}", "2024-11|2024-11", "2024-11|2023-11"),
        ("{a:%Y}|{[a]:%Y-%m}-{a:%m}", "2024|2024-11-11", "2024|2024-12-11"),
        ("{a:%m}/{a:%Y}|{[a]:%Y-%m}", "3/2024|2024-03", "3/2024|2024-04"),
    ],
)
def test_merged_datetime_aliases(pattern, good, bad):
    parser = fp.compile(pattern)
    assert parser.parse(good) is not None
    assert parser.parse(bad) is None
    assert parser.is_match(good)
    assert not parser.is_match(bad)
    assert parser.match_mask([good, bad]) == [True, False]
    assert parser.count_matches(f"{good} {bad}") == 1


@pytest.mark.parametrize(
    "pattern, text, expected",
    [
        ("{r[i]:{n:d}:{opt?}}|{[r][i]:{n:d}}", "1:|1", True),
        ("{[r][i]:{n:d}}|{r[i]:{n:d}:{opt?}}", "1|1:", True),
        ("{r[i]:{n:d}:{opt?}}|{[r][i]:{n:d}:{opt}}", "1:|1:", False),
        ("{r[i]:{n:d}:{opt?}}|{[r][i]:{n:d}}", "1:x|1", False),
    ],
)
def test_omitted_nested_alias_fields(pattern, text, expected):
    parser = fp.compile(pattern)
    assert (parser.parse(text) is not None) is expected
    assert parser.is_match(text) is expected
    assert parser.match_mask([text]) == [expected]


def test_merged_datetime_aliases_do_not_validate_calendar_dates():
    parser = fp.compile("{a:%Y}-{a:%m-%d}|{[a]:%Y-%m-%d}")
    assert parser.is_match("2024-02-31|2024-02-31")
    assert not parser.is_match("2024-02-31|2024-02-29")


@pytest.mark.parametrize(
    "child, good, bad",
    [
        ("{[a]:d}/{a?}", "1/|1/", "1/|2/"),
        ("{a?}/{[a]:d}", "/1|/1", "/1|/2"),
    ],
)
def test_nested_optional_alias_preserves_required_value(child, good, bad):
    field = "{r[i]:" + child + "}"
    parser = fp.compile(field + "|" + field)
    assert parser.parse(good) is not None
    assert parser.parse(bad) is None
    assert parser.is_match(good)
    assert not parser.is_match(bad)
    assert parser.match_mask([good, bad]) == [True, False]


def test_nested_optional_alias_matches_required_only_child():
    parser = fp.compile("{r[i]:{[a]:d}/{a?}}|{[r][i]:{a:d}}")
    assert parser.parse("1/|1") is not None
    assert parser.match_mask(["1/|1", "1/|2"]) == [True, False]


@pytest.mark.parametrize(
    "pattern, text, expected",
    [
        ("{a[b][c]:d}/{a[b][d]:d}", "1/2", True),
        ("{a[b][c]:d}/{a[bb]:d}", "1/2", True),
        ("{r:{n:d}}|{r:{n:d}}", "1|1", True),
        ("{r:{n:d}}|{r:{n:d}}", "01|1", True),
        ("{r:{n:d}}|{r:{n:d}}", "01|2", False),
        ("{[r]:{n:d}}|{r:{n:d}}", "01|1", True),
        ("{[r]:{n:d}}|{r:{n:d}}", "01|2", False),
        ("{r:{n:d}}|{[r]:{n:d}}", "01|1", True),
        ("{r:{n:d}}|{[r]:{n:d}}", "01|2", False),
    ],
)
def test_dictionary_and_flat_field_order(pattern, text, expected):
    parser = fp.compile(pattern)
    assert (parser.parse(text) is not None) is expected
    assert parser.is_match(text) is expected
    assert parser.match_mask([text]) == [expected]
    assert (
        parser.count_matches(text)
        == len(list(parser.findall_iter(text)))
        == int(expected)
    )


@pytest.mark.parametrize("kind", ["f", "F", "g"])
def test_nested_nan_uses_child_result_equality(kind):
    field = "{r[i]:{n:" + kind + "}}"
    parser = fp.compile("ID=" + field + "|" + field)
    rows = ["ID=NaN|NaN", "ID=nan|NaN", "ID=-nan|-nan", "ID=inf|inf", "ID=1.0|1.0"]
    expected = [False, False, False, True, True]
    assert [parser.parse(s) is not None for s in rows] == expected
    assert [parser.is_match(s) for s in rows] == expected
    assert parser.match_mask(rows) == expected
    text = " ".join(rows)
    assert parser.count_matches(text) == len(list(parser.findall_iter(text))) == 2


@pytest.mark.parametrize(
    "pattern",
    [
        "{a[b][c]}{a[b]}",
        "{a[b][c]}{a[b]}/{opt?}",
        "{a[b]}{a}",
        "{a}{a[b]}",
        "{a[b]:d}/{a[b][c]:d}/{a[b]:d}",
        "{child:{a[b][c]:d}/{a[b]:d}}",
        "{r[i]:{a:d}/{a[b]:d}}|{[r][i]:{a[b]:d}}",
        "{a:%Y}/{a[b]:d}/{a:%m}",
        "{a[b]:d}/{a:%Y}/{a:%m}",
        "{a?}/{a[b]:d}/{[a]:d}",
    ],
)
def test_conflicting_paths_fail_before_matching(pattern):
    with pytest.raises(ValueError, match="conflicts"):
        fp.compile(pattern)


@pytest.mark.parametrize("pattern", ["{a[b]}{a?}", "{a?}{a[b]}"])
def test_empty_layout_omits_optional_dictionary_parent(pattern):
    parser = fp.compile(pattern)
    assert parser.parse("").named == {"a": {"b": ""}}
    assert parser.is_match("")
    assert parser.match_mask([""]) == [True]


@pytest.mark.parametrize("pattern", ["{a[b]}/{a?}", "{a?}/{a[b]}"])
@pytest.mark.parametrize("text", ["x/y", "no delimiter"])
def test_scans_reject_optional_dictionary_parent_before_matching(pattern, text):
    parser = fp.compile(pattern)
    for scan in (parser.search, parser.findall_iter, parser.count_matches):
        with pytest.raises(ValueError, match="whole-string matching"):
            scan(text)


@pytest.mark.parametrize("scan", [fp.search, fp.findall, fp.findall_iter])
@pytest.mark.parametrize("evaluate_result", [True, False])
def test_optional_dictionary_parent_in_module_scans(scan, evaluate_result):
    with pytest.raises(ValueError, match="whole-string matching"):
        scan("{a?}/{a[b]};", "1/2;3/4;", evaluate_result=evaluate_result)


@pytest.mark.parametrize(
    "pattern, regex, text, expected",
    [
        ("{child:{v:Token}}px", r"\d+(?=px)", "100px", False),
        ("{child:{v:Token}px}", r"\d+(?=px)", "100px", True),
        ("A{child:{v:Token}}", r"\B\d+", "A100", False),
        ("{outer:{child:{v:Token}}}px", r"\d+(?=px)", "100px", False),
    ],
)
def test_nested_assertions_respect_capture_boundaries(pattern, regex, text, expected):
    @fp.with_pattern(regex)
    def token(value):
        pytest.fail("converter ran")

    parser = fp.compile(pattern, {"Token": token})
    assert parser.is_match(text) is expected
    assert parser.match_mask([text]) == [expected]
    assert parser.count_matches(text) == int(expected)


@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize(
    "split, compact, expected",
    [
        ("2024-02-29", "2024229", True),
        ("2024-01-31", "2024131", True),
        ("2024-02-28", "2024229", False),
        ("2024-12-01", "2024121", True),
        ("2024-01-21", "2024121", False),
    ],
)
def test_compact_date_aliases(reverse, split, compact, expected):
    def pair(left, right):
        return f"ID={right}|{left}!" if reverse else f"ID={left}|{right}!"

    parser = fp.compile(pair("{a:%Y}-{a:%m}-{a:%d}", "{[a]:%Y%m%d}"))
    text = pair(split, compact)
    assert (parser.parse(text) is not None) is expected
    assert parser.is_match(text) is expected
    assert parser.match_mask([text]) == [expected]
    assert parser.count_matches(text) == int(expected)


@pytest.mark.parametrize(
    "pattern, text",
    [
        ("{a?}/{a[b]:d}/{x:d}/{[x]:d}", "z/1/2/3"),
        ("{a?}/{a[b]:d}/{[a][b]:d}", "z/1/2"),
        ("{a?}/{a[b]:d}/{c:{i:d}|{i:d}}", "z/1/1|2"),
    ],
)
def test_optional_root_error_precedes_alias_and_child_checks(pattern, text):
    parser = fp.compile(pattern)
    for method in (parser.parse, parser.is_match, lambda s: parser.match_mask([s])):
        with pytest.raises(ValueError, match="conflicts"):
            method(text)


def test_repeated_scalar_mismatch_still_rejects_layout_before_optional_root_error():
    parser = fp.compile("{a?}/{a[b]:d}/{x:d}/{x:d}")
    assert parser.parse("z/1/2/3") is None
    assert not parser.is_match("z/1/2/3")


def test_day_first_compact_date_alias():
    parser = fp.compile("{a:%Y}-{a:%m}-{a:%d}|{[a]:%d%m%Y}")
    text = "2024-02-04|4022024"
    assert parser.parse(text) is not None
    assert parser.is_match(text)


@pytest.mark.parametrize("text", ["2024-02-31|2024231", "2024-99-99|20249999"])
def test_compact_date_aliases_remain_structural(text):
    parser = fp.compile("{a:%Y}-{a:%m}-{a:%d}|{[a]:%Y%m%d}")
    with pytest.raises(ValueError):
        parser.parse(text)
    assert parser.is_match(text)
    assert parser.count_matches(text) == 1


@pytest.mark.parametrize(
    "pattern, text, expected",
    [
        ("{r[i]:{p?}:{x}|{x}}!{[r][i]:{x}}#", "a:b|a:b!a:b#", True),
        ("{r[i]:{p?}:{x}|{x}}!{[r][i]:{p}:{x}}#", "a:b|a:b!a:a:b#", False),
        ("{r[i]:{x}}!{[r][i]:{p?}:{x}|{x}}#", "a:b!a:b|a:b#", True),
        ("{r[i]:{a}:{b}}|{[r][i]:{a}/{b}}!", ":a:b|:a/b!", False),
        ("{x:d}|{[x]:d}|{child:{a?}/{a[b]:d}}", "1|2|z/1", False),
        ("{x:d}|{x:d}|{child:{a?}/{a[b]:d}}", "1|2|z/1", False),
    ],
)
def test_selected_layout_and_assignment_order(pattern, text, expected):
    parser = fp.compile(pattern)
    assert (parser.parse(text) is not None) is expected
    assert parser.is_match(text) is expected
    assert parser.match_mask([text]) == [expected]
    assert (
        parser.count_matches(text)
        == len(list(parser.findall_iter(text)))
        == int(expected)
    )


@pytest.mark.parametrize(
    "pattern, text",
    [
        ("{child:{a?}/{a[b]:d}}|{x:d}|{[x]:d}", "z/1|1|2"),
        ("{x:d}|{[x]:d}|{child:{a?}/{a[b]:d}}", "1|1|z/1"),
    ],
)
def test_reachable_child_conflicts_raise(pattern, text):
    parser = fp.compile(pattern)
    for method in (parser.parse, parser.is_match, parser.count_matches):
        with pytest.raises(ValueError, match="conflicts"):
            method(text)


@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize(
    "split, compact, text, digits, expected",
    [
        ("{t:%H}:{t:%M}", "%H%M", "09:30", "930", True),
        ("{t:%H}:{t:%M}", "%H%M", "09:30", "931", False),
        ("{t:%H}:{t:%M}", "%H%M", "01:23", "123", False),
        ("{t:%H}:{t:%M}:{t:%S}", "%H%M%S", "09:30:10", "93010", True),
        ("{t:%M}:{t:%S}", "%M%S", "07:40", "740", True),
        ("{t:%I}:{t:%M} {t:%p}", "%I%M%p", "09:30 PM", "930PM", True),
    ],
)
def test_compact_time_aliases(reverse, split, compact, text, digits, expected):
    def pair(a, b):
        return f"ID={b}|{a}!" if reverse else f"ID={a}|{b}!"

    parser = fp.compile(pair(split, "{[t]:" + compact + "}"))
    row = pair(text, digits)
    assert (parser.parse(row) is not None) is expected
    assert parser.is_match(row) is expected
    assert parser.match_mask([row]) == [expected]
    assert parser.count_matches(row) == int(expected)


def test_nested_aliases_compare_isolated_child_captures():
    @fp.with_pattern(r"ab(?=px)|a")
    def token(value):
        pytest.fail("converter ran")

    @fp.with_pattern(r"b?")
    def tail(value):
        pytest.fail("converter ran")

    parser = fp.compile(
        "{r[i]:{v:Token}{w:Tail}}px|{[r][i]:{v:Token}{w:Tail}}!",
        {"Token": token, "Tail": tail},
    )
    rows = ["abpx|ab!", "abpx|a!"]
    assert parser.match_mask(rows) == [True, False]
    assert parser.count_matches(" ".join(rows)) == 1


@pytest.mark.parametrize("suffix", ["|o", ""])
def test_optional_layout_rejected_before_child_conflict(suffix):
    parser = fp.compile("{child:{a?}/{a[b]:d}}|{x:d}|{x:d}|{opt?}")
    row = "z/1|1|2" + suffix
    assert parser.parse(row) is None
    assert parser.parse(row, evaluate_result=False) is None
    assert not parser.is_match(row)
    assert parser.match_mask([row]) == [False]
    with pytest.raises(ValueError, match="conflicts"):
        parser.is_match("z/1|1|1" + suffix)


@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize(
    "split, alias, first, second, expected",
    [
        ("{t:%Y}-{t:%j} {t:%H}", "%Y-%j%H", "2024-099 12", "2024-9912", True),
        ("{t:%Y}-{t:%j} {t:%H}", "%Y-%j%H", "2024-099 12", "2024-9913", False),
        ("{t:%Y}-{t:%m}/{t:%b}", "%Y-%b/%m", "2024-01/Feb", "2024-Feb/01", False),
        ("{t:%Y}-{t:%m}/{t:%b}", "%Y-%b/%m", "2024-01/Feb", "2024-Jan/02", True),
        ("{t:%Y}/{t:%y}", "%y/%Y", "2024/25", "25/2024", False),
        ("{t:%Y}/{t:%y}", "%y/%Y", "2024/25", "24/2025", True),
        ("{t:%Y}/{t:%y}", "%Y", "2024/69", "1969", True),
        ("{t:%Y}/{t:%y}", "%Y", "2024/68", "2068", True),
        ("{t:%y}-{t:%m}", "%y-%m", "٢٤-03", "٢٤-03", True),
        ("{t:%y}-{t:%m}", "%Y-%m", "٢٤-03", "2024-03", True),
        ("{t:%y}-{t:%m}", "%Y-%m", "٦٩-03", "١٩٦٩-03", True),
        ("{t:%y}-{t:%m}", "%Y-%m", "٢٤-03", "2025-03", False),
        ("{t:%H}:{t:%M}", "%H:%M", "09:٣", "09:03", True),
        ("{t:%H}:{t:%M}", "%H:%M", "٠:30", "00:30", True),
        ("{t:%H}:{t:%M}", "%H:%M", "09:٣", "09:04", False),
        ("{t:%Y}-{t:%m}-{t:%d}", "%Y-%m-%d", "2024-01-1٢", "2024-01-12", True),
        ("{t:%Y}-{t:%j}", "%Y-%j", "2024-1٢٣", "2024-123", True),
        (
            "{t:%Y} {t:%U} {t:%a} {t:%w}",
            "%Y %U %w %a",
            "2024 01 Mon 2",
            "2024 01 2 Mon",
            False,
        ),
        (
            "{t:%Y} {t:%U} {t:%a} {t:%w}",
            "%Y %U %w %a",
            "2024 01 Mon 2",
            "2024 01 1 Tue",
            True,
        ),
        ("{t:%Y} {t:%U} {t:%a}", "%Y %U %A", "2024 01 Mon", "2024 01 MONDAY", True),
        ("{t:%Y} {t:%U} {t:%a}", "%Y %U %w", "2024 01 Sun", "2024 01 0", True),
        (
            "{t:%Y} {t:%W} {t:%U} {t:%w}",
            "%Y %U %W %w",
            "2024 01 02 2",
            "2024 02 01 2",
            False,
        ),
        ("{t:%Y} {t:%W} {t:%U} {t:%w}", "%Y %U %w", "2024 01 02 2", "2024 02 2", True),
        ("{t:%Y} {t:%U} {t:%W} {t:%w}", "%Y %W %w", "2024 01 02 2", "2024 02 2", True),
        ("{t:%H}/{t:%I %p}", "%I %p/%H", "09/02 PM", "02 PM/09", False),
        ("{t:%H}/{t:%I %p}", "%I %p/%H", "09/02 PM", "09 AM/14", True),
        ("{t:%I}:{t:%M} {t:%p}", "%I%M%p", "09:30 PM", "930pm", True),
        ("{t:%I}:{t:%M} {t:%p}", "%I%M%p", "09:30 AM", "930pm", False),
        ("{t:%I}:{t:%M} {t:%p}", "%H:%M", "12:30 AM", "00:30", True),
        ("{t:%I}:{t:%M} {t:%p}", "%H:%M", "12:30 PM", "12:30", True),
        ("{t:%H}:{t:%M}{t:%z}", "%H:%M%z", "09:30+0000", "09:30Z", True),
        ("{t:%H}:{t:%M}{t:%z}", "%H:%M%z", "09:30-00:00", "09:30Z", True),
        ("{t:%H}:{t:%M}{t:%z}", "%H:%M%z", "09:30+05:30", "09:30+0530", True),
        ("{t:%H}:{t:%M}{t:%z}", "%H:%M%z", "09:30+05:30", "09:30-0530", False),
        ("{t:%H}:{t:%M}{t:%z}", "%H:%M%z", "09:30+05:30:01.50", "09:30+053001.5", True),
    ],
)
def test_split_datetime_component_equality(
    reverse, split, alias, first, second, expected
):
    assert_split_datetime(reverse, split, alias, first, second, expected)


@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize(
    "composite, override, expanded",
    [
        ("%X", "%H", "%H:%M:%S"),
        ("%x", "%Y", "%Y-%m-%d"),
        ("%c", "%H", "%Y-%m-%d %H:%M:%S"),
    ],
)
def test_split_locale_directive_order(reverse, composite, override, expanded):
    stamp = datetime(2024, 1, 2, 1, 2, 3, tzinfo=timezone.utc)
    updated = stamp.replace(year=2025) if override == "%Y" else stamp.replace(hour=4)
    original = stamp.strftime(composite)
    replacement = updated.strftime(override)
    split = f"{{t:{composite}}} {{t:{override}}}"
    first = f"{original} {replacement}"
    assert_split_datetime(
        reverse, split, expanded, first, updated.strftime(expanded), True
    )
    assert_split_datetime(
        reverse,
        split,
        f"{override} {composite}",
        first,
        f"{replacement} {original}",
        False,
    )


def assert_split_datetime(reverse, split, alias, first, second, expected):
    def pair(a, b):
        return f"ID={b}|{a}!" if reverse else f"ID={a}|{b}!"

    parser = fp.compile(pair(split, "{[t]:" + alias + "}"))
    row = pair(first, second)
    assert (parser.parse(row) is not None) is expected
    assert parser.is_match(row) is expected
    assert parser.match_mask([row]) == [expected]
    assert (
        parser.count_matches(row)
        == len(list(parser.findall_iter(row)))
        == int(expected)
    )


@pytest.mark.parametrize("hour", ["00", "13"])
def test_split_invalid_hour_preserves_meridiem(hour):
    parser = fp.compile("{t:%I}:{t:%M} {t:%p}|{[t]:%I:%M %p}")
    same = f"{hour}:30 PM|{hour}:30 pm"
    different = f"{hour}:30 AM|{hour}:30 PM"
    assert parser.is_match(same)
    assert not parser.is_match(different)
    assert parser.match_mask([same, different]) == [True, False]
    assert parser.count_matches(f"{same} {different}") == 1
