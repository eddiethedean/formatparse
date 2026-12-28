"""Tests for parse_batch (issue #14)."""

from typing import get_type_hints

import pytest

import formatparse as fp
from formatparse import parse, parse_batch, with_pattern


def test_parse_batch_empty():
    assert parse_batch("{:d}", []) == []


def test_parse_batch_all_match():
    out = parse_batch("{:d}-{:d}", ["1-2", "3-4"])
    assert len(out) == 2
    assert out[0] is not None and out[0].fixed == (1, 2)
    assert out[1] is not None and out[1].fixed == (3, 4)


def test_parse_batch_mixed_none():
    out = parse_batch("{:d}", ["1", "x", "3"])
    assert out[0] is not None and out[0].fixed[0] == 1
    assert out[1] is None
    assert out[2] is not None and out[2].fixed[0] == 3


def test_parse_batch_tuple_input():
    out = parse_batch("{:d}", ("10", "20"))
    assert [r.fixed[0] if r else None for r in out] == [10, 20]


@pytest.mark.parametrize("container", [list, tuple])
def test_parse_batch_respects_custom_iteration(container):
    class Rows(container):
        def __iter__(self):
            return iter(["1", "bad", "3"])

    out = parse_batch("{:d}", Rows(["0"]))
    assert [r.fixed[0] if r is not None else None for r in out] == [1, None, 3]


def test_parse_batch_snapshots_rows_before_calling_converters():
    rows = ["東京", "Zürich", "☀"]

    @with_pattern(".+")
    def city(text):
        rows.clear()
        return text

    out = parse_batch("{:City}", rows, extra_types={"City": city})
    assert rows == []
    assert [r.fixed[0] for r in out] == ["東京", "Zürich", "☀"]


def _assert_parse_result_equal(a, b):
    assert (a is None) == (b is None)
    if a is None:
        return
    assert a.named == b.named
    assert a.fixed == b.fixed


def test_parse_batch_parity_with_parse():
    pattern = "{name}: {age:d}"
    strings = ["Alice: 30", "nope", "Bob: 25"]
    batch = parse_batch(pattern, strings)
    for s, b in zip(strings, batch):
        _assert_parse_result_equal(b, parse(pattern, s))


def test_parse_batch_extra_types():
    @with_pattern(r"\d+")
    def as_int(text):
        return int(text)

    extra = {"N": as_int}
    strings = ["v: 1", "v: 2", "v: x"]
    batch = parse_batch("v: {:N}", strings, extra_types=extra)
    singles = [parse("v: {:N}", s, extra_types=extra) for s in strings]
    assert len(batch) == len(singles)
    for b, s in zip(batch, singles):
        _assert_parse_result_equal(b, s)


def test_parse_batch_case_sensitive():
    pattern = "Hello, {name}"
    strings = ["Hello, Alice", "hello, Bob"]
    ins = parse_batch(pattern, strings, case_sensitive=True)
    assert ins[0] is not None and ins[0].named["name"] == "Alice"
    assert ins[1] is None

    outs = parse_batch(pattern, strings, case_sensitive=False)
    assert outs[0] is not None and outs[0].named["name"] == "Alice"
    assert outs[1] is not None and outs[1].named["name"] == "Bob"


def test_parse_batch_evaluate_result_false():
    pattern = "hello {}"
    strings = ["hello world", "hello there"]
    batch = parse_batch(pattern, strings, evaluate_result=False)
    singles = [parse(pattern, s, evaluate_result=False) for s in strings]
    assert len(batch) == 2
    for b, s in zip(batch, singles):
        assert b is not None
        assert s is not None
        assert b.evaluate_result().fixed == s.evaluate_result().fixed


def test_parse_batch_null_byte_in_string_raises():
    with pytest.raises(ValueError, match="null byte"):
        parse_batch("{:d}", ["1", "bad\x00"])


def test_parse_batch_smoke_many():
    n = 500
    strings = [str(i) for i in range(n)]
    out = parse_batch("{:d}", strings)
    assert len(out) == n
    for i, r in enumerate(out):
        assert r is not None and r.fixed[0] == i


@pytest.mark.parametrize(
    "rows",
    [
        [],
        ["2024-01-01", "oops", "2024-02-31", "2024-01-03"],
        ["2024-02-31", "2024-13-01", "2024-02-31", "2024-01-03", "2024-01-03"],
    ],
)
def test_collect_errors_matches_compiled_loop(rows):
    parser = fp.compile("{day:ti}")
    outcomes = parse_batch("{day:ti}", rows, collect_errors=True)
    assert len(outcomes) == len(rows)
    for index, (row, outcome) in enumerate(zip(rows, outcomes)):
        try:
            expected = parser.parse(row)
        except ValueError as exc:
            assert isinstance(outcome, fp.BatchConversionError)
            assert outcome.index == index
            assert type(outcome.cause) is type(exc)
            assert outcome.cause.args == exc.args
            assert outcome.field == "day"
            assert outcome.specifier == "ti"
            assert outcome.span == (0, 10)
        else:
            _assert_parse_result_equal(outcome, expected)


def test_collect_errors_does_not_retry_or_skip_converters():
    calls = []
    failure = LookupError("invalid code")

    @with_pattern(r"\d+")
    def code(value):
        calls.append(value)
        if value == "0":
            raise failure
        return int(value)

    pattern = "{prefix?}/{first:Code}/{second:Code}"
    converters = {"Code": code}
    rows = ["x/1/0", "no match", "0/2", "x/1/0", "3/4"]
    with pytest.raises(LookupError) as raised:
        parse_batch(pattern, rows, converters)
    assert raised.value is failure
    assert calls == ["1", "0"]

    calls.clear()
    results = parse_batch(pattern, rows, converters, collect_errors=True)
    assert calls == ["1", "0", "0", "1", "0", "3", "4"]
    assert [i for i, item in enumerate(results) if item is None] == [1]
    for index, field in [(0, "second"), (2, "first"), (3, "second")]:
        error = results[index]
        assert isinstance(error, fp.BatchConversionError)
        assert (error.index, error.field, error.specifier) == (index, field, "Code")
        assert error.cause is failure
    assert results[4].named == {"first": 3, "second": 4}


@pytest.mark.parametrize(
    "pattern, row, path, specifier, span",
    [
        ("{} {:d} {:d}", "🚀 1 " + "9" * 30, (2,), "d", (4, 34)),
        (
            "🚀 {outer:{name} {day:ti}}",
            "🚀 é 2024-02-31",
            ("outer", "day"),
            "ti",
            (4, 14),
        ),
        ("{a[b]:ti}", "2024-02-31", ("a", "b"), "ti", (0, 10)),
        ("{[day]:ti}", "2024-02-31", ("day",), "ti", (0, 10)),
        ("{dt:%Y} {dt:%m-%d}", "2024 02-31", ("dt",), "%Y %m-%d", None),
    ],
)
def test_collect_errors_capture_context(pattern, row, path, specifier, span):
    (error,) = parse_batch(pattern, [row], collect_errors=True)
    assert isinstance(error, fp.BatchConversionError)
    assert error.path == path
    assert error.field == path[-1]
    assert error.specifier == specifier
    assert error.span == span


def test_collect_errors_batch_failures():
    with pytest.raises(fp.PatternParseMismatch):
        parse_batch("{unclosed", [], collect_errors=True)
    with pytest.raises(ValueError, match="null byte"):
        parse_batch("{day:ti}", ["2024-02-31", "bad\x00"], collect_errors=True)
    with pytest.raises(ValueError, match="evaluate_result"):
        parse_batch("{}", ["x"], evaluate_result=False, collect_errors=True)
    pattern = "|".join(["{id:d}"] + [f"{{v{i}?}}" for i in range(7)])
    with pytest.raises(fp.OptionalFieldLimitError):
        parse_batch(pattern, ["1|a"], collect_errors=True)


@pytest.mark.parametrize("exc", [KeyboardInterrupt, MemoryError, RecursionError])
def test_collect_errors_propagates_interrupts_and_resource_errors(exc):
    @with_pattern(".")
    def fail(value):
        raise exc

    with pytest.raises(exc):
        parse_batch("{:Fail}", ["x"], {"Fail": fail}, collect_errors=True)


@pytest.mark.parametrize("composed", [False, True])
def test_collect_errors_propagates_comparison_failures(composed):
    class Broken:
        def __eq__(self, other):
            raise ValueError("comparison failed")

    @with_pattern(".")
    def convert(value):
        return Broken()

    pattern = "{x:V}/{x:V}"
    types: fp.ExtraTypes = {"V": convert}
    if composed:
        child = fp.compile(pattern, types)
        pattern = "{outer:Child}"
        types = {"Child": fp.composed_type(child)}
    with pytest.raises(ValueError, match="comparison failed"):
        parse_batch(pattern, ["x/y"], types, collect_errors=True)


def test_collect_errors_composed_child_context():
    child = fp.composed_type(fp.compile("{name:w} {day:ti}"))
    rows = ["🚀 foo 2024-02-31", "oops", "🚀 foo 2024-01-01"]
    error, miss, result = parse_batch(
        "🚀 {outer:Child}", rows, {"Child": child}, collect_errors=True
    )
    assert isinstance(error, fp.BatchConversionError)
    assert isinstance(error.cause, ValueError)
    assert (error.index, error.field, error.specifier) == (0, "day", "ti")
    assert error.path == ("outer", "day")
    assert error.span == (6, 16)
    assert miss is None
    assert result.path_spans[error.path] == error.span
    assert result["outer"]["day"].day == 1


def test_collect_errors_composed_uses_child_converters_once():
    calls = []
    cause = LookupError("bad code")

    @with_pattern(r"\d+")
    def code(value):
        calls.append(value)
        if value == "0":
            raise cause
        return int(value)

    child = fp.composed_type(fp.compile("猫{:Code}", {"Code": code}))
    wrapper = fp.composed_type(fp.compile("é{item[code]:Child}", {"Child": child}))
    error, result = parse_batch(
        "🚀{outer:Wrapper}",
        ["🚀é猫0", "🚀é猫1"],
        {"Wrapper": wrapper},
        collect_errors=True,
    )
    assert calls == ["0", "1"]
    assert isinstance(error, fp.BatchConversionError)
    assert error.cause is cause
    assert error.path == ("outer", "item", "code", 0)
    assert (error.field, error.specifier, error.span) == (0, "Code", (3, 4))
    assert result["outer"]["item"]["code"][0] == 1


def test_collect_errors_composed_cycle_is_a_batch_failure():
    converter = fp.composed_type(fp.compile("{x:w}"))
    converter._parser = fp.compile("{x:Child}", {"Child": converter})
    try:
        with pytest.raises(RecursionError):
            parse_batch(
                "{outer:Child}", ["foo"], {"Child": converter}, collect_errors=True
            )
    finally:
        converter._parser = fp.compile("{x:w}")


def test_collect_errors_composed_override_stays_a_custom_converter():
    class Override(fp.ComposedType):
        def __call__(self, text):
            raise LookupError("custom failure")

    converter = Override(fp.compile("{day:ti}"))
    (error,) = parse_batch(
        "{outer:Child}", ["2024-02-31"], {"Child": converter}, collect_errors=True
    )
    assert isinstance(error, fp.BatchConversionError)
    assert isinstance(error.cause, LookupError)
    assert error.path == ("outer",)


def test_collect_errors_composed_mismatch_keeps_converter_exception():
    types: fp.ExtraTypes = {"Child": fp.composed_type(fp.compile("{x}/{x}"))}
    with pytest.raises(ValueError) as raised:
        parse_batch("{outer:Child}", ["a/b"], types)
    (error,) = parse_batch("{outer:Child}", ["a/b"], types, collect_errors=True)
    assert isinstance(error, fp.BatchConversionError)
    assert error.path == ("outer",)
    assert isinstance(error.cause, ValueError)
    assert error.cause.args == raised.value.args


@pytest.mark.parametrize("pattern", ["{[]:ti}", "{outer:{[]:ti}}", "{date[]:ti}"])
def test_collect_errors_rejects_empty_keys_at_compile_time(pattern):
    with pytest.raises(ValueError, match="bracket"):
        parse_batch(pattern, ["2024-02-31"], collect_errors=True)


def test_batch_conversion_error_requires_a_field():
    with pytest.raises(ValueError, match="non-empty capture path"):
        fp.BatchConversionError(0, ValueError(), (), "ti", None)


def test_batch_type_hints_resolve_on_supported_python_versions():
    assert "return" in get_type_hints(parse_batch)
    assert "path" in get_type_hints(fp.BatchConversionError)
    assert "return" in get_type_hints(fp.BatchConversionError.field.fget)
