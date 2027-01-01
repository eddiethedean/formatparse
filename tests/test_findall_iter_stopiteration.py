"""Regression tests for #316: a converter's StopIteration is not exhaustion."""

import pytest

import formatparse as fp


@fp.with_pattern(r"[a-z]+")
def color(text):
    return next(c for c in ("red", "blue") if c == text)


ARGS = ("{c:Color}", "red green blue", {"Color": color})


def _failing_then_values(it):
    assert next(it)["c"] == "red"
    with pytest.raises(RuntimeError) as info:
        next(it)
    return info.value


def test_module_iterator_reports_converter_failure():
    err = _failing_then_values(fp.findall_iter(*ARGS))
    assert isinstance(err.__cause__, StopIteration)
    assert err.formatparse_context.span == (4, 9)


def test_compiled_iterator_reports_converter_failure():
    pattern = fp.compile(ARGS[0], ARGS[2])
    err = _failing_then_values(pattern.findall_iter(ARGS[1]))
    assert isinstance(err.__cause__, StopIteration)
    assert err.formatparse_context.span == (4, 9)


def test_for_loop_does_not_end_silently():
    with pytest.raises(RuntimeError):
        [m["c"] for m in fp.findall_iter(*ARGS)]


def test_genuine_exhaustion_stays_exhausted():
    it = fp.findall_iter("{n:d}", "1 2")
    assert [m["n"] for m in it] == [1, 2]
    assert list(it) == []
    with pytest.raises(StopIteration):
        next(it)
