"""Streaming and parallel whole-record batches (issue #249)."""

import gc
import threading
import weakref

import pytest

import formatparse as fp


@pytest.mark.parametrize("workers,limit", [(1, 1), (3, 64)])
def test_stream_is_lazy_bounded_and_close_stops_reads(workers, limit):
    pulled = []
    consumed = 0

    def rows():
        for i in range(200):
            pulled.append(i)
            if len(pulled) - consumed > limit:
                raise AssertionError("excessive read-ahead")
            yield str(i)

    source = rows()
    results = fp.parse_batch("{:d}", source, stream=True, workers=workers)
    assert iter(results) is results
    assert not pulled
    for i in range(68):
        assert next(results).fixed == (i,)
        consumed += 1
        assert len(pulled) - consumed < limit
    before_close = len(pulled)
    results.close()
    assert list(results) == []
    assert len(pulled) == before_close
    # The caller still owns the input iterator.
    assert next(source) == str(before_close)


@pytest.mark.parametrize("workers", [1, 3])
@pytest.mark.parametrize("stream", [False, True])
@pytest.mark.parametrize("evaluate", [False, True])
@pytest.mark.parametrize("sensitive", [False, True])
def test_batch_modes_match_sequential(workers, stream, evaluate, sensitive):
    pattern = "ID {n:d} 猫 {name}, {city?}"
    rows = ["ID 1 猫 Zoë, 東京", "id 2 猫 Δ", "miss", "ID 3 猫 🚀"] * 33 + [
        "ID 4 猫 end"
    ]
    expected = fp.parse_batch(pattern, rows, case_sensitive=sensitive)
    batch = fp.parse_batch(
        pattern,
        iter(rows),
        case_sensitive=sensitive,
        evaluate_result=evaluate,
        stream=stream,
        workers=workers,
    )
    assert isinstance(batch, list) is (not stream)
    actual = list(batch)
    assert len(actual) == len(expected)
    for result, reference in zip(actual, expected):
        if reference is None:
            assert result is None
            continue
        assert result.span == reference.span
        if not evaluate:
            result = result.evaluate_result()
        assert result.named == reference.named
        assert result.path_spans == reference.path_spans


@pytest.mark.parametrize("workers", [1, 3])
@pytest.mark.parametrize("stream", [False, True])
def test_empty_input_and_pattern_errors(stream, workers):
    assert list(fp.parse_batch("{}", iter(()), stream=stream, workers=workers)) == []
    assert list(
        fp.parse_batch("{broken", ["a", "b"], stream=stream, workers=workers)
    ) == [None, None]
    with pytest.raises(fp.PatternParseMismatch):
        list(
            fp.parse_batch(
                "{broken", [], stream=stream, workers=workers, collect_errors=True
            )
        )
    with pytest.raises(ValueError, match="collect_errors"):
        fp.parse_batch(
            "{}",
            [],
            stream=stream,
            workers=workers,
            collect_errors=True,
            evaluate_result=False,
        )


@pytest.mark.parametrize("stream", [False, True])
def test_parallel_callbacks_and_collected_error_indexes(stream):
    calls = []
    caller = threading.get_ident()

    @fp.with_pattern(r"\d+")
    def code(text):
        calls.append((threading.get_ident(), text))
        if text in ("63", "64", "130"):
            raise LookupError(text)
        return int(text)

    rows = [f"猫 {i}" for i in range(131)]
    rows[1] = "miss"
    results = list(
        fp.parse_batch(
            "猫 {n:Code}",
            iter(rows),
            {"Code": code},
            workers=4,
            stream=stream,
            collect_errors=True,
        )
    )
    assert calls == [(caller, str(i)) for i in range(131) if i != 1]
    assert results[1] is None
    for i in (63, 64, 130):
        error = results[i]
        assert isinstance(error, fp.BatchConversionError)
        assert error.index == i
        assert error.span == (2, len(rows[i]))
        assert error.cause.args == (str(i),)
    assert results[65]["n"] == 65


@pytest.mark.parametrize("stream", [False, True])
def test_parallel_deferred_matches_retain_converters(stream):
    calls = []

    @fp.with_pattern(r".+")
    def city(text):
        calls.append(text)
        return text.upper()

    results = list(
        fp.parse_batch(
            "🌏 {:City}",
            ["🌏 Zürich", "x", "🌏 東京"],
            {"City": city},
            workers=2,
            stream=stream,
            evaluate_result=False,
        )
    )
    assert not calls
    assert results[1] is None
    assert results[2].evaluate_result().fixed == ("東京",)
    assert results[0].evaluate_result().fixed == ("ZÜRICH",)
    assert calls == ["東京", "Zürich"]


@pytest.mark.parametrize("workers", [1, 3])
@pytest.mark.parametrize("stream", [False, True])
def test_first_conversion_error_wins(stream, workers):
    calls = []
    failure = LookupError("first")

    @fp.with_pattern(r"\d+")
    def number(value):
        calls.append(value)
        if value == "2":
            raise failure
        if value == "3":
            raise ArithmeticError("later")
        return int(value)

    with pytest.raises(LookupError) as exc:
        batch = fp.parse_batch(
            "{:N}", ["1", "x", "2", "3"], {"N": number}, stream=stream, workers=workers
        )
        assert stream
        assert next(batch).fixed == (1,)
        assert next(batch) is None
        next(batch)
    assert exc.value is failure
    assert calls == ["1", "2"]
    assert exc.value.formatparse_context.span == (0, 1)


@pytest.mark.parametrize("workers", [1, 3])
@pytest.mark.parametrize("failure", ["source", "null", "type", "conversion"])
def test_stream_raises_after_successful_prefix(workers, failure):
    def rows():
        yield "2020-01-01"
        yield "miss"
        if failure == "source":
            raise OSError("read failed")
        if failure == "conversion":
            yield "2020-02-31"
        yield 4 if failure == "type" else "bad\x00"

    errors = {
        "source": OSError,
        "null": ValueError,
        "type": TypeError,
        "conversion": ValueError,
    }
    batch = fp.parse_batch("{day:ti}", rows(), workers=workers, stream=True)
    assert next(batch)["day"].year == 2020
    assert next(batch) is None
    with pytest.raises(errors[failure]) as exc:
        next(batch)
    if failure == "conversion":
        assert exc.value.formatparse_context.field == "day"
    assert list(batch) == []


def test_stream_compiles_once_for_multiple_chunks():
    class Converter:
        reads = 0
        regex_group_count = 0

        @property
        def pattern(self):
            self.reads += 1
            return r"\d+"

        def __call__(self, text):
            return int(text)

    converter = Converter()
    batch = fp.parse_batch(
        "{:N}", ("4" for _ in range(140)), {"N": converter}, workers=2, stream=True
    )
    assert len(list(batch)) == 140
    assert converter.reads == 1


@pytest.mark.parametrize("stream", [False, True])
def test_invalid_arguments(stream):
    with pytest.raises(TypeError, match="single str"):
        fp.parse_batch("{}", "abc", stream=stream)
    for value in (-1, 0):
        with pytest.raises(ValueError, match="workers"):
            fp.parse_batch("{}", [], stream=stream, workers=value)


@pytest.mark.parametrize("stream", [False, True])
@pytest.mark.parametrize("workers", [True, 1.5, "2"])
def test_invalid_worker_type(stream, workers):
    with pytest.raises(TypeError, match="workers"):
        fp.parse_batch("{}", [], stream=stream, workers=workers)


@pytest.mark.parametrize("collect_errors", [False, True])
@pytest.mark.parametrize("origin", ["source", "converter"])
@pytest.mark.parametrize(
    "error_type",
    [
        KeyboardInterrupt,
        SystemExit,
        GeneratorExit,
        MemoryError,
        RecursionError,
        fp.OptionalFieldLimitError,
    ],
)
def test_parallel_stream_propagates_interrupts_and_limits_immediately(
    error_type, origin, collect_errors
):
    failure = error_type("abort")
    calls = []

    def rows():
        yield "first"
        if origin == "source":
            raise failure
        yield "second"

    @fp.with_pattern(".+")
    def convert(text):
        calls.append(text)
        if origin == "source":
            raise ValueError("would mask the source error")
        if text == "second":
            raise failure
        return text

    stream = fp.parse_batch(
        "{:Item}",
        rows(),
        {"Item": convert},
        stream=True,
        workers=2,
        collect_errors=collect_errors,
    )
    with pytest.raises(error_type) as raised:
        next(stream)
    assert raised.value is failure
    assert calls == ([] if origin == "source" else ["first", "second"])
    assert list(stream) == []


@pytest.mark.parametrize("collect_errors", [False, True])
def test_dynamic_collection_keeps_eager_results(collect_errors: bool) -> None:
    # The boolean isn't a Literal here. Type checkers must still allow .fixed
    # after excluding mismatches and collected conversion errors.
    rows = ["1", "miss"]
    eager = fp.parse_batch("{:d}", rows, collect_errors=collect_errors)
    streamed = fp.parse_batch("{:d}", rows, stream=True, collect_errors=collect_errors)
    for batch in (eager, streamed):
        for result in batch:
            if result is not None and not isinstance(result, fp.BatchConversionError):
                assert result.fixed == (1,)


@pytest.mark.parametrize("workers", [1, 2])
@pytest.mark.parametrize("kind", ["fixed", "named", "nested", "composed", "returned"])
def test_abandoned_stream_releases_converter_owner(workers, kind):
    class Reader:
        @fp.with_pattern(r"\d+")
        def decode(self, text):
            return self

        @fp.with_pattern(r"\d+")
        def parse_child(self, text):
            return fp.parse("{item:Code}", text, {"Code": self.decode})

    def abandon():
        reader = Reader()
        types: fp.ExtraTypes = {"Code": reader.decode}
        pattern = {
            "fixed": "{:Code}",
            "named": "{item:Code}",
            "nested": "{outer:{item:Code}}",
            "composed": "{outer:Child}",
            "returned": "{outer:Child}",
        }[kind]
        if kind == "composed":
            types = {"Child": fp.composed_type(fp.compile("{item:Code}", types))}
        elif kind == "returned":
            types = {"Child": reader.parse_child}
        reader.stream = fp.parse_batch(
            pattern, map(str, range(128)), types, workers=workers, stream=True
        )
        # Exercise both the first result and a buffered result, leaving
        # unconsumed rows that point back to the reader in the parallel case.
        for _ in range(2):
            result = next(reader.stream)
            if kind in ("nested", "composed"):
                assert result.path_spans[("outer", "item")] == (0, 1)
            if kind in ("nested", "composed", "returned"):
                result = result["outer"]
            assert result[0 if kind == "fixed" else "item"] is reader
        return weakref.ref(reader), weakref.ref(reader.stream)

    owner, stream = abandon()
    for _ in range(5):
        gc.collect()
        if owner() is None and stream() is None:
            break
    assert owner() is None
    assert stream() is None


def test_buffered_converter_results_can_be_shared_with_the_caller():
    shared = fp.parse("{n:d} {}", "42 abc")

    @fp.with_pattern(r"\d+")
    def decode(text):
        return shared

    stream = fp.parse_batch(
        "{:Code}", ["1", "2", "3"], {"Code": decode}, workers=2, stream=True
    )
    assert next(stream)[0] is shared
    assert shared.named == {"n": 42}
    assert shared.fixed == ("abc",)
    assert shared[:] == ("abc",)
    assert "n" in shared and 0 in shared
    assert "abc" in repr(shared)
    assert next(stream)[0] is shared
    stream.close()
    assert shared["n"] == 42
    assert shared[0] == "abc"


@pytest.mark.parametrize("stream", [False, True])
def test_runtime_stream_flag_preserves_item_type(stream: bool) -> None:
    rows = ["1", "miss"]
    for result in fp.parse_batch("{:d}", rows, stream=stream):
        if result is not None:
            assert result.fixed == (1,)
    positional = fp.parse_batch("{:d}", rows, None, False, False, stream=stream)
    keyword = fp.parse_batch("{:d}", rows, stream=stream, evaluate_result=False)
    for batch in (positional, keyword):
        for match in batch:
            if match is not None:
                evaluated = match.evaluate_result()
                assert evaluated is not None and evaluated.fixed == (1,)
    for outcome in fp.parse_batch("{:d}", rows, stream=stream, collect_errors=True):
        if outcome is not None and not isinstance(outcome, fp.BatchConversionError):
            assert outcome.fixed == (1,)


@pytest.mark.parametrize("evaluate", [False, True])
@pytest.mark.parametrize("stream", [False, True])
def test_runtime_evaluation_excludes_uncollected_errors(
    evaluate: bool, stream: bool
) -> None:
    rows = ["1", "miss"]
    listed = fp.parse_batch("{:d}", rows, evaluate_result=evaluate)
    streamed = fp.parse_batch("{:d}", rows, evaluate_result=evaluate, stream=True)
    dynamic = fp.parse_batch(
        "{:d}", rows, None, False, evaluate, stream=stream, collect_errors=False
    )
    for batch in (listed, streamed, dynamic):
        for item in batch:
            if item is None:
                continue
            if isinstance(item, fp.ParseResult):
                assert evaluate and item.fixed == (1,)
            else:
                result = item.evaluate_result()
                assert not evaluate and result is not None and result.fixed == (1,)
