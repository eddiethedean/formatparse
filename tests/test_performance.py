"""Performance benchmark tests for formatparse

These tests use pytest-benchmark to measure performance and detect regressions.
Run with: pytest tests/test_performance.py --benchmark-only
Run without benchmarks: pytest tests/test_performance.py --benchmark-skip
"""

import copy
import pickle
from itertools import count

import pytest

from formatparse import (
    BatchConversionError,
    BidirectionalPattern,
    compile,
    compile_many,
    findall,
    parse,
    parse_batch,
    search,
    with_pattern,
)


def _event_formats(size, prefix="EVT"):
    return {f"event{i}": f"{prefix}{i:02d} {{value:d}}" for i in range(size)}


def _compile_loop(patterns, extra_types=None):
    return [(name, compile(pattern, extra_types)) for name, pattern in patterns.items()]


@pytest.mark.benchmark
@pytest.mark.parametrize("size", [1, 4, 16, 64])
@pytest.mark.parametrize("builder", [compile_many, _compile_loop])
def test_compile_many_construction(benchmark, size, builder):
    # Give both builders fresh cache keys, outside the timed section.
    prefix = "M" if builder is compile_many else "L"
    prefixes = count()

    def setup():
        patterns = _event_formats(size, f"{prefix}-{size}-{next(prefixes)}-")
        return (patterns,), {}

    benchmark.pedantic(builder, setup=setup, rounds=10)


def _benchmark_dispatch(benchmark, patterns, row, strategy, extra_types=None):
    if strategy == "many":
        parser = compile_many(patterns, extra_types)
        result = benchmark(parser.parse, row)
        return (result.pattern_name if result is not None else None), result

    parsers = _compile_loop(patterns, extra_types)

    def loop(text):
        for key, parser in parsers:
            match = parser.parse(text)
            if match is not None:
                return key, match
        return None, None

    return benchmark(loop, row)


@pytest.mark.benchmark
@pytest.mark.parametrize("size", [1, 4, 16, 64])
@pytest.mark.parametrize("workload", ["first", "last", "miss"])
@pytest.mark.parametrize("strategy", ["many", "loop"])
def test_compile_many_parse(benchmark, size, workload, strategy):
    patterns = _event_formats(size)
    index = {"first": 0, "last": size - 1, "miss": 99}[workload]
    row = f"EVT{index:02d} 42"
    name, result = _benchmark_dispatch(benchmark, patterns, row, strategy)
    if workload == "miss":
        assert name is result is None
    else:
        assert name == f"event{index}"
        assert result.named == {"value": 42}


@pytest.mark.benchmark
@pytest.mark.parametrize("strategy", ["many", "loop"])
@pytest.mark.parametrize("converter_count", [1, 8])
@pytest.mark.parametrize("workload", ["miss", "last"])
def test_compile_many_converters(benchmark, strategy, converter_count, workload):
    @with_pattern("[0-9]+")
    def number(text):
        return int(text)

    types = {f"Num{i}": number for i in range(converter_count)}
    patterns = {
        f"event{i}": f"EVT{i:02d} {{value:Num{i % converter_count}}}" for i in range(64)
    }
    row = "EVT99 42" if workload == "miss" else "EVT63 42"
    name, result = _benchmark_dispatch(benchmark, patterns, row, strategy, types)
    if workload == "miss":
        assert name is result is None
    else:
        assert name == "event63"
        assert result["value"] == 42


@pytest.mark.benchmark
@pytest.mark.parametrize("strategy", ["many", "loop"])
def test_compile_many_long_first_hit(benchmark, strategy):
    patterns = {"log": "LOG {msg}"}
    patterns.update({f"end{i}": f"{{msg}} END{i}" for i in range(63)})
    message = "x" * 100_000
    name, result = _benchmark_dispatch(benchmark, patterns, "LOG " + message, strategy)
    assert name == "log"
    assert result["msg"] == message


@pytest.mark.benchmark
@pytest.mark.parametrize("collect_errors", [False, True])
def test_parse_batch_success(benchmark, collect_errors):
    rows = [str(i) for i in range(1000)]
    results = benchmark(parse_batch, "{id:d}", rows, collect_errors=collect_errors)
    assert results[-1]["id"] == 999


@pytest.mark.benchmark
@pytest.mark.parametrize("size", [1, 8, 64, 1024])
def test_parse_batch_all_misses(benchmark, size):
    rows = tuple(f"bad-{i} | Rome" for i in range(size))
    results = benchmark(parse_batch, "{id:d} | {city}", rows)
    assert results == [None] * size


@pytest.mark.benchmark
def test_parse_batch_mixed(benchmark):
    rows = ["2024-01-01", "oops", "2024-02-31", "2024-01-03"] * 250
    results = benchmark(parse_batch, "{day:ti}", rows, collect_errors=True)
    assert isinstance(results[-2], BatchConversionError)
    assert results[-2].index == 998
    assert results[-1]["day"].day == 3


@pytest.mark.benchmark
def test_parse_simple_named_fields(benchmark):
    """Benchmark: Simple parsing with named fields"""
    pattern = "{name}: {age:d}"
    text = "Alice: 30"
    result = benchmark(parse, pattern, text)
    assert result is not None
    assert result.named["name"] == "Alice"
    assert result.named["age"] == 30


@pytest.mark.benchmark
def test_parse_multiple_named_fields(benchmark):
    """Benchmark: Parsing with multiple named fields"""
    pattern = "{name} is {age:d} years old and lives in {city}"
    text = "Alice is 30 years old and lives in NYC"
    result = benchmark(parse, pattern, text)
    assert result is not None
    assert len(result.named) == 3


@pytest.mark.benchmark
def test_parse_positional_fields(benchmark):
    """Benchmark: Parsing with positional fields"""
    pattern = "{}, {}"
    text = "Hello, World"
    result = benchmark(parse, pattern, text)
    assert result is not None
    assert len(result.fixed) == 2


@pytest.mark.benchmark
def test_parse_complex_pattern(benchmark):
    """Benchmark: Complex pattern with multiple types"""
    pattern = "Value: {value:f}, Count: {count:d}, Name: {name}"
    text = "Value: 3.14159, Count: 42, Name: Test"
    result = benchmark(parse, pattern, text)
    assert result is not None
    assert result.named["value"] == 3.14159
    assert result.named["count"] == 42


@pytest.mark.benchmark
def test_parse_no_match(benchmark):
    """Benchmark: Parsing when pattern doesn't match (should fail fast)"""
    pattern = "{name}: {age:d}"
    text = "This doesn't match at all"
    result = benchmark(parse, pattern, text)
    assert result is None


@pytest.mark.benchmark
@pytest.mark.parametrize(
    "pattern,digit,tail",
    [
        ("{x:F}|{x:F}", "1", ".0|2.0"),
        ("{x:F}{x:F}", "1", ".02.0"),
        ("{x:.0F}{x:.0F}", "0", "12"),
        ("{x:g}{x:g}", "0", "12"),
        ("a{x:w}{x:w}", "a", "b"),
        ("{x:1=8d}|{x:1=8d}", "1", "2|3"),
        ("{x:d}|{x:d}", "0", "1|2"),
        ("{x:d}{x:d}", "0", "12"),
        ("{x:w}{x:w}", "a", "b"),
        ("{x:d}|{x:d}", "0", "1|0x2"),
        ("{x:8d}|{x:8d}", "0", "1|2"),
        ("{x:>8F}|{x:>8F}", "0", "1.0|2.0"),
        ("{x:w}|{x:w}", "a", "|b"),
    ],
)
def test_search_rejected_pair(benchmark, pattern, digit, tail):
    """A rejected capture should not be reparsed once per character."""
    parser = compile(pattern)
    text = digit * 4000 + tail
    assert benchmark(parser.search, text) is None


@pytest.mark.benchmark
def test_deferred_match_creation(benchmark):
    parser = compile("{x:f} {n:d}")
    match = benchmark(parser.parse, "3.14 42", evaluate_result=False)
    result = match.evaluate_result()
    assert result.named == {"x": 3.14, "n": 42}
    assert result.spans == {"x": (0, 4), "n": (5, 7)}


@pytest.mark.benchmark
def test_deferred_case_insensitive_padding(benchmark):
    parser = compile("{x:X>8F}|{x:X>8F}")
    text = "x" * 4000 + "1.0|2.0"

    def scan():
        return next(parser.findall_iter(text, evaluate_result=False)).evaluate_result()

    assert benchmark(scan) is None


@pytest.mark.benchmark
def test_search_operation(benchmark):
    """Benchmark: Search operation"""
    pattern = "age: {age:d}"
    text = "Name: Alice, age: 30, City: NYC"
    result = benchmark(search, pattern, text)
    assert result is not None
    assert result.named["age"] == 30


@pytest.mark.benchmark
def test_findall_operation(benchmark):
    """Benchmark: Findall operation with multiple matches"""
    pattern = "ID:{id:d}"
    text = " ".join([f"ID:{i}" for i in range(100)])
    results = benchmark(findall, pattern, text)
    assert len(results) == 100


@pytest.mark.benchmark
def test_reject_leading_null_byte(benchmark):
    """Measure early rejection without including construction of the large pattern."""
    pattern = "\0" + "x" * 1_000_000

    def reject():
        try:
            compile(pattern)
        except ValueError as exc:
            return str(exc)
        pytest.fail("Accepted a null byte in the pattern")

    assert "contains null byte" in benchmark(reject)


@pytest.mark.benchmark
def test_compile_pattern(benchmark):
    """Benchmark: Pattern compilation"""
    pattern = "{name}: {age:d}"
    parser = benchmark(compile, pattern)
    assert parser is not None
    assert parser.pattern == pattern


@pytest.mark.benchmark
@pytest.mark.parametrize("operation", ["unpickle", "copy"])
def test_restore_cached_parser(benchmark, operation):
    """Measure restoration with the compiled pattern already in the cache."""
    parser = compile("{id:d} | {city}")
    if operation == "unpickle":
        restored = benchmark(pickle.loads, pickle.dumps(parser))
    else:
        restored = benchmark(copy.copy, parser)
    assert restored is not parser
    assert restored.parse("42 | Rome").named == {"id": 42, "city": "Rome"}


@pytest.mark.benchmark
def test_compiled_parser_parse(benchmark):
    """Benchmark: Parsing with pre-compiled pattern"""
    pattern = "{name}: {age:d}"
    parser = compile(pattern)
    text = "Alice: 30"

    def run_parse():
        return parser.parse(text)

    result = benchmark(run_parse)
    assert result is not None
    assert result.named["name"] == "Alice"


@pytest.mark.benchmark
def test_bidirectional_pattern_parse(benchmark):
    """Benchmark: BidirectionalPattern parsing"""
    pattern = "{name}: {value:d}"
    formatter = BidirectionalPattern(pattern)
    text = "Test: 42"
    result = benchmark(formatter.parse, text)
    assert result is not None
    assert result.named["value"] == 42


@pytest.mark.benchmark
def test_bidirectional_pattern_format(benchmark):
    """Benchmark: BidirectionalPattern formatting"""
    pattern = "{name}: {value:d}"
    formatter = BidirectionalPattern(pattern)
    values = {"name": "Test", "value": 42}
    formatted = benchmark(formatter.format, values)
    assert "Test" in formatted
    assert "42" in formatted


@pytest.mark.benchmark
def test_long_string_parsing(benchmark):
    """Benchmark: Parsing with long input string"""
    pattern = "Start: {data} End"
    long_text = "Start: " + "x" * 10000 + " End"
    result = benchmark(parse, pattern, long_text)
    assert result is not None
    assert len(result.named["data"]) == 10000


@pytest.mark.benchmark
def test_many_fields_pattern(benchmark):
    """Benchmark: Pattern with many fields"""
    num_fields = 20
    pattern = " ".join([f"{{field{i}:d}}" for i in range(num_fields)])
    text = " ".join([str(i) for i in range(num_fields)])
    result = benchmark(parse, pattern, text)
    assert result is not None
    assert len(result.named) == num_fields


@pytest.mark.benchmark
def test_integer_type_conversion(benchmark):
    """Benchmark: Integer type conversion"""
    pattern = "{value:d}"
    text = "12345"
    result = benchmark(parse, pattern, text)
    assert result is not None
    assert result.named["value"] == 12345
    assert isinstance(result.named["value"], int)


@pytest.mark.benchmark
def test_float_type_conversion(benchmark):
    """Benchmark: Float type conversion"""
    pattern = "{value:f}"
    text = "3.14159"
    result = benchmark(parse, pattern, text)
    assert result is not None
    assert result.named["value"] == 3.14159
    assert isinstance(result.named["value"], float)


@pytest.mark.benchmark
@pytest.mark.parametrize("reuse_parser", [True, False], ids=["reuse", "compile-each"])
@pytest.mark.parametrize(
    "text, expected",
    [
        pytest.param("bad-42 | Rome", None, id="early-miss"),
        pytest.param("42 | Rome", {"id": 42, "city": "Rome"}, id="match"),
    ],
)
def test_compiled_leading_integer(benchmark, text, expected, reuse_parser):
    """Measure hits and misses with a reused parser and repeated cache hits (#230)."""
    pattern = "{id:d} | {city}"
    parser = compile(pattern)
    if reuse_parser:
        result = benchmark(parser.parse, text)
    else:
        result = benchmark(lambda: compile(pattern).parse(text))
    if expected is None:
        assert result is None
    else:
        assert result.named == expected


@pytest.mark.benchmark
@pytest.mark.parametrize("length", [32, 96, 128, 256, 1024, 4096])
def test_compiled_trailing_text(benchmark, length):
    """Measure the cost of matching and returning a trailing message (#229)."""
    parser = compile("{name} | {message}")
    message = ("some text " * (1 + length // 10))[: length - 1] + "x"
    text = f"User0 | {message}"
    result = benchmark(parser.parse, text)
    assert result.named == {"name": "User0", "message": message}


@pytest.mark.benchmark
@pytest.mark.parametrize("length", [64, 1024, 4096])
@pytest.mark.parametrize(
    "pattern, suffix, value",
    [
        pytest.param("{message} END", " END", None, id="literal"),
        pytest.param("{message} {id:d}", " 42", 42, id="integer"),
    ],
)
def test_compiled_leading_text(benchmark, length, pattern, suffix, value):
    """Measure a long leading message independently of trailing text (#301)."""
    parser = compile(pattern)
    message = "x" * length
    text = message + suffix
    expected = {"message": message}
    spans = {"message": (0, length)}
    if value is not None:
        expected["id"] = value
        spans["id"] = (length + 1, len(text))
    result = parser.parse(text)
    assert result.named == expected
    assert result.spans == spans
    benchmark(parser.parse, text)


@pytest.mark.benchmark
@pytest.mark.parametrize("pattern", ["{message} END", "{message} {id:d}"])
def test_compiled_leading_text_miss(benchmark, pattern):
    parser = compile(pattern)
    text = "x" * 4096 + " invalid"
    assert parser.parse(text) is None
    benchmark(parser.parse, text)


@pytest.mark.benchmark
@pytest.mark.parametrize(
    "pattern, text, expected",
    [
        pytest.param("{n:HexNumber}", "ff", {"n": 255}, id="hit"),
        pytest.param(
            "{x:HexNumber}:{y:HexNumber}", "a:f", {"x": 10, "y": 15}, id="pair"
        ),
        pytest.param("{n:HexNumber}", "bad-42 | Rome", None, id="miss"),
    ],
)
def test_compiled_custom_converter(benchmark, pattern, text, expected):
    """Measure metadata lookup separately from compilation (#235)."""

    def hex_number(value):
        return int(value, 16)

    hex_number.pattern = "[0-9a-f]+"
    parser = compile(pattern, extra_types={"HexNumber": hex_number})
    result = benchmark(parser.parse, text)
    if expected is None:
        assert result is None
    else:
        assert result.named == expected


@pytest.mark.benchmark
@pytest.mark.parametrize("initial_pattern", [None, "[0-9]+"], ids=["added", "changed"])
def test_compiled_custom_converter_miss_after_mutation(benchmark, initial_pattern):
    """Measure repeated misses after the first lookup of a new pattern."""

    def hex_number(value):
        return int(value, 16)

    if initial_pattern is not None:
        hex_number.pattern = initial_pattern
    parser = compile("{n:HexNumber}", extra_types={"HexNumber": hex_number})
    hex_number.pattern = "[0-9a-f]+"
    assert parser.parse("-1") is None
    assert parser.parse("ff").named == {"n": 255}
    assert benchmark(parser.parse, "bad-42 | Rome") is None


@pytest.mark.benchmark
@pytest.mark.parametrize("repeat", [True, False], ids=["same-object", "distinct"])
@pytest.mark.parametrize(
    "start, fill, length",
    [
        pytest.param("oops=a", "a", 16384, id="prefix"),
        pytest.param("code=!", "a", 16384, id="field"),
        pytest.param("code=Ū", "K", 1024, id="unicode"),
    ],
)
def test_compiled_long_early_miss(benchmark, repeat, start, fill, length):
    """Separate repeated validation from scanning independent rows (#285)."""

    @with_pattern("[!]+")
    def token(text):
        return text

    parse_row = compile("code={v:Token}:end", {"Token": token}).parse
    assert parse_row("code=ab:end") is None
    token.pattern = rf"[a-z]{{1,{length}}}"
    assert parse_row("code=ab:end").spans == {"v": (5, 7)}
    rows = tuple(start + fill * (length - 1) + ":end" for _ in range(64))
    if repeat:
        rows = (rows[0],) * len(rows)
    assert all(parse_row(row) is None for row in rows)

    def reject_rows():
        for row in rows:
            parse_row(row)

    benchmark(reject_rows)


@pytest.mark.benchmark
@pytest.mark.parametrize("fill", ["é", "漢"], ids=["latin1", "wide"])
def test_compiled_long_non_ascii_miss(benchmark, fill):
    """Reject rows that have no stored UTF-8 yet (#285)."""
    parse_row = compile("code={value:d}").parse

    def fresh_rows():
        return (["xyz" + fill * 4096 + f"{i:04d}" for i in range(64)],), {}

    def reject_rows(rows):
        for row in rows:
            assert parse_row(row) is None

    benchmark.pedantic(reject_rows, setup=fresh_rows, rounds=50)


@pytest.mark.benchmark
@pytest.mark.parametrize("size", [1024, 16_384, 65_536])
def test_compiled_long_early_miss_stream(benchmark, size):
    """Include allocation so Python can reuse a previous row's address (#285)."""
    parse_row = compile("code={value:d}").parse
    prefix = "x" * (size - 4)
    endings = tuple(f"{i:04d}" for i in range(64))
    assert all(parse_row(prefix + end) is None for end in endings)

    def reject_stream():
        for end in endings:
            # Keep no reference to the complete row between calls.
            parse_row(prefix + end)

    benchmark(reject_stream)


@pytest.mark.benchmark
@pytest.mark.parametrize(
    "length, field, value, wrong_suffix",
    [
        pytest.param(64, "T", "1", True, id="custom-wrong-suffix"),
        pytest.param(512, "T", "1", False, id="custom-hit"),
        pytest.param(512, "d", "1", False, id="integer-hit"),
        pytest.param(512, "d", "!", False, id="integer-wrong-value"),
    ],
)
def test_compiled_long_literals(benchmark, length, field, value, wrong_suffix):
    """Measure hits and late failures after a matching ASCII prefix (#291)."""

    def token(text):
        return text

    token.pattern = "[0-9]+"
    prefix, suffix = "a" * length, "b" * length
    types = {"T": token} if field == "T" else None
    parser = compile(prefix + "{v:" + field + "}" + suffix, extra_types=types)
    # Warm the field regex before pytest-benchmark calibrates the loop.
    assert parser.parse(prefix + "1" + suffix).spans == {"v": (length, length + 1)}
    row = prefix + value + ("!" + suffix[1:] if wrong_suffix else suffix)
    result = benchmark(parser.parse, row)
    if wrong_suffix or value == "!":
        assert result is None
    else:
        assert result.named == {"v": 1 if field == "d" else "1"}
        assert result.spans == {"v": (length, length + 1)}


@pytest.mark.benchmark
@pytest.mark.parametrize("value", ["x", "α"], ids=["ascii", "unicode"])
@pytest.mark.parametrize("from_end", [2, 33], ids=["near-end", "outside-precheck"])
def test_compiled_long_literal_suffix_miss(benchmark, value, from_end):
    """A Unicode field should not force a full regex scan for an ASCII typo."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    prefix, suffix = "a" * 512, "b" * 512
    parser = compile(prefix + "{v:Word}" + suffix, {"Word": word})
    assert parser.parse(prefix + value + suffix).spans == {"v": (512, 513)}
    wrong = suffix[:-from_end] + "!" + suffix[1 - from_end :]
    assert benchmark(parser.parse, prefix + value + wrong) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("side", ["prefix", "suffix"])
@pytest.mark.parametrize("distance", [2, 33], ids=["near-end", "outside-precheck"])
def test_compiled_long_literal_folded_miss(benchmark, side, distance):
    """Reject an ASCII typo between the outside edge and a Unicode fold."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    prefix = "a" * 512
    suffix = "b" * 512
    if side == "prefix":
        prefix = "a" * distance + "k" + "a" * (511 - distance)
    else:
        suffix = "b" * (511 - distance) + "s" + "b" * distance
    parser = compile(prefix + "{v:Word}" + suffix, {"Word": word})
    row = prefix.replace("k", "K") + "x" + suffix.replace("s", "ſ")
    assert parser.parse(row).spans == {"v": (512, 513)}
    index = distance - 1 if side == "prefix" else len(row) - distance
    wrong = row[:index] + "!" + row[index + 1 :]
    assert benchmark(parser.parse, wrong) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("length", [512, 2048, 8192])
@pytest.mark.parametrize("field", ["d", "Word"])
@pytest.mark.parametrize("value", ["!", "1!"], ids=["first-byte", "second-byte"])
def test_compiled_long_literal_invalid_start_before_fold(
    benchmark, length, field, value
):
    """Reject an early field miss before scanning a long folded suffix."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    tail = "b" * (length - 1)
    types = {"Word": word} if field == "Word" else None
    parser = compile("id={v:" + field + "}s" + tail, extra_types=types)
    assert parser.parse("id=1ſ" + tail).spans == {"v": (3, 4)}
    assert benchmark(parser.parse, "id=" + value + "ſ" + tail) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("length", [2048, 8192])
@pytest.mark.parametrize("field", ["d", "Word"])
@pytest.mark.parametrize(
    "start", ["K!y=1", "Key=!", "Key=1!"], ids=["prefix", "first-byte", "second-byte"]
)
def test_compiled_long_literal_folded_prefix_miss(benchmark, length, field, start):
    """Reject a prefix or field typo after a fold before scanning the suffix."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    suffix = "s" + "b" * (length - 1)
    types = {"Word": word} if field == "Word" else None
    parser = compile("key={v:" + field + "}" + suffix, extra_types=types)
    assert parser.parse("Key=1" + suffix.upper()).spans == {"v": (4, 5)}
    assert benchmark(parser.parse, start + suffix.upper()) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("position", [33, 65, 257])
def test_compiled_long_literal_folded_prefix_short_suffix(benchmark, position):
    """Reject typos beyond the precheck in a prefix shifted by a fold."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    prefix = "k" + "a" * 8191
    parser = compile(prefix + "{v:Word}!", {"Word": word})
    row = "K" + prefix[1 : position - 1] + "!" + prefix[position:] + "1!"
    assert benchmark(parser.parse, row) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("field", ["d", "Word"])
@pytest.mark.parametrize("length", [32, 33])
@pytest.mark.parametrize("miss", ["prefix", "field"])
def test_compiled_long_literal_prefix_boundary(benchmark, field, length, miss):
    """Keep both early exits when the prefix extends beyond the precheck."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    prefix = "key=" + "a" * (length - 4)
    tail = "b" * 8191
    types = {"Word": word} if field == "Word" else None
    parser = compile(prefix + "{v:" + field + "}s" + tail, extra_types=types)
    if miss == "prefix":
        row = "K!" + prefix[2:] + "1S" + tail.upper()
    else:
        row = prefix + "1!ſ" + tail
    assert benchmark(parser.parse, row) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("field", ["d", "Word"])
@pytest.mark.parametrize("distance", [32, 33])
def test_compiled_long_literal_suffix_miss_after_fold(benchmark, field, distance):
    """Reject suffix typos even when the prefix needs Unicode matching."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    suffix = "s" + "b" * 8191
    types = {"Word": word} if field == "Word" else None
    parser = compile("key={v:" + field + "}" + suffix, extra_types=types)
    assert parser.parse("Key=1" + suffix).spans == {"v": (4, 5)}
    wrong = suffix[:-distance] + "!" + suffix[1 - distance :]
    assert benchmark(parser.parse, "Key=1" + wrong) is None


@pytest.mark.benchmark
def test_compile_long_literal_word(benchmark):
    """Use a fresh cache key each round to measure parser construction alone."""

    @with_pattern(r"\w+")
    def word(text):
        return text

    keys = count()

    def setup():
        prefix = f"{next(keys):064d}"
        return (prefix + "{v:Word}" + "b" * 64, {"Word": word}), {}

    benchmark.pedantic(compile, setup=setup, rounds=30)


def _compiled_hex_parser(decorated, changed, prefix, suffix, pattern):
    def hex_number(value):
        return int(value, 16)

    initial = "[0-9]+" if changed else pattern
    if decorated:
        with_pattern(initial)(hex_number)
    else:
        hex_number.pattern = initial
    parser = compile(
        prefix + "{n:HexNumber}" + suffix, extra_types={"HexNumber": hex_number}
    )
    hit = prefix + "ff" + suffix
    if changed:
        assert parser.parse(hit) is None
        hex_number.pattern = pattern
    assert parser.parse(hit).named == {"n": 255}
    assert parser.parse(prefix + "zz" + suffix) is None
    return parser


@pytest.mark.benchmark
@pytest.mark.parametrize("decorated", [False, True], ids=["plain", "decorated"])
@pytest.mark.parametrize("changed", [False, True], ids=["original", "changed"])
@pytest.mark.parametrize(
    "prefix, suffix, miss",
    [
        pytest.param("code=", "", "bad-42 | Rome", id="wrong-prefix"),
        pytest.param("code=", "", "code=bad-42 | Rome", id="wrong-value"),
        pytest.param(
            "service:invoice:status=",
            "",
            "service:invoice:status=bad-42 | Rome",
            id="long-prefix-wrong-value",
        ),
        pytest.param(
            "code=", ":end", "code=bad-42 | Rome:end", id="suffix-wrong-value"
        ),
    ],
)
def test_compiled_custom_converter_prefix_miss(
    benchmark, decorated, changed, prefix, suffix, miss
):
    """Measure wrong literals separately from values rejected by the live regex."""
    parser = _compiled_hex_parser(decorated, changed, prefix, suffix, "[0-9a-f]+")
    assert benchmark(parser.parse, miss) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("decorated", [False, True], ids=["plain", "decorated"])
@pytest.mark.parametrize("changed", [False, True], ids=["original", "changed"])
@pytest.mark.parametrize(
    "prefix, suffix, pattern, value",
    [
        pytest.param("code=", ":end", "[0-9a-f]{2,4}", "ab" * 16 + "42", id="overlong"),
        pytest.param("", "", "[0-9a-f]{2,4}", "deadbeef" * 4, id="bare-overlong"),
        pytest.param("code=", "", "[0-9a-f]+", "é", id="non-ascii"),
        pytest.param("", "", "[0-9a-f]+", "ＦＦ", id="bare-non-ascii"),
        pytest.param("", "", "[0-9a-f]+", "a" * 16 + "!" + "a" * 16, id="bare-middle"),
        pytest.param("", "", "[0-9a-f]+", "a" * 31 + "!a", id="bare-penultimate"),
        pytest.param("", "", "[0-9a-f]+", "a" * 32 + "!", id="bare-late"),
    ],
)
def test_compiled_custom_converter_class_miss(
    benchmark, decorated, changed, prefix, suffix, pattern, value
):
    """Measure length, non-ASCII and late failures in a hex field."""
    parser = _compiled_hex_parser(decorated, changed, prefix, suffix, pattern)
    miss = prefix + value + suffix
    assert benchmark(parser.parse, miss) is None


@pytest.mark.benchmark
def test_compiled_custom_converter_long_hex_hit(benchmark):
    """Track the cost of checking a long standalone field on a successful match."""
    parser = _compiled_hex_parser(True, True, "", "", "[0-9a-f]+")
    value = "a" * 32
    assert benchmark(parser.parse, value).named == {"n": int(value, 16)}


@pytest.mark.benchmark
@pytest.mark.parametrize("decorated", [False, True], ids=["plain", "decorated"])
@pytest.mark.parametrize("changed", [False, True], ids=["original", "changed"])
@pytest.mark.parametrize(
    "pattern, suffix, hit, miss",
    [
        pytest.param(r"\d{2,4}", ":end", "١٢٣٤", "١٢٣٤٥", id="overlong-digits"),
        pytest.param(r"\d{2,4}", ":end", "1٢3٤", "1٢3٤5", id="mixed-digits"),
        pytest.param("[a-z]+", "", "Kſ", "é", id="folded-letters"),
        pytest.param("[a-z]+", "", "ſ", "ł", id="shared-two-byte"),
        pytest.param("[a-z]+", "", "K", "€", id="shared-three-byte"),
        pytest.param("[a-z]+", ":end", "KKa", "KKé", id="after-two-letters"),
        pytest.param("[a-z]+", ":end", "ſſaa", "ſſ!a", id="after-two-interior"),
        pytest.param(r"\d+", ":end", "١١٢", "١١é", id="after-two-digits"),
        pytest.param(r"\d{1,4}", ":end", "١١٢", "١١é", id="after-two-bounded"),
        pytest.param("[a-z]+", ":end", "ſſſ", "ſſł", id="after-two-shared-letter"),
        pytest.param("[a-z]+", ":end", "KKK", "KK€", id="after-two-shared-symbol"),
        pytest.param("[a-z]+", ":end", "ſſK", "ſſŪ", id="after-two-mixed-bytes"),
        pytest.param("[a-z]+", ":end", "KKſ", "KKℿ", id="after-two-mixed-symbol"),
        pytest.param("[a-z]+", ":end", "ſſſſK", "ſſſſŪ", id="after-four-letters"),
        pytest.param("[a-z]+", ":end", "KKKKſ", "KKKKℿ", id="after-four-symbols"),
        pytest.param("[a-z]+", ":end", "ſKſKab", "ſKſKŪb", id="after-four-interior"),
        pytest.param("[a-z]+", ":end", "K" * 9, "K" * 8 + "ℿ", id="after-eight"),
        pytest.param(
            r"\w{1,8}", ":end", "α雪" * 4, "α雪" * 4 + "α", id="overlong-word-8"
        ),
        pytest.param(
            r"\w{1,32}", ":end", "α雪" * 16, "α雪" * 16 + "α", id="overlong-word-32"
        ),
        pytest.param(
            r"\d{1,32}", ":end", "٢३" * 16, "٢३" * 16 + "२", id="overlong-digits-32"
        ),
        pytest.param("[a-z]{1,64}", ":end", "K" * 64, "K" * 65, id="overlong-fold-64"),
        pytest.param(
            "[a-z]{1,256}", ":end", "K" * 256, "K" * 257, id="overlong-fold-256"
        ),
        pytest.param(r"\w+", ":end", "α雪" * 4, "α雪" * 4 + "!a", id="after-8-word"),
        pytest.param(r"\w+", ":end", "α雪" * 6, "α雪" * 6 + "!a", id="after-12-word"),
        pytest.param(r"\w+", ":end", "α雪" * 16, "α雪" * 16 + "!a", id="after-32-word"),
        pytest.param(r"\w+", ":end", "α雪" * 32, "α雪" * 32 + "!a", id="after-64-word"),
        pytest.param(r"\d+", ":end", "٢३" * 16, "٢३" * 16 + "x1", id="after-32-digits"),
        pytest.param(r"\w+", ":end", "é" * 32, "é" * 32 + "×", id="after-32-shared"),
        pytest.param(
            r"\w+", ":end", "α雪" * 18, "α雪" * 16 + "×α雪α雪", id="after-32-interior"
        ),
        pytest.param(
            "[a-z]+", ":end", "a" * 64 + "K", "a" * 64 + "Ūb", id="after-64-ascii"
        ),
        pytest.param("[a-z]+", ":end", "K" * 64, "K" * 64 + "ℿ", id="after-64-fold"),
        pytest.param("[a-z]{1,64}", ":end", "ab", "!" + "a" * 64, id="invalid-first"),
        pytest.param(
            "[a-z]{1,64}", ":end", "K", "!" + "K" * 63, id="invalid-first-wide"
        ),
    ],
)
def test_compiled_custom_converter_unicode_miss(
    benchmark, decorated, changed, pattern, suffix, hit, miss
):
    """Reject an impossible value even when the class admits some Unicode."""
    _benchmark_token_miss(
        benchmark, decorated, changed, pattern, "code=", suffix, hit, miss
    )


@pytest.mark.benchmark
@pytest.mark.parametrize("decorated", [False, True], ids=["plain", "decorated"])
@pytest.mark.parametrize("changed", [False, True], ids=["original", "changed"])
@pytest.mark.parametrize(
    "limit, invalid, fill",
    [
        pytest.param(31, "a!", "K", id="below-sample"),
        pytest.param(32, "ł", "a", id="shared-lead"),
        pytest.param(32, "K!", "K", id="wide-prefix"),
        pytest.param(32, "a!", "K", id="ascii-prefix"),
        pytest.param(32, "Ū", "K", id="mixed-bytes"),
        pytest.param(33, "Ū", "K", id="above-sample"),
        pytest.param(128, "K!", "K", id="long-wide-prefix"),
        pytest.param(256, "Ū", "K", id="long-mixed-bytes"),
    ],
)
def test_compiled_custom_converter_unicode_bound_miss(
    benchmark, decorated, changed, limit, invalid, fill
):
    """The field has the allowed character count but an invalid character."""
    pattern = rf"[a-z]{{1,{limit}}}"
    miss = invalid + fill * (limit - len(invalid))
    _benchmark_token_miss(
        benchmark, decorated, changed, pattern, "code=", ":end", fill * limit, miss
    )


@pytest.mark.benchmark
@pytest.mark.parametrize("decorated", [False, True], ids=["plain", "decorated"])
@pytest.mark.parametrize("changed", [False, True], ids=["original", "changed"])
@pytest.mark.parametrize(
    "character_class, char", [("[a-z]", "a"), (r"\d", "1")], ids=["letters", "digits"]
)
@pytest.mark.parametrize(
    "limit, prefix, suffix",
    [(33, "", ""), (64, "", ""), (64, "code=", ":end")],
    ids=["bare-33", "bare-64", "literals-64"],
)
def test_compiled_custom_converter_ascii_bound_miss(
    benchmark, decorated, changed, character_class, char, limit, prefix, suffix
):
    """All characters are valid and only the repetition bound can reject the row."""
    pattern = rf"{character_class}{{1,{limit}}}"
    hit = char * limit
    _benchmark_token_miss(
        benchmark, decorated, changed, pattern, prefix, suffix, hit, hit + char
    )


def _benchmark_token_miss(
    benchmark, decorated, changed, pattern, prefix, suffix, hit, miss
):

    def token(value):
        return value

    initial = "[!]+" if changed else pattern
    if decorated:
        with_pattern(initial)(token)
    else:
        token.pattern = initial
    parser = compile(prefix + "{v:Token}" + suffix, extra_types={"Token": token})
    valid = prefix + hit + suffix
    if changed:
        assert parser.parse(valid) is None
        token.pattern = pattern
    result = parser.parse(valid)
    assert result.named == {"v": hit}
    assert result.spans == {"v": (len(prefix), len(prefix) + len(hit))}
    assert benchmark(parser.parse, prefix + miss + suffix) is None


def _benchmark_middle_miss(benchmark, pattern, half):
    _benchmark_token_miss(
        benchmark, True, True, pattern, "code=", ":end", half * 2, half + "!" + half
    )


@pytest.mark.benchmark
@pytest.mark.parametrize(
    "half",
    [
        pytest.param("𐐀" * 8, id="repeated"),
        pytest.param("𐐀𐐁" * 4, id="same-range"),
        pytest.param("𐐀𐌰" * 4, id="deseret-gothic"),
        pytest.param("𐐀𐌀" * 4, id="deseret-old-italic"),
        pytest.param("𐐀𝟙" * 4, id="deseret-digit"),
        pytest.param("𐐀𐌰𝟙𠀀" * 2, id="four-ranges"),
        pytest.param("𠀀𰀀" * 4, id="planes-2-and-3"),
        pytest.param("α雪" * 4, id="greek-han"),
    ],
)
def test_compiled_custom_converter_short_word_miss(benchmark, half):
    """Compare repeated and alternating ranges with a miss inside the sample."""
    _benchmark_middle_miss(benchmark, r"\w+", half)


@pytest.mark.benchmark
@pytest.mark.parametrize(
    "pattern, half",
    [
        pytest.param(r"\w+", "雪" + "a" * 30, id="word-start"),
        pytest.param(r"\w+", "a" * 15 + "雪" + "a" * 15, id="word-middle"),
        pytest.param(r"\w+", "a" * 29 + "雪", id="word-end"),
        pytest.param(r"\d+", "１" + "1" * 30, id="digits-start"),
        pytest.param(r"\d+", "1" * 29 + "１", id="digits-end"),
    ],
)
def test_compiled_custom_converter_mostly_ascii_miss(benchmark, pattern, half):
    """A single wide character in each half sends ASCII runs through Unicode checks."""
    _benchmark_middle_miss(benchmark, pattern, half)


@pytest.mark.benchmark
@pytest.mark.parametrize("count", [252, 253, 255, 512])
def test_compiled_custom_converter_fragmented_class_miss(benchmark, count):
    """Adding distant singletons must keep Greek and Han lookups fast."""
    extra = "".join(chr(0x20000 + i * 256) for i in range(count))
    _benchmark_middle_miss(benchmark, f"[α雪{extra}]+", "α雪" * 4)


@pytest.mark.benchmark
@pytest.mark.parametrize(
    "pattern, value, suffix",
    [
        pytest.param(r"\w+", "é" * 32, "", id="word"),
        pytest.param(r"\d+", "١٢" * 16, "", id="digits"),
        pytest.param(r"\w+", "α雪" * 16, ":end", id="mixed-word"),
        pytest.param(r"\d+", "٢३" * 16, ":end", id="mixed-digits"),
        pytest.param(r"\w+", "𐐀" * 32, ":end", id="supplementary-word"),
        pytest.param(r"\d+", "𝟙" * 32, ":end", id="supplementary-digits"),
    ],
)
def test_compiled_custom_converter_unicode_hit(benchmark, pattern, value, suffix):
    """Measure the extra work on valid long Unicode fields."""

    @with_pattern("[!]+")
    def token(text):
        return text

    parser = compile("code={v:Token}" + suffix, {"Token": token})
    row = "code=" + value + suffix
    assert parser.parse(row) is None
    token.pattern = pattern
    assert parser.parse(row).spans == {"v": (5, 37)}
    assert benchmark(parser.parse, row).named == {"v": value}


@pytest.mark.benchmark
@pytest.mark.parametrize("decorated", [False, True], ids=["plain", "decorated"])
@pytest.mark.parametrize(
    "pattern, hit, miss",
    [
        pytest.param("{n:HexNumber}", "ff", "", id="empty"),
        pytest.param("code={n:HexNumber}", "code=ff", "bad-42 | Rome", id="prefix"),
        pytest.param("{n:HexNumber}:end", "ff:end", "bad-42", id="suffix"),
    ],
)
def test_compiled_custom_converter_miss_after_deletion(
    benchmark, decorated, pattern, hit, miss
):
    """Measure repeated misses with the default custom field regex."""

    def hex_number(value):
        return int(value, 16)

    if decorated:
        with_pattern("[0-9]+")(hex_number)
    else:
        hex_number.pattern = "[0-9]+"
    parser = compile(pattern, extra_types={"HexNumber": hex_number})
    assert parser.parse(hit) is None
    del hex_number.pattern
    assert parser.parse(hit).named == {"n": 255}
    assert benchmark(parser.parse, miss) is None


@pytest.mark.benchmark
@pytest.mark.parametrize("hits", [1, 9], ids=["miss-heavy", "hit-heavy"])
@pytest.mark.parametrize(
    "method", ["is_match", "match_mask", "deferred_parse", "deferred_batch"]
)
def test_match_only_rows(benchmark, hits, method):
    """Compare full-string filters on the same 1,000 rows."""
    pattern = "ID: {id:d}"
    parser = compile(pattern)
    expected = [i % 10 < hits for i in range(1000)]
    rows = [f"ID: {i}" if hit else f"XX: {i}" for i, hit in enumerate(expected)]
    if method == "match_mask":
        mask = benchmark(parser.match_mask, rows)
    elif method == "is_match":
        mask = benchmark(lambda: [parser.is_match(row) for row in rows])
    elif method == "deferred_parse":
        mask = benchmark(
            lambda: [
                parser.parse(row, evaluate_result=False) is not None for row in rows
            ]
        )
    else:
        mask = benchmark(
            lambda: [
                item is not None
                for item in parse_batch(pattern, rows, evaluate_result=False)
            ]
        )
    assert mask == expected


@pytest.mark.benchmark
@pytest.mark.parametrize("hits", [1, 9], ids=["miss-heavy", "hit-heavy"])
@pytest.mark.parametrize("method", ["count_matches", "deferred_iterator"])
def test_match_only_count(benchmark, hits, method):
    """Compare counting with and without one deferred Match per hit."""
    parser = compile("ID: {id:d}")
    text = ", ".join(f"ID: {i}" if i % 10 < hits else f"XX: {i}" for i in range(1000))
    if method == "count_matches":
        count = benchmark(parser.count_matches, text)
    else:
        count = benchmark(
            lambda: sum(1 for _ in parser.findall_iter(text, evaluate_result=False))
        )
    assert count == 100 * hits
