"""Capture details on exceptions from eager and deferred conversions (#244)."""

from dataclasses import FrozenInstanceError
from decimal import Decimal, InvalidOperation, localcontext
from typing import get_type_hints

import pytest

import formatparse as fp


@pytest.mark.parametrize("parse", [fp.parse, lambda p, s: fp.compile(p).parse(s)])
def test_invalid_date_keeps_original_error_and_exposes_only_capture_metadata(parse):
    row = "deploy 2024-02-31"
    with pytest.raises(ValueError) as caught:
        parse("{event} {day:ti}", row)
    error = caught.value
    context = error.formatparse_context
    assert context == fp.ConversionContext(("day",), "ti", (7, 17))
    assert context.field == "day"
    assert set(vars(context)) == {"path", "specifier", "span"}
    assert row not in str(error)
    assert row not in repr(context)
    with pytest.raises(FrozenInstanceError):
        context.field = "other"
    assert parse("{event} {day:ti}", "deploy oops") is None


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    "pattern,row,path,specifier,span",
    [
        ("{first:ti} {last:ti}", "2024-01-01 2024-02-31", ("last",), "ti", (11, 21)),
        ("{x:ti} {x:ti}", "2024-01-01 2024-02-31", ("x",), "ti", (11, 21)),
        ("{} {:d} {:d}", "🚀 7 " + "9" * 30, (2,), "d", (4, 34)),
        ("{n:x}", "F" * 30, ("n",), "x", (0, 30)),
        (
            "🚀 {outer:{name:w} {a[b]:ti}}",
            "🚀 é 2024-02-31",
            ("outer", "a", "b"),
            "ti",
            (4, 14),
        ),
        ("{title?}, {day:ti}", "2024-02-31", ("day",), "ti", (0, 10)),
        ("{dt:%Y} {dt:%m-%d}", "2024 02-31", ("dt",), "%Y %m-%d", None),
    ],
)
def test_conversion_offsets(pattern, row, path, specifier, span, deferred):
    with pytest.raises(ValueError) as caught:
        result = fp.parse(pattern, row, evaluate_result=not deferred)
        if deferred:
            result.evaluate_result()
    context = caught.value.formatparse_context
    assert context.path == path
    assert context.field == path[-1]
    assert context.specifier == specifier
    assert context.span == span


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize("repeated", [False, True])
def test_search_uses_original_character_indices(deferred, repeated):
    row = "雪2024-02-31 🔍 café 2024-02-31! 雪"
    pattern = "{day:ti}" + ("! {day:ti}" if repeated else "")
    if repeated:
        row = row.replace("! 雪", "! 2024-01-01 雪")
    with pytest.raises(ValueError) as caught:
        result = fp.search(
            pattern, row, pos=12, endpos=len(row) - 2, evaluate_result=not deferred
        )
        if deferred:
            result.evaluate_result()
    start = row.rindex("2024-02-31")
    assert caught.value.formatparse_context.span == (start, start + 10)


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    "api", ["search", "findall", "findall_iter", "compiled_iter", "batch"]
)
def test_custom_converter_preserves_exception_and_runs_once(api, deferred):
    calls = []
    failure = LookupError("custom failure")
    failure.field = "user data"

    @fp.with_pattern(r"[a-z]+")
    def code(value):
        calls.append(value)
        raise failure

    child = fp.compile("é{:Code}", {"Code": code})
    types = {"Child": fp.composed_type(child)}
    pattern = "🚀{outer:Child}"
    row = "雪🚀éabc"
    parser = fp.compile(pattern, types)
    with pytest.raises(LookupError) as caught:
        if api == "search":
            item = parser.search(row, evaluate_result=not deferred)
        elif api == "batch":
            item = fp.parse_batch(
                pattern, [row[1:]], types, evaluate_result=not deferred
            )[0]
        elif api == "compiled_iter":
            item = next(parser.findall_iter(row, evaluate_result=not deferred))
        else:
            item = next(
                iter(
                    getattr(fp, api)(pattern, row, types, evaluate_result=not deferred)
                )
            )
        if deferred:
            item.evaluate_result()
    assert calls == ["abc"]
    assert caught.value is failure
    assert failure.field == "user data"
    start = 2 if api == "batch" else 3
    assert failure.formatparse_context == fp.ConversionContext(
        ("outer", 0), "Code", (start, start + 3)
    )


def test_unrelated_errors_have_no_context():
    with pytest.raises(ValueError) as caught:
        fp.parse("{day:ti}", "bad\x00")
    assert not hasattr(caught.value, "formatparse_context")
    with pytest.raises(ValueError) as caught:
        fp.compile("{day")
    assert not hasattr(caught.value, "formatparse_context")


def test_context_type_hints_resolve():
    assert "path" in get_type_hints(fp.ConversionContext)


def test_immutable_exception_and_reused_converter_error():
    class ReadOnlyError(Exception):
        def __setattr__(self, name, value):
            if name == "formatparse_context":
                raise AttributeError(name)
            super().__setattr__(name, value)

    failure = ReadOnlyError("bad code")

    @fp.with_pattern(r"\d+")
    def bad(value):
        raise failure

    for field in ("first", "last"):
        with pytest.raises(ReadOnlyError) as caught:
            fp.parse("{" + field + ":Bad}", "123", {"Bad": bad})
        assert caught.value is failure
        assert failure.formatparse_context.field == field


def test_comparison_errors_are_not_conversions():
    class BadComparison:
        def __eq__(self, other):
            raise ValueError("comparison")

    @fp.with_pattern(r"\d+")
    def convert(value):
        return BadComparison()

    with pytest.raises(ValueError, match="comparison") as caught:
        fp.parse("{x:Value} {x:Value}", "1 2", {"Value": convert})
    assert not hasattr(caught.value, "formatparse_context")


def test_stream_after_a_success_reports_the_second_match_in_original_text():
    rows = "猫2024-01-01⏳2024-02-31"
    results = fp.findall_iter("{day:ti}", rows)
    assert next(results)["day"].day == 1
    with pytest.raises(ValueError) as caught:
        next(results)
    assert caught.value.formatparse_context.span == (12, 22)


@pytest.fixture
def bad_decimal(monkeypatch):
    text = "1.2e" + "9" * 20
    with localcontext():
        try:
            Decimal(text)
        except InvalidOperation:
            return text

    # PyPy accepts this large exponent. Make only this token fail
    # at Decimal construction so the native scan and layout paths still run.
    class BoundedDecimal(Decimal):
        def __new__(cls, value):
            if value == text:
                raise InvalidOperation
            return super().__new__(cls, value)

    monkeypatch.setattr("decimal.Decimal", BoundedDecimal)
    return text


@pytest.mark.parametrize("api", ["index", "to_list", "findall_iter", "compiled_iter"])
@pytest.mark.parametrize("field", ["amount", ""])
def test_decimal_scan_failure_uses_saved_character_span(api, field, bad_decimal):
    pattern = "{:d}|{" + field + ":F}"
    prefix = "雪1|1.0🚀2|"
    text = prefix + bad_decimal
    with pytest.raises(InvalidOperation) as caught:
        if api in ("index", "to_list"):
            results = fp.findall(pattern, text)
            assert isinstance(results, fp.Results)
            assert results[0][field or 1] == Decimal("1.0")
            if api == "index":
                results[1]
            else:
                results.to_list()
        elif api == "compiled_iter":
            list(fp.compile(pattern).findall_iter(text))
        else:
            list(fp.findall_iter(pattern, text))
    assert caught.value.formatparse_context == fp.ConversionContext(
        (field or 1,), "F", (len(prefix), len(text))
    )


@pytest.mark.parametrize("prefix", ["雪 ", ""])
@pytest.mark.parametrize("deferred", [False, True])
def test_repeated_decimal_failure_in_optional_layout(prefix, deferred, bad_decimal):
    parser = fp.compile("{label?} {amount:F} {amount:F}")
    text = prefix + "2.3 " + bad_decimal
    if deferred:
        match = parser.parse(text, evaluate_result=False)
        assert match.evaluate_result(extra_types={"F": lambda _: 0})["amount"] == 0
    with pytest.raises(InvalidOperation) as caught:
        if deferred:
            match.evaluate_result()
        else:
            parser.parse(text)
    assert caught.value.formatparse_context == fp.ConversionContext(
        ("amount",), "F", (len(prefix) + 4, len(text))
    )


@pytest.mark.parametrize("composed", [False, True])
def test_batch_collects_optional_decimal_failure_and_continues(composed, bad_decimal):
    pattern = "{label?} {amount:F} {amount:F}"
    prefix = "🚀" if composed else ""
    rows = [prefix + "雪 " + bad_decimal + " 2.3", prefix + "ok 1.1 1.1"]
    types: fp.ExtraTypes = {}
    if composed:
        types = {"Child": fp.composed_type(fp.compile(pattern))}
        pattern = "🚀{row:Child}"
    error, result = fp.parse_batch(pattern, rows, types, collect_errors=True)
    assert isinstance(error, fp.BatchConversionError)
    assert isinstance(error.cause, InvalidOperation)
    assert (error.index, error.specifier) == (0, "F")
    assert error.path == (("row", "amount") if composed else ("amount",))
    start = len(prefix) + 2
    assert error.span == (start, start + len(bad_decimal))
    assert isinstance(result, fp.ParseResult)
    if composed:
        result = result["row"]
    assert result["amount"] == Decimal("1.1")
