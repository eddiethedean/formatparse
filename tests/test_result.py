import pytest

from formatparse import Result, parse


def test_fixed_access():
    r = Result((1, 2), {}, None)
    assert r[0] == 1
    assert r[1] == 2
    with pytest.raises(IndexError):
        r[2]
    with pytest.raises(KeyError):
        r["spam"]


def test_negative_indices_count_only_fixed_fields():
    r = parse("{:d} {label} {:d}", "10 item 20")
    assert r[-1] == r.fixed[-1] == 20
    assert r[-2] == r.fixed[-2] == 10
    assert r["label"] == "item"
    assert -1 in r
    assert -3 not in r


@pytest.mark.parametrize("index", [-3, -(2**63), -(2**100), 2**100])
def test_out_of_range_integer_index(index):
    with pytest.raises(IndexError):
        Result((1, 2), {}, None)[index]


def test_negative_index_without_fixed_fields():
    with pytest.raises(IndexError):
        Result((), {"label": "item"}, None)[-1]


def test_non_integer_index():
    with pytest.raises(TypeError):
        Result((1, 2), {}, None)[-1.0]


def test_slice_access():
    r = Result((1, 2, 3, 4), {}, None)
    assert r[1:3] == (2, 3)
    assert r[-5:5] == (1, 2, 3, 4)
    assert r[:4:2] == (1, 3)
    assert r[::-2] == (4, 2)
    assert r[5:10] == ()


def test_named_access():
    r = Result((), {"spam": "ham"}, None)
    assert r["spam"] == "ham"
    with pytest.raises(KeyError):
        r["ham"]
    with pytest.raises(IndexError):
        r[0]


def test_contains():
    r = Result(("cat",), {"spam": "ham"}, None)
    assert "spam" in r
    assert "cat" not in r
    assert "ham" not in r
