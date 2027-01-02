"""Width-only string fields must not swallow their following literal (#384)."""

import pytest

from formatparse import compile, findall, findall_iter, parse, search


@pytest.mark.parametrize(
    "pattern, text, expected, spans",
    [
        ("{:4}|", "abcd|efgh|", ["abcd", "efgh"], [(0, 5), (5, 10)]),
        ("<{:2}>", "<ab> <cd>", ["ab", "cd"], [(0, 4), (5, 9)]),
        ("{:<4}|", "ab  |c   |", ["ab  ", "c   "], [(0, 5), (5, 10)]),
        ("{:>4}|", "  ab|   c|", ["ab", "c"], [(0, 5), (5, 10)]),
        ("{:^4}|", " ab | cd |", ["ab", "cd"], [(0, 5), (5, 10)]),
        ("{:4}::", "abcdef::ghijk::", ["abcdef", "ghijk"], [(0, 8), (8, 15)]),
        ("!{:4}{{}}", "!abcd{}!efgh{}", ["abcd", "efgh"], [(0, 7), (7, 14)]),
        ("{:2}✓", "αβ✓γδ✓", ["αβ", "γδ"], [(0, 3), (3, 6)]),
    ],
)
def test_width_only_string_scans_stop_at_first_literal(pattern, text, expected, spans):
    parser = compile(pattern)
    for results in (
        findall(pattern, text),
        findall_iter(pattern, text),
        parser.findall_iter(text),
    ):
        results = list(results)
        assert [result.fixed[0] for result in results] == expected
        assert [result.span for result in results] == spans
    assert parser.count_matches(text) == len(expected)
    for first in (search(pattern, text), parser.search(text)):
        assert first is not None
        assert first.fixed == (expected[0],)
        assert first.span == spans[0]


def test_width_only_named_fields_are_not_merged():
    text = "abc=1 def=2"
    results = list(findall("{k:3}={v:d}", text))
    # Leading spaces are still part of an unaligned string, just as for the
    # equivalent pattern without a width. Only the record boundary changes.
    assert [result.named for result in results] == [
        {"k": "abc", "v": 1},
        {"k": " def", "v": 2},
    ]
    assert [result.named for result in results] == [
        result.named for result in findall("{k}={v:d}", text)
    ]
    assert [result.spans for result in results] == [
        {"k": (0, 3), "v": (4, 5)},
        {"k": (5, 9), "v": (10, 11)},
    ]


def test_width_only_whole_parse_uses_first_viable_literal():
    result = parse("{a:2}-{b}", "ab-cd-ef")
    assert result is not None
    assert result.named == {"a": "ab", "b": "cd-ef"}
    assert result.spans == {"a": (0, 2), "b": (3, 8)}


def test_width_remains_a_minimum_and_terminal_fields_are_not_truncated():
    assert list(findall("{:4}|", "abc|")) == []
    result = parse("{:4}|", "abc|def|")
    assert result is not None
    # The first delimiter is before the minimum width.
    assert result.fixed == ("abc|def",)
    terminal = parse("{:4}", "abcdefgh")
    assert terminal is not None
    assert terminal.fixed == ("abcdefgh",)


def test_optional_trailing_whitespace_is_not_a_record_delimiter():
    # The existing optional whitespace suffix must not split undelimited text
    # into multiple width-sized records, or require whitespace at the end.
    assert [r.fixed for r in findall("{:3} ", "abcdef")] == [("abcdef",)]
    result = parse("{:3} ", "abc")
    assert result is not None
    assert result.fixed == ("abc",)
