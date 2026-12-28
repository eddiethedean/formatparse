"""Pattern backslash line continuations (GitHub issue #68)."""

import copy
import pickle

import pytest

from formatparse import FormatParser, compile, parse, search


def _assert_same_parse(pattern_a: str, pattern_b: str, text: str) -> None:
    """Compare parse outcomes; ``ParseResult`` does not implement value equality."""
    ra, rb = parse(pattern_a, text), parse(pattern_b, text)
    if ra is None or rb is None:
        assert ra is None and rb is None
        return
    assert ra.span == rb.span
    assert dict(ra.named) == dict(rb.named)
    assert tuple(ra.fixed) == tuple(rb.fixed)


def test_parse_continued_pattern_matches_single_line():
    continued = "Hello, \\\n{name}!"
    single = "Hello, {name}!"
    _assert_same_parse(continued, single, "Hello, world!")


def test_parse_crlf_continuation():
    continued = "x\\\r\ny"
    assert parse(continued, "xy") is not None


def test_double_backslash_keeps_newline_in_pattern():
    # Even number of backslashes before newline: newline stays in the pattern.
    pat = "a\\\\\nb"
    p = compile(pat)
    assert p.pattern == pat
    text = "a\\\\\nb"
    assert p.parse(text) is not None


def test_triple_backslash_continuation():
    continued = "a\\\\\\\nb"
    single = "a\\b"
    _assert_same_parse(continued, single, "a\\b")


@pytest.mark.parametrize("newline", ["\n", "\r\n"], ids=["lf", "crlf"])
def test_blank_line_after_escaped_backslash(newline):
    # The join leaves one literal backslash followed by the blank line's newline.
    raw = "a" + "\\" * 3 + newline * 2 + "b"
    text = "a\\" + newline + "b"
    assert parse(raw, text) is not None
    assert parse(raw, "ab") is None
    for parser in (FormatParser(raw), compile(raw)):
        assert parser.pattern == text
        assert parser.parse(text) is not None
        assert parser.parse(text, extra_types={}) is not None
        assert parser.parse("ab") is None
        assert parser.parse("ab", extra_types={}) is None
        assert parser.search("prefix " + text) is not None
        assert len(list(parser.findall_iter(text + text))) == 2

    # The same bytes supplied as a raw pattern still contain a continuation.
    assert compile(text).parse("ab") is not None


def test_pickle_preserves_normalized_pattern():
    parser = FormatParser("a" + "\\" * 3 + "\n\nb")
    restored = pickle.loads(pickle.dumps(parser))
    assert restored.pattern == parser.pattern
    assert restored.parse("a\\\nb") is not None
    copied = copy.copy(restored)
    restored.__setstate__({"pattern": "other"})
    assert copied.parse("a\\\nb") is not None
    assert copied.parse("ab") is None


@pytest.mark.parametrize("invalid", ["a\0b", "x" * 10001], ids=["null", "too-long"])
def test_restored_pattern_is_validated(invalid):
    parser = compile("valid")
    with pytest.raises(ValueError):
        parser.__setstate__({"pattern": invalid})
    assert parser.parse("valid") is not None


def test_nested_pattern_preserves_literal_backslash_and_newline():
    pattern = "{outer:{x:d}a" + "\\" * 3 + "\n\nb{y:d}}"
    result = compile(pattern).parse("1a\\\nb2")
    assert result is not None
    assert result.named["outer"].named == {"x": 1, "y": 2}


def test_continued_line_leading_whitespace_stripped():
    continued = "foo\\\n    bar"
    assert parse(continued, "foobar") is not None


def test_ml_field_equivalent_single_line():
    # Blank line after the continuation keeps a literal newline before ``{body:ml}`` (``\\\n`` drops one).
    continued = "BEGIN\\\n\n{body:ml}\nEND"
    single = "BEGIN\n{body:ml}\nEND"
    text = "BEGIN\na\nb\nEND"
    _assert_same_parse(continued, single, text)


def test_search_continuation():
    continued = "foo\\\n{name}"
    single = "foo{name}"
    assert search(continued, "foox", evaluate_result=False) is not None
    assert search(single, "foox", evaluate_result=False) is not None


def test_compile_stores_normalized_pattern():
    p = compile("a\\\nb")
    assert p.pattern == "ab"


def test_length_limit_applies_after_folding_continuations():
    pattern = "a" + "\\\n" * 5000 + "b"
    assert compile(pattern).pattern == "ab"
