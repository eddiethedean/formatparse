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


def test_compiled_converter_properties_read_once_per_call():
    """A changed converter must not cause earlier or later getters to run twice."""

    class Token:
        def __init__(self, regex):
            self.regex = regex
            self.reads = 0

        @property
        def pattern(self):
            self.reads += 1
            return self.regex

        def __call__(self, text):
            return text.upper()

    types = {name: Token("[a-z]+") for name in ("First", "Middle", "Last")}
    parser = compile("{a:First}:{b:Middle}:{c:Last}", types)
    assert parser.parse("ab:12:ef") is None
    for index, token in enumerate(types.values()):
        token.regex = "[0-9]+"
        row = ["ab", "cd", "ef"]
        row[index] = "12"
        result = parser.parse(":".join(row))
        assert result.named == dict(zip("abc", map(str.upper, row)))
        assert result.spans == {"a": (0, 2), "b": (3, 5), "c": (6, 8)}
        token.regex = "[a-z]+"
    assert [token.reads for token in types.values()] == [5, 5, 5]


@pytest.mark.parametrize("evaluate", [True, False])
def test_single_custom_field_preserves_unicode_and_empty_spans(evaluate):
    @with_pattern("é*")
    def length(text):
        return len(text)

    parser = compile("{size:Length}", {"Length": length})
    assert parser.parse("É", case_sensitive=True, evaluate_result=evaluate) is None
    for row in ("Éé", ""):
        result = parser.parse(row, evaluate_result=evaluate)
        if not evaluate:
            result = result.evaluate_result()
        assert result.named == {"size": len(row)}
        assert result.spans == {"size": (0, len(row))}
        assert result.span == (0, len(row))


def test_changed_converter_can_reset_full_match_start():
    @with_pattern("ab")
    def token(text):
        return text

    parser = compile("{v:Token}", {"Token": token})
    assert parser.parse("ab").span == (0, 2)
    token.pattern = r"a\Kb"
    result = parser.parse("ab")
    assert result.span == (1, 2)
    assert result.spans == {"v": (0, 2)}
    assert result.named == {"v": "ab"}


def test_compiled_group_count_change_is_checked_even_on_a_miss():
    @with_pattern("([a-z]+)", regex_group_count=1)
    def word(text):
        return text.upper()

    parser = compile("{:Word}", {"Word": word})
    word.regex_group_count = 0
    with pytest.raises(ValueError, match="regex_group_count"):
        parser.parse("42")
    del word.regex_group_count
    with pytest.raises(ValueError, match="regex_group_count"):
        parser.parse("42")
    word.regex_group_count = 1
    assert parser.parse("ab").fixed == ("AB",)


@pytest.mark.parametrize("factory", [compile, formatparse.FormatParser])
def test_function_dict_replacement_and_call_override(factory):
    def word(text):
        return text.upper()

    class Number:
        @property
        def pattern(self):
            return "[0-9]+"

        def __call__(self, text):
            return int(text)

    word.pattern = "[a-z]+"
    parser = factory("{prefix?}:{v:Token}", {"Token": word})
    assert parser.parse("42") is None
    raw = parser.parse("42", extra_types={"Token": Number()}, evaluate_result=False)
    assert raw.evaluate_result().named == {"v": 42}
    assert parser.parse("42") is None

    word.__dict__ = {"pattern": "é+"}
    assert parser.parse("abc") is None
    result = parser.parse("éé")
    assert result.named == {"v": "ÉÉ"}
    assert result.spans == {"v": (0, 2)}


def test_function_pattern_subclass_cannot_hide_a_regex_change():
    class AlwaysEqual(str):
        def __eq__(self, other):
            return True

    def token(text):
        return text

    token.pattern = "[0-9]+"
    parser = compile("{v:Token}", {"Token": token})
    token.pattern = AlwaysEqual("[a-z]+")
    assert parser.parse("42") is None
    assert parser.parse("abc").named == {"v": "abc"}


def test_new_group_count_is_read_once_on_a_miss():
    class Count:
        reads = 0

        def __index__(self):
            self.reads += 1
            return 1

    def word(text):
        return text

    word.pattern = "[a-z]+"
    parser = compile("{:Word}", {"Word": word})
    assert parser.parse("42") is None
    word.regex_group_count = Count()
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse("42")
    assert word.regex_group_count.reads == 1


@pytest.mark.parametrize("factory", [compile, formatparse.FormatParser])
def test_compiled_parser_tracks_successive_pattern_changes(factory):
    def token(text):
        return text.upper()

    token.pattern = "[0-9]+"
    parser = factory("{v:Token}", {"Token": token})
    token.pattern = "[a-z]+"
    assert parser.parse("12") is None
    assert parser.match_mask(["12", "ab"]) == [False, True]
    assert parser.count_matches("12 ab cd") == 2
    assert parser.parse("ab").named == {"v": "AB"}
    saved = parser.parse("ab", evaluate_result=False)

    @with_pattern("[a-z]+")
    def override(text):
        return text[::-1]

    assert parser.parse("ab", extra_types={"Token": override}).named == {"v": "ba"}
    assert parser.parse("ab").named == {"v": "AB"}
    token.__dict__ = {"pattern": "é+"}
    assert parser.parse("ab") is None
    assert parser.parse("éé").spans == {"v": (0, 2)}
    token.pattern = "[0-9]+"
    assert not parser.is_match("éé")
    assert parser.parse("12").named == {"v": "12"}
    assert saved.evaluate_result().named == {"v": "AB"}


@pytest.mark.parametrize("factory", [compile, formatparse.FormatParser])
def test_function_gains_and_loses_its_first_pattern(factory):
    def token(text):
        return text.upper()

    parser = factory("{v:Token}", {"Token": token})
    assert parser.parse("xyz").named == {"v": "XYZ"}

    token.pattern = "[0-9a-f]+"
    assert parser.parse("xyz") is None
    assert not parser.is_match("xyz")
    assert parser.parse("ff").named == {"v": "FF"}
    token.regex_group_count = 1
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse("xyz")

    del token.regex_group_count
    del token.pattern
    assert parser.parse("xyz").named == {"v": "XYZ"}
    token.pattern = "é+"
    assert parser.parse("ff") is None
    assert parser.parse("éé").spans == {"v": (0, 2)}


@pytest.mark.parametrize("factory", [compile, formatparse.FormatParser])
def test_deleting_original_pattern_distinguishes_missing_and_empty_regex(factory):
    def token(text):
        return text.upper()

    token.pattern = "[0-9]+"
    parser = factory("{v:Token}", {"Token": token})
    assert parser.parse("abc") is None
    del token.pattern
    assert parser.parse("") is None
    assert parser.parse("", evaluate_result=False) is None
    assert parser.match_mask(["abc", "a b", ""]) == [True, False, False]
    saved = parser.parse("éé", evaluate_result=False)

    token.pattern = ""
    assert parser.parse("").named == {"v": ""}
    assert parser.parse("abc") is None
    token.pattern = "[0-9]+"
    assert parser.parse("abc") is None
    assert parser.parse("42").named == {"v": "42"}
    del token.pattern
    assert parser.parse("abc").named == {"v": "ABC"}
    assert parser.parse("") is None
    result = saved.evaluate_result()
    assert result.named == {"v": "ÉÉ"}
    assert result.spans == {"v": (0, 2)}


def test_deleted_pattern_reads_live_group_count_on_cached_misses():
    class Count:
        reads = 0

        def __index__(self):
            self.reads += 1
            return 1

    @with_pattern("([0-9]+)", regex_group_count=1)
    def token(text):
        return text

    parser = compile("{v:Token}", {"Token": token})
    del token.pattern
    token.regex_group_count = Count()
    for reads in (1, 2):
        assert parser.parse("") is None
        assert token.regex_group_count.reads == reads
    token.pattern = "[a-z]+"
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse("")
    assert token.regex_group_count.reads == 3


def test_replacement_revalidates_group_count_even_on_misses():
    @with_pattern("[0-9]+")
    def token(text):
        return text

    parser = compile("{v:Token}", {"Token": token})
    token.pattern = "([a-z]+)"
    token.regex_group_count = 1
    assert parser.parse("12") is None
    assert parser.parse("ab").named == {"v": "ab"}
    token.regex_group_count = 0
    with pytest.raises(ValueError, match="regex_group_count"):
        parser.parse("12")
    token.regex_group_count = 1
    assert parser.parse("ab").spans == {"v": (0, 2)}


def test_value_miss_uses_live_pattern_and_per_call_overrides():
    calls = []

    @with_pattern("[0-9]+")
    def token(value):
        calls.append(value)
        return value.lower()

    @with_pattern("[a-z0-9-]+")
    def extended(value):
        return value

    parser = compile("code={v:Token}:end", {"Token": token})
    assert parser.parse("code=ff:end") is None
    token.pattern = "[a-z]+"
    assert parser.parse("code=FF:end", case_sensitive=True) is None
    saved = parser.parse("CODE=FF:END", evaluate_result=False)
    miss = "code=bad-42:end"
    assert parser.parse(miss) is None
    assert parser.parse("code=" + "a" * 40 + "-:end") is None
    assert parser.parse(miss, extra_types={"Token": extended}).named == {"v": "bad-42"}
    assert parser.parse(miss, evaluate_result=False) is None
    token.regex_group_count = 1
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse(miss)
    assert calls == []
    token.regex_group_count = 0
    del token.pattern
    assert parser.parse(miss).named == {"v": "bad-42"}
    result = saved.evaluate_result()
    assert result.named == {"v": "ff"}
    assert result.spans == {"v": (5, 7)}
    assert calls == ["bad-42", "FF"]


@pytest.mark.parametrize(
    "pattern, value, sensitive",
    [
        ("[0-9]*", "", False),
        (r"\d+", "١٢", False),
        (r"\d{2}", "١٢", True),
        ("[a-z]{1,2}", "Kſ", False),
        ("[^a]{1,2}", "🧩é", True),
        ("[0-9a-f]{2,4}", "Ff42", False),
        ("[^a]+", "A", True),
        ("[a-z]+", "FſK", False),
        ("(?:[a-z]+|[0-9]+)", "123", False),
    ],
)
def test_value_checks_preserve_regex_matches(pattern, value, sensitive):
    @with_pattern(pattern)
    def token(text):
        return text

    parser = compile("code={v:Token}:end", {"Token": token})
    result = parser.parse(f"code={value}:end", case_sensitive=sensitive)
    assert result.named == {"v": value}
    assert result.spans == {"v": (5, 5 + len(value))}


@pytest.mark.parametrize(
    "fmt, prefix, suffix",
    [
        ("{v:Token}", "", ""),
        ("code={v:Token}:end", "code=", ":end"),
        ("K{v:Token}S", "K", "ſ"),
    ],
)
def test_class_bounds_follow_the_active_converter(fmt, prefix, suffix):
    @with_pattern("[0-9a-f]{2,4}")
    def token(text):
        return text

    @with_pattern("[é🧩]{2}")
    def other(text):
        return text

    parser = compile(fmt, {"Token": token})
    assert parser.parse(prefix + "abcd" + suffix).named == {"v": "abcd"}
    long_row = prefix + "abcde" + suffix
    unicode_row = prefix + "é🧩" + suffix
    assert parser.parse(long_row) is None
    assert parser.parse(unicode_row, evaluate_result=False) is None
    saved = parser.parse(
        unicode_row, extra_types={"Token": other}, evaluate_result=False
    )
    assert parser.parse(unicode_row) is None
    token.pattern = "[0-9a-fé🧩]{2,5}"
    assert parser.parse(long_row).named == {"v": "abcde"}
    assert parser.parse(unicode_row).named == {"v": "é🧩"}
    token.pattern = "[0-9a-f]{2,4}"
    assert parser.parse(long_row) is None
    assert parser.parse(unicode_row) is None
    result = saved.evaluate_result()
    assert result.named == {"v": "é🧩"}
    assert result.spans == {"v": (len(prefix), len(prefix) + 2)}


@pytest.mark.parametrize(
    "pattern, valid, invalid",
    [
        (r"\d{2,4}", "١٢٣٤", "١٢٣٤٥"),
        (r"\d{2,4}", "1٢3４", "1٢3４5"),
        ("[a-z]+", "Kſ", "é"),
        ("[a-z]+", "Kſ", "ł"),
        ("[a-z]+", "aſK", "aſ€"),
        ("[a-z]+", "KKa", "KKé"),
        ("[a-z]+", "ſſaa", "ſſ!a"),
        ("[a-z]+", "ſſK", "ſſł"),
        ("[a-z]+", "KKſ", "KK€"),
        ("[a-z]+", "ſſKa", "ſſŪa"),
        ("[a-z]+", "KKſa", "KKℿa"),
        ("[a-z]+", "ſſſſK", "ſſſſŪ"),
        ("[a-z]+", "KKKKſ", "KKKKℿ"),
        ("[a-z]+", "ſKſKab", "ſKſKŪb"),
        ("[a-z]+", "K" * 9, "K" * 8 + "ℿ"),
        (r"\w{1,32}", "α雪" * 16, "α雪" * 16 + "α"),
        (r"\d{1,32}", "٢३" * 16, "٢३" * 16 + "२"),
        (r"\w+", "α雪" * 32, "α雪" * 32 + "!a"),
        (r"\w+", "α雪" * 16, "α雪" * 16 + "×α雪α雪"),
        (r"\d+", "٢३" * 16, "٢३" * 16 + "x1"),
        (r"\w+", "𐐀𐐁" * 16, "𐐀" * 31 + "🦦"),
        (r"\w+", "𐐀𐌰" * 8, "𐐀𐌰" * 4 + "!" + "𐐀𐌰" * 4),
        (r"\w+", "𐐀𝟙" * 8, "𐐀𝟙" * 4 + "🦦" + "𐐀𝟙" * 4),
        (r"\w+", "𐐀𐌰𝟙𠀀" * 4, "𐐀𐌰𝟙𠀀" * 2 + "!" + "𐐀𐌰𝟙𠀀" * 2),
        (r"\d+", "𝟙𝟚" * 16, "𝟙" * 31 + "𐐀"),
        ("[a-z]+", "a" * 64 + "K", "a" * 64 + "Ūb"),
        ("[a-z]{1,64}", "K" * 64, "K" * 65),
        ("[a-z]{1,32}", "ſ" + "a" * 31, "ł" + "a" * 31),
        ("[a-z]{1,32}", "K" * 32, "K!" + "K" * 30),
        ("[a-z]{1,32}", "aſ" + "K" * 30, "a!" + "K" * 30),
        ("[a-z]{1,32}", "ſ" + "K" * 31, "Ū" + "K" * 31),
        (r"\d{1,32}", "١２" * 16, "١２" * 16 + "0"),
        (r"\d{1,33}", "١２" * 16 + "0", "١２" * 17),
        (r"\d{1,64}", "1" * 32 + "١" * 32, "1" * 32 + "١" * 33),
        (r"\d+", "١١٢", "١١é"),
        (r"\d{1,4}", "١١２3", "١١é"),
        ("[a-z]{1,64}", "a" * 64, "a" * 65),
        ("[a-z]{1,64}", "a" * 63 + "K", "a" * 64 + "K"),
        (r"\d{1,33}", "1" * 33, "1" * 34),
        ("[K🧩一-龥]+", "K🧩一龥", "K🧩🧬"),
        ("[a-z]{1,64}", "K" * 64, "!" + "K" * 63),
        (r"\d{1,33}", "1١" * 16 + "４", "1١" * 16 + "４5"),
        (r"\d{1,33}", "1" * 32 + "４", "1" * 32 + "４5"),
        (r"\d{1,2}", "1２", "123４"),
        ("[^a-z]{1,32}", "é" * 32, "é" * 31 + "ſ"),
        ("[🧩-🧫]+", "🧩🧫", "🧬"),
        ("[0-9a-f]+", "f" * 32, "f" * 32 + "!"),
        ("[0-9a-f]+", "f" * 32, "f" * 16 + "!" + "f" * 16),
    ],
)
@pytest.mark.parametrize("prefix, suffix", [("", ""), ("code=", ":end")])
def test_class_filter_preserves_unicode_and_character_bounds(
    pattern, valid, invalid, prefix, suffix
):
    @with_pattern("[!]+")
    def token(text):
        return text

    parser = compile(prefix + "{v:Token}" + suffix, {"Token": token})
    row = prefix + valid + suffix
    assert parser.parse(row) is None
    token.pattern = pattern
    assert parser.parse(prefix + invalid + suffix) is None
    assert parser.parse(prefix + invalid + suffix, evaluate_result=False) is None
    result = parser.parse(row, evaluate_result=False).evaluate_result()
    assert result.named == {"v": valid}
    assert result.spans == {"v": (len(prefix), len(prefix) + len(valid))}
    if pattern == "[a-z]+":
        assert parser.parse(row, case_sensitive=True) is None


def test_field_byte_limit_excludes_case_folded_literals():
    @with_pattern("[0-9]{1,2}")
    def number(text):
        return int(text)

    parser = compile("k{v:Token}s", {"Token": number})
    result = parser.parse("K12ſ")
    assert result.named == {"v": 12}
    assert result.spans == {"v": (1, 3)}
    assert parser.parse("K123ſ") is None
    assert parser.parse("K12ſ", case_sensitive=True) is None


@pytest.mark.parametrize(
    "field, value, expected", [("d", "-0x1f", -31), ("Token", "١２", "١２")]
)
def test_long_literal_capture_spans_and_case_folds(field, value, expected):
    @with_pattern(r"\d{1,2}")
    def token(text):
        return text

    prefix, suffix = "a." * 32 + "k", "s" + "[b]" * 32
    fmt = prefix + "{v:" + field + "}" + suffix
    parser = compile(fmt, {"Token": token} if field == "Token" else None)
    for left, right in [
        (prefix, suffix),
        (prefix.upper(), suffix.upper()),
        (prefix[:-1] + "K", "ſ" + suffix[1:]),
    ]:
        row = left + value + right
        assert (parser.parse(row, case_sensitive=True) is not None) == (left == prefix)
        result = parser.parse(row)
        saved = parser.parse(row, evaluate_result=False)
        for match in (result, saved.evaluate_result()):
            assert match.named == {"v": expected}
            assert match.spans == {"v": (len(left), len(left) + len(value))}
            assert match.span == (0, len(row))
    assert parser.parse(prefix[:-1] + "!" + value + suffix) is None
    assert parser.parse(prefix + value + "!" + suffix[1:]) is None
    assert parser.parse(prefix + suffix[1:]) is None


@pytest.mark.parametrize(
    "spec, value, expected",
    [
        ("d", "\t3", 3),
        ("d", " 4", 4),
        ("d", "+5", 5),
        ("d", "-0x1f", -31),
        ("x", "AF", 175),
        ("!=4d", "!!!1", 1),
    ],
)
def test_integer_starts_before_a_long_folded_suffix(spec, value, expected):
    tail = "b" * 511
    parser = compile("id={v:" + spec + "}s" + tail)
    result = parser.parse("id=" + value + "ſ" + tail)
    assert result.named == {"v": expected}
    assert result.spans == {"v": (3, 3 + len(value))}


@pytest.mark.parametrize(
    "field, value", [("d", "10"), ("Word", "1"), ("Word", "α"), ("Word", "")]
)
def test_short_field_before_shifted_suffix(field, value):
    @with_pattern(r"\w*")
    def word(text):
        return text

    # The two Kelvin signs move "S!" inside the apparent field bytes.
    tail = "b" * 128
    types = {"Word": word} if field == "Word" else None
    parser = compile("key={v:" + field + "}s!kk" + tail, extra_types=types)
    for prefix in ("key=", "Key="):
        row = prefix + value + "S!KK" + tail
        assert parser.parse(row).spans == {"v": (4, 4 + len(value))}
        assert parser.parse(row, case_sensitive=True) is None
        assert parser.parse(row.replace("ey=", "!y=")) is None


def test_empty_custom_field_between_folded_literals():
    @with_pattern("[0-9]*")
    def digits(text):
        return text

    tail = "b" * 128
    parser = compile("key={v:Digits}s" + tail, {"Digits": digits})
    # The first byte after the shifted prefix belongs to the suffix.
    row = "Key=ſ" + tail
    result = parser.parse(row)
    assert result.named == {"v": ""}
    assert result.spans == {"v": (4, 4)}
    assert parser.parse(row, case_sensitive=True) is None


def test_long_literal_field_uses_live_pattern_and_surrounding_context():
    @with_pattern("[a-z]*")
    def token(text):
        return text

    prefix, suffix = "a" * 64, "b" * 64
    parser = compile(prefix + "{v:Token}" + suffix, {"Token": token})
    assert parser.parse(prefix + suffix).spans == {"v": (64, 64)}
    row = prefix + "Z" + suffix
    assert parser.parse(row).named == {"v": "Z"}
    assert parser.parse(row, case_sensitive=True) is None
    token.pattern = r"\B[0-9]+(?=b)"
    assert parser.parse(row) is None
    assert parser.parse(prefix + "1" + suffix).spans == {"v": (64, 65)}
    token.pattern = "[0-9]+"
    token.regex_group_count = 1
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse(prefix + "1!" + suffix[1:])


@pytest.mark.parametrize("suffix, text", [("é)", "é)"), ("{{x)", "{x)"), ("  ", "\t")])
def test_long_prefix_does_not_extend_the_capture_into_the_suffix(suffix, text):
    prefix = "a" * 64
    parser = compile(prefix + "{:d}" + suffix)
    result = parser.parse(prefix + "1" + text, case_sensitive=True)
    assert result.fixed == (1,)
    assert result.spans == {0: (64, 65)}


def test_invalid_first_character_still_checks_the_entire_input_for_null_bytes():
    @with_pattern("[a-z]{1,64}")
    def token(text):
        return text

    parser = compile("code={v:Token}:end", {"Token": token})
    for n in (0, 31, 63, 64, 1024):
        with pytest.raises(ValueError, match="null byte"):
            parser.parse("code=!" + "K" * n + "\0:end")


@pytest.mark.parametrize("start", ["oops=a", "code=!"], ids=["prefix", "field"])
def test_long_early_miss_still_validates_every_new_input(start):
    @with_pattern("[a-z]+")
    def token(text):
        return text

    parser = compile("code={v:Token}:end", {"Token": token})
    row = start + "a" * 16_383 + ":end"
    for _ in range(3):
        assert parser.parse(row) is None

    # Same size and same immediate mismatch, with a null in the final block.
    invalid = row[:-5] + "\0:end"
    for _ in range(3):
        with pytest.raises(ValueError, match="Input string contains null byte"):
            parser.parse(invalid)

    # The UTF-8 byte limit still takes precedence over nulls and mismatches.
    with pytest.raises(ValueError, match="exceeds maximum allowed length"):
        parser.parse(start + "K" * 3_333_333 + "\0:end")


@pytest.mark.parametrize("fill", ["é", "Ā", "漢", "😀"])
@pytest.mark.parametrize("start", ["oops=a", "code=!"], ids=["prefix", "field"])
def test_long_non_ascii_miss_reports_late_errors(start, fill):
    @with_pattern("[a-z]+")
    def token(text):
        return text

    parser = compile("code={v:Token}:end", {"Token": token})
    row = start + fill * 4096
    assert parser.parse(row + ":end") is None
    with pytest.raises(ValueError, match="Input string contains null byte"):
        parser.parse(row + "\0:end")
    with pytest.raises(UnicodeEncodeError, match="surrogates not allowed"):
        parser.parse(row + "\0\ud800:end")
    with pytest.raises(ValueError, match="exceeds maximum allowed length"):
        parser.parse(start + fill * 5_000_000 + "\0:end")
    token.regex_group_count = 1
    with pytest.raises(ValueError, match="Input string contains null byte"):
        parser.parse(start + fill * 4097 + "\0:end")
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse(start + fill * 4098 + ":end")


def test_long_non_ascii_rows_use_the_current_converter_pattern():
    @with_pattern("[a-z]+")
    def token(text):
        return text

    parser = compile("kode={v:Token}:ends", {"Token": token})
    value = "é" * 4096
    assert parser.parse(f"kode={value}:ends") is None
    token.pattern = "é+"
    # K and ſ fold to k and s, so these literals still match.
    for row in (f"kode={value}a:ends", f"\u212aode={value}:end\u017f"):
        expected = None if "a:" in row else {"v": value}
        result = parser.parse(row)
        assert (result and result.named) == expected
    row = f"KODE={value}é:ENDS"
    assert parser.parse(row, case_sensitive=True) is None
    assert parser.parse(row).spans == {"v": (5, 5 + 4097)}
    # A per-call converter replaces the pattern that rejected the row.
    override = with_pattern("é+b")(lambda text: len(text))
    row = f"kode={value}b:ends"
    assert parser.parse(row) is None
    row = f"kode={value}éb:ends"
    assert parser.parse(row, extra_types={"Token": override}).named == {"v": 4098}


def test_repeated_long_input_still_checks_live_converter_metadata():
    @with_pattern("[a-z]+")
    def token(text):
        return text

    parser = compile("code={v:Token}:end", {"Token": token})
    value = "!" + "K" * 4096
    row = "code=" + value + ":end"
    for _ in range(3):
        assert parser.parse(row) is None

    token.pattern = "![a-z]+"
    result = parser.parse(row)
    assert result.named == {"v": value}
    assert result.spans == {"v": (5, 5 + len(value))}
    token.regex_group_count = 1
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse(row)


@pytest.mark.parametrize("miss", ["wrong=ff:end", "code=ff:bad", ""])
def test_literal_miss_still_validates_live_converters(miss):
    class Count:
        reads = 0

        def __index__(self):
            self.reads += 1
            return 1

    def token(text):
        return text.upper()

    token.pattern = "[0-9]+"
    parser = compile("code={v:Token}:end", {"Token": token})
    del token.pattern
    assert parser.parse(miss) is None
    token.regex_group_count = Count()
    assert parser.parse(miss, evaluate_result=False) is None
    assert token.regex_group_count.reads == 1
    token.pattern = "[a-z]+"
    with pytest.raises(IndexError, match="regex_group_count"):
        parser.parse(miss)
    assert token.regex_group_count.reads == 2
    token.regex_group_count = 0
    assert parser.parse("CODE=ff:END").named == {"v": "FF"}
    assert parser.parse("CODE=ff:end", case_sensitive=True) is None
    assert parser.parse("code=ff:END", case_sensitive=True) is None

    @with_pattern("(abc)")
    def invalid(text):
        return text

    with pytest.raises(ValueError, match="regex_group_count"):
        parser.parse(miss, extra_types={"Token": invalid})
    with pytest.raises(ValueError, match="null byte"):
        parser.parse(miss + "\0")


@pytest.mark.parametrize(
    "fmt, text",
    [
        ("Key={v:Token}:keys", "Key=ff:Keyſ"),
        ("code=  {v:Token}:end ", "code=\tff:end"),
        ("x{{{v:Token}}}y", "x{ff}y"),
        ("code={pre?}:{v:Token}:end", "code=ff:end"),
    ],
)
def test_literal_checks_preserve_regex_and_optional_matches(fmt, text):
    @with_pattern("[a-z]+")
    def token(value):
        return value.upper()

    parser = compile(fmt, {"Token": token})
    for keep_pattern in (True, False):
        if not keep_pattern:
            del token.pattern
        result = parser.parse(text)
        assert result.named == {"v": "FF"}
        start = text.index("ff")
        assert result.spans == {"v": (start, start + 2)}
        assert result.span == (0, len(text))
