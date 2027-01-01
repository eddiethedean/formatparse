import pytest

from _formatparse import extract_format
from formatparse import Parser, parse
from formatparse import compile as compile_pattern


def _test_expression(format, expression):
    assert Parser(format)._expression == expression


def test_braces():
    # pull a simple string out of another string
    _test_expression("{{ }}", r"\{ \}")


def test_fixed():
    # pull a simple string out of another string
    _test_expression("{}", r"(.+?)")
    _test_expression("{} {}", r"(.+?) (.+?)")


def test_named():
    # pull a named string out of another string
    _test_expression("{name}", r"(?P<name>.+?)")
    _test_expression("{name} {other}", r"(?P<name>.+?) (?P<other>.+?)")


def test_named_typed():
    # pull a named string out of another string
    _test_expression("{name:w}", r"(?P<name>\w+)")
    _test_expression("{name:w} {other:w}", r"(?P<name>\w+) (?P<other>\w+)")


def test_numbered():
    _test_expression("{0}", r"(.+?)")
    _test_expression("{0} {1}", r"(.+?) (.+?)")
    fixed_point = r"([-+ ]?(?:\d*\.\d+|nan|NAN|inf|INF))"
    _test_expression("{0:f} {1:f}", f"{fixed_point} {fixed_point}")


def test_bird():
    # skip some trailing whitespace
    _test_expression("{:>}", r" *(.+?)")


def test_format_variety():
    def _(fmt, matches):
        d = extract_format(fmt, {"spam": "spam"})
        for k in matches:
            assert d.get(k) == matches[k]

    for t in "%obxegfdDwWsS":
        _(t, {"type": t})
        _("10" + t, {"type": t, "width": "10"})
    _("05d", {"type": "d", "width": "5", "zero": True})
    _("<", {"align": "<"})
    _(".<", {"align": "<", "fill": "."})
    _(">", {"align": ">"})
    _(".>", {"align": ">", "fill": "."})
    _("^", {"align": "^"})
    _(".^", {"align": "^", "fill": "."})
    _("x=d", {"type": "d", "align": "=", "fill": "x"})
    _("d", {"type": "d"})
    _("ti", {"type": "ti"})
    _("spam", {"type": "spam"})

    _(".^010d", {"type": "d", "width": "10", "align": "^", "fill": ".", "zero": True})
    _(".2f", {"type": "f", "precision": "2"})
    _("10.2f", {"type": "f", "width": "10", "precision": "2"})


@pytest.mark.parametrize("fill", ["x", "é", "界", "🌟"])
@pytest.mark.parametrize(
    "suffix, expected",
    [
        ("5d", {"width": "5", "type": "d"}),
        ("12.2f", {"width": "12", "precision": "2", "type": "f"}),
    ],
)
def test_extract_format_with_fill(fill, suffix, expected):
    assert extract_format(f"{fill}>{suffix}") == {
        "fill": fill,
        "align": ">",
        **expected,
    }


def test_dot_separated_fields():
    # this should just work and provide the named value
    res = parse("{hello.world}_{jojo.foo.baz}_{simple}", "a_b_c")
    assert res.named["hello.world"] == "a"
    assert res.named["jojo.foo.baz"] == "b"
    assert res.named["simple"] == "c"


def test_dict_style_fields():
    res = parse("{hello[world]}_{hello[foo][baz]}_{simple}", "a_b_c")
    assert res.named["hello"]["world"] == "a"
    assert res.named["hello"]["foo"]["baz"] == "b"
    assert res.named["simple"] == "c"


@pytest.mark.parametrize(
    "parent, child",
    [
        ("a", "a[b]"),
        ("a[b]", "a[b][c]"),
        ("[a]", "a[b][c]"),
        ("a[b]", "[a][b][c]"),
    ],
)
@pytest.mark.parametrize("reverse", [False, True])
def test_field_cannot_also_be_a_dictionary_parent(parent, child, reverse):
    left, right = (child, parent) if reverse else (parent, child)
    pattern = f"{{{left}}} {{{right}}}"
    with pytest.raises(ValueError, match="conflicts") as error:
        compile_pattern(pattern)
    assert f"'{parent}'" in str(error.value)
    assert f"'{child}'" in str(error.value)
    with pytest.raises(ValueError, match="conflicts"):
        parse(pattern, "first second")


def test_dictionary_siblings_keep_both_captures():
    result = parse("{a[b]} {a[c]}", "first second")
    assert result.named == {"a": {"b": "first", "c": "second"}}


@pytest.mark.parametrize(
    "name",
    ["a[", "a[]", "[]", "a]", "a[b]c", "a[b][", "a[b]]", "a[b[c]", "a[][c]", "a[b!r]"],
)
def test_invalid_dict_fields_fail_during_compilation(name):
    with pytest.raises(ValueError, match="bracket"):
        Parser("{" + name + ":d}")


@pytest.mark.parametrize("name", ["a[b][c]", "[a][b][c]"])
def test_dict_fields_keep_each_key(name):
    result = Parser("{" + name + ":d}").parse("42")
    assert result.named == {"a": {"b": {"c": 42}}}


@pytest.mark.parametrize("pattern", ["{a[b]!rc:d}", "{a[b]!s[c]}", "{a[b]!a!r}"])
def test_dict_field_cannot_continue_after_conversion(pattern):
    with pytest.raises(ValueError, match="conversion"):
        Parser(pattern)


def test_conversion_ends_dict_field_name():
    assert Parser("{a[b]!r:d}").parse("42").named == {"a": {"b": 42}}
    assert Parser("{a[b]!r}").parse("42").named == {"a": {"b": "42"}}


def test_dot_separated_fields_name_collisions():
    # this should just work and provide the named value
    res = parse("{a_.b}_{a__b}_{a._b}_{a___b}", "a_b_c_d")
    assert res.named["a_.b"] == "a"
    assert res.named["a__b"] == "b"
    assert res.named["a._b"] == "c"
    assert res.named["a___b"] == "d"


def test_invalid_groupnames_are_handled_gracefully():
    with pytest.raises(NotImplementedError):
        parse("{hello['world']}", "doesn't work")
