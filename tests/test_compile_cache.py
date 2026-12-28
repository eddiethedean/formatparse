"""Tests for compile() sharing the pattern LRU cache (issue #29)."""

from __future__ import annotations

from concurrent.futures import ThreadPoolExecutor
from threading import Barrier

import pytest

import formatparse
from formatparse import compile, parse, search, with_pattern


def test_compile_twice_same_pattern_both_parse() -> None:
    """Two compile() calls with the same pattern yield independent usable parsers."""
    p1 = formatparse.compile("{x}")
    p2 = formatparse.compile("{x}")
    r1 = p1.parse("hello")
    r2 = p2.parse("world")
    assert r1 is not None and r1.named["x"] == "hello"
    assert r2 is not None and r2.named["x"] == "world"


def test_compile_cache_distinguishes_extra_types_converter_patterns() -> None:
    """Cache must not reuse a parser when converter patterns differ for the same key."""

    @with_pattern(r"\d+")
    def as_int(text):
        return int(text)

    @with_pattern(r"[a-z]+")
    def as_lower(text):
        return text.lower()

    fmt = "Value is {x:T}"
    r1 = parse(fmt, "Value is 42", extra_types={"T": as_int})
    assert r1 is not None and r1.named["x"] == 42
    r2 = parse(fmt, "Value is hello", extra_types={"T": as_lower})
    assert r2 is not None and r2.named["x"] == "hello"

    s1 = search(fmt, "xx Value is 99 yy", extra_types={"T": as_int})
    assert s1 is not None and s1.named["x"] == 99
    s2 = search(fmt, "xx Value is abc yy", extra_types={"T": as_lower})
    assert s2 is not None and s2.named["x"] == "abc"


def test_compile_equivalent_extra_types_produces_consistent_results() -> None:
    """Repeated compile with the same extra_types mapping parses consistently."""

    @with_pattern(r"\d+")
    def conv(text):
        return int(text)

    extra = {"CacheInt": conv}
    p1 = compile("{v:CacheInt}", extra_types=extra)
    p2 = compile("{v:CacheInt}", extra_types=extra)
    r1 = p1.parse("7")
    r2 = p2.parse("7")
    assert r1 is not None and r2 is not None and r1.named["v"] == r2.named["v"] == 7


@pytest.mark.parametrize(
    "warm_with_parse", [False, True], ids=["compile-first", "parse-first"]
)
def test_compile_keeps_converters_with_matching_regex_metadata(
    warm_with_parse: bool,
) -> None:
    @with_pattern(r"[0-9]+")
    def units(text: str) -> int:
        return int(text)

    @with_pattern(r"[0-9]+")
    def cents(text: str) -> int:
        return 100 * int(text)

    prefix = "Direct: " if warm_with_parse else "Compiled: "
    pattern = prefix + "{v:Unit}"
    text = prefix + "3"
    if warm_with_parse:
        warmed = parse(pattern, text, {"Unit": units})
        assert warmed is not None and warmed.named["v"] == 3

    first = compile(pattern, {"Unit": units})
    second = compile(pattern, {"Unit": cents})
    result = second.parse(text)
    assert result is not None and result.named["v"] == 300
    found = second.search("before " + text)
    assert found is not None and found.named["v"] == 300
    assert [r.named["v"] for r in second.findall_iter(f"{text} {text}")] == [300, 300]

    overridden = second.parse(text, extra_types={"Unit": units})
    assert overridden is not None and overridden.named["v"] == 3
    result = second.parse(text)
    assert result is not None and result.named["v"] == 300
    original = first.parse(text)
    assert original is not None and original.named["v"] == 3


def test_concurrent_compile_keeps_each_workers_converter() -> None:
    pattern = "worker={v:WorkerScale}"
    text = "worker=3"
    worker_count = 8
    start = Barrier(worker_count, timeout=30)

    @with_pattern(r"[0-9]+")
    def identity(value: str) -> int:
        return int(value)

    # Populate the shared cache before starting the workers so they all hit it.
    warmed = parse(pattern, text, {"WorkerScale": identity})
    assert warmed is not None and warmed.named["v"] == 3

    def parse_with_scale(scale: int) -> tuple[int, int, int]:
        @with_pattern(r"[0-9]+")
        def convert(value: str) -> int:
            return scale * int(value)

        start.wait()
        parser = compile(pattern, {"WorkerScale": convert})
        parsed = parser.parse(text)
        found = parser.search("before " + text)
        streamed = next(parser.findall_iter(text))
        assert parsed is not None and found is not None and streamed is not None
        return parsed.named["v"], found.named["v"], streamed.named["v"]

    scales = range(1, worker_count + 1)
    with ThreadPoolExecutor(max_workers=worker_count) as executor:
        results = list(executor.map(parse_with_scale, scales))

    assert results == [(3 * scale, 3 * scale, 3 * scale) for scale in scales]


def test_compiled_parse_picks_up_new_converter_metadata_after_a_miss():
    """A warm compiled parser must still check live metadata on every call."""
    calls = []

    def number(text):
        calls.append(text)
        return int(text, 16)

    number.pattern = r"[0-9]+"
    parser = compile("雪{n:HexNumber}:{tail}", {"HexNumber": number})
    assert parser.parse("雪ff:ok") is None
    assert calls == []

    number.pattern = r"([0-9a-f]+)"
    number.regex_group_count = 1
    result = parser.parse("雪ff:ok")
    assert result.named == {"n": 255, "tail": "ok"}
    assert result.spans == {"n": (1, 3), "tail": (4, 6)}
    assert calls == ["ff"]

    number.regex_group_count = 0
    with pytest.raises(ValueError, match="regex_group_count"):
        parser.parse("雪ff:ok")
    assert calls == ["ff"]
