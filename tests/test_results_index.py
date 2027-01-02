"""Regression tests for #327: ``Results`` index handling matches ``list``."""

import pytest

import formatparse as fp


class CountingIndex:
    def __init__(self):
        self.calls = 0

    def __index__(self):
        self.calls += 1
        return -self.calls


class Broken:
    def __index__(self):
        raise RuntimeError("index failed")


@pytest.fixture(params=["lazy", "list"])
def rows(request):
    found = fp.findall("a{:d}", "a1a2a3")
    return found if request.param == "lazy" else list(found)


def test_negative_index_object_is_called_once(rows):
    key = CountingIndex()
    assert rows[key][0] == 3
    assert key.calls == 1


@pytest.mark.parametrize("size", [2**100, -(2**100)])
def test_oversized_integer_raises_index_error(rows, size):
    with pytest.raises(IndexError):
        rows[size]


def test_index_callback_error_propagates(rows):
    with pytest.raises(RuntimeError, match="index failed"):
        rows[Broken()]
