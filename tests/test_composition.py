"""Composition MVP: embed compiled parsers via extra_types (GitHub issue #7)."""

import copy
import pickle
from datetime import timedelta

import pytest

from formatparse import (
    ComposedType,
    ParseResult,
    compile,
    composed_type,
    findall,
    findall_iter,
    parse,
    search,
    with_pattern,
)


def test_composed_pickle_omits_local_converter_but_copy_keeps_it():
    @with_pattern("[0-9]+")
    def increment(text):
        return int(text) + 1

    converter = composed_type(compile("{n:d}", {"d": increment}))
    restored = pickle.loads(pickle.dumps(converter))
    assert restored("41")["n"] == 41
    assert converter("41")["n"] == 42
    assert copy.copy(converter)("41")["n"] == 42


def test_composed_log_line_nested_parse_result():
    ts = compile("{year:d}-{month:02d}-{day:02d}")
    log = compile(
        "{ts:Timestamp} [{level}] {msg}",
        extra_types={"Timestamp": composed_type(ts)},
    )
    r = log.parse("2024-01-15 [ERROR] oops")
    assert r is not None
    assert r.named["level"] == "ERROR"
    assert r.named["msg"] == "oops"
    inner = r.named["ts"]
    assert isinstance(inner, ParseResult)
    assert inner.named["year"] == 2024
    assert inner.named["month"] == 1
    assert inner.named["day"] == 15


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("evaluate", [False, True])
def test_composed_nested_repeats_inherit_case_sensitivity(api, evaluate):
    child = compile("{a:{x}ID{y}}|{a:{x}ID{y}}!")
    types = {"Child": composed_type(child)}

    def capture(row, case_sensitive):
        result = api(
            "{wrapped:Child}",
            row,
            extra_types=types,
            case_sensitive=case_sensitive,
            evaluate_result=evaluate,
        )
        if api in (findall, findall_iter):
            (result,) = result
        if not evaluate:
            result = result.evaluate_result()
        return result["wrapped"]["a"].named

    row = "oneidtwoIDthree|oneidtwoIDthree!"
    assert capture(row, True) == {"x": "oneidtwo", "y": "three"}
    assert capture(row, False) == {"x": "one", "y": "twoIDthree"}

    # Only the first delimiter differs in case. In strict mode this changes
    # the split point, so the two children no longer have equal values.
    mixed = "oneidtwoIDthree|oneIDtwoIDthree!"
    assert capture(mixed, False) == {"x": "one", "y": "twoIDthree"}
    with pytest.raises(ValueError, match="Composed sub-parser did not match"):
        capture(mixed, True)


def test_composed_type_exposes_pattern_and_group_count():
    ts = compile("{a:d}")
    c = composed_type(ts)
    assert isinstance(c, ComposedType)
    assert isinstance(c.pattern, str) and len(c.pattern) > 0
    assert isinstance(c.regex_group_count, int)
    assert c.regex_group_count >= 1


def test_wrong_regex_group_count_still_errors_at_parent_compile():
    ts = compile("{x:d}-{y:d}")
    good = composed_type(ts)

    class BadConverter:
        pattern = good.pattern
        regex_group_count = 0

        def __call__(self, text: str) -> None:
            return None

    with pytest.raises(ValueError, match="capturing groups"):
        compile("{z:Bad}", extra_types={"Bad": BadConverter()})


def test_composed_type_raises_when_child_does_not_match():
    """ComposedType raises when captured text does not satisfy the child parser."""
    child = compile("{month:02d}-{day:02d}")
    conv = composed_type(child)
    with pytest.raises(ValueError, match="did not match"):
        conv("2024-01-15")


def test_composed_type_via_search():
    ts = compile("{year:d}-{month:02d}-{day:02d}")
    extra = {"Timestamp": composed_type(ts)}
    result = search(
        "{ts:Timestamp} [{level}]",
        "prefix 2024-01-15 [ERROR] suffix",
        extra_types=extra,
    )
    assert result is not None
    assert result.named["level"] == "ERROR"
    inner = result.named["ts"]
    assert isinstance(inner, ParseResult)
    assert inner.named["year"] == 2024


def test_composed_type_via_findall():
    ts = compile("{year:d}-{month:02d}-{day:02d}")
    extra = {"Timestamp": composed_type(ts)}
    results = findall(
        "{ts:Timestamp} [{level}]",
        "2024-01-15 [ERROR] 2024-02-20 [WARN]",
        extra_types=extra,
    )
    assert len(results) == 2
    assert results[0].named["level"] == "ERROR"
    assert results[1].named["level"] == "WARN"
    assert results[0].named["ts"].named["month"] == 1
    assert results[1].named["ts"].named["month"] == 2


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("compose_datetime", [True, False])
@pytest.mark.parametrize("restored", [False, True])
@pytest.mark.parametrize("embed_regex", [False, True])
def test_composed_type_at_global_offset_boundary(
    api, compose_datetime, restored, embed_regex
):
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + "42"
    if compose_datetime:
        pattern = "{event:Child}{id:2.3d}"
        child = compile("{dt:tg}")
    else:
        pattern = "{dt:tg}{code:Child}"
        child = compile("{id:+2.2d}")

    if restored:
        child = pickle.loads(pickle.dumps(child))
    if embed_regex:
        converter = with_pattern(
            child.regex_subpattern, child.regex_capturing_group_count
        )(lambda value: child.parse(value))
    else:
        converter = composed_type(child)
    matches = api(pattern, text, extra_types={"Child": converter})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    if compose_datetime:
        datetime_fields = result.named["event"]
        number_fields = result
    else:
        datetime_fields = result
        number_fields = result.named["code"]
    assert datetime_fields.named["dt"].utcoffset() == timedelta(hours=1)
    assert number_fields.named["id"] == 42


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize(
    "wrapper, extra_groups",
    [
        ("{}", 0),
        ("(?:{})", 0),
        ("(?i:{})", 0),
        ("(?:{})(?=42)", 0),
        ("(?:{})?", 0),
        ("(?>{}(?=42))", 0),
        ("(?:{}(?=(42)))", 1),
    ],
)
@pytest.mark.parametrize("prefix", ["", "on "])
def test_raw_regex_subpattern_before_bounded_field(api, wrapper, extra_groups, prefix):
    child = compile(prefix + "{dt:tg}")
    converter = with_pattern(
        wrapper.format(child.regex_subpattern),
        child.regex_capturing_group_count + extra_groups,
    )(lambda value: child.parse(value))
    stamp = prefix + "20/1/1972 10:21:36 AM +01:00"
    text = stamp + "42"
    matches = api("{wrapped:Child}{:2.2d}", text, extra_types={"Child": converter})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["wrapped"] == (0, len(stamp))
    assert result.named["wrapped"].named["dt"].utcoffset() == timedelta(hours=1)
    assert result.fixed == (42,)


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("separator", ["", " "])
def test_copied_datetime_subpattern_with_optional_padding(api, separator):
    child = compile("{dt:tg} ")
    converter = with_pattern(
        str(child.regex_subpattern), child.regex_capturing_group_count
    )(lambda value: child.parse(value))
    stamp = "20/1/1972 10:21:36 AM +01:00" + separator
    matches = api("{sub:Child}{id:2.2d}", stamp + "42", extra_types={"Child": converter})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.spans["sub"] == (0, len(stamp))
    assert result.named["sub"].named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == 42


def test_raw_regex_subpattern_before_a_lazy_backreference():
    child = compile("{dt:tg}")
    wrapped = with_pattern(
        "(?i:" + child.regex_subpattern + ")(?=(4))",
        child.regex_capturing_group_count + 1,
    )(lambda value: child.parse(value))
    code = with_pattern(r"(?P<digits>[0-9]{1,2}?)\k<digits>", 1)(lambda value: value)
    text = "20/1/1972 10:21:36 AM +01:004444"
    result = search(
        "{wrapped:Child}{:Code}", text, extra_types={"Child": wrapped, "Code": code}
    )
    assert result is not None
    assert result.span == (0, len(text))
    assert result.named["wrapped"].named["dt"].utcoffset() == timedelta(hours=1)
    assert result.fixed == ("4444",)


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("wrapper", ["{}", "(?:{})"])
def test_raw_regex_subpattern_moves_its_offset_guard_past_the_parent_field(api, wrapper):
    code = with_pattern(r"(?=42)[0-9]{2,4}")(lambda text: text)
    child = compile("{dt:tg}{id:Code}", extra_types={"Code": code})
    converter = with_pattern(
        wrapper.format(child.regex_subpattern), child.regex_capturing_group_count
    )(lambda value: child.parse(value))
    pattern = "{sub:Child}{seq:2.2d}"
    text = "20/1/1972 10:21:36 AM +01:00424357"
    matches = api(pattern, text, extra_types={"Child": converter})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.named["sub"].named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["sub"].named["id"] == "4243"
    assert result.named["seq"] == 57
    assert search(pattern, text + ".5", extra_types={"Child": converter}) is None


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("wrapper", ["{}", "(?:{})", "(?:{})?", "(?:(?:{})?)?"])
@pytest.mark.parametrize("field, expected", [("2.2d", 42), ("2.2", "42")])
def test_copied_fixed_width_child_before_parent_digits(api, wrapper, field, expected):
    child = compile("{dt:tg}{code:" + field + "}")
    converter = with_pattern(
        wrapper.format(str(child.regex_subpattern)), child.regex_capturing_group_count
    )(lambda value: child.parse(value))
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + "4257"
    matches = api("{child:Child}{:2.2d}", text, extra_types={"Child": converter})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["child"] == (0, len(stamp) + 2)
    assert result.named["child"].named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["child"].named["code"] == expected
    assert result.fixed == (57,)


@pytest.mark.parametrize("child_format", ["{dt:tg}", "{dt:tg}{code:2.2d}"])
def test_optional_datetime_child_can_be_absent(child_format):
    child = compile(child_format)
    converter = with_pattern(
        "(?:" + child.regex_subpattern + ")?", child.regex_capturing_group_count
    )(lambda value: child.parse(value) if value else None)
    result = parse("{sub:Child}{seq:2.2d}", "57", extra_types={"Child": converter})
    assert result is not None
    assert result.named == {"sub": None, "seq": 57}


@pytest.mark.parametrize("api", [search, findall, findall_iter])
@pytest.mark.parametrize("padding", ["", " ", "  "])
@pytest.mark.parametrize("nested", [False, True])
def test_composed_offset_guard_precedes_child_padding(api, padding, nested):
    code = with_pattern(r"(?=42)[0-9]{2,4}")(lambda text: text)
    child = compile("{value:Code} ", extra_types={"Code": code})
    if nested:
        child = compile("{inner:Inner}", extra_types={"Inner": composed_type(child)})
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + "4243" + padding
    pattern = "{dt:tg}{child:Child}"
    extra = {"Child": composed_type(child)}
    matches = api(pattern, text + ("5555" if padding else ""), extra_types=extra)
    (result,) = [matches] if api is search else matches
    assert result is not None
    assert result.span == (0, len(text))
    assert result.spans["child"] == (len(stamp), len(text))
    value = result.named["child"]
    if nested:
        value = value.named["inner"]
    assert value.span == (0, 4 + len(padding))
    assert value.named["value"] == "4243"
    assert search(pattern, stamp + "42435", extra_types=extra) is None


@pytest.mark.parametrize("field", ["Code", "4.4d"])
def test_raw_regex_subpattern_can_move_an_already_relocated_offset_guard(field):
    code = with_pattern(r"(?=42)[0-9]{2,4}")(lambda text: text)
    child = compile("{dt:tg}{id:" + field + "}", extra_types={"Code": code})
    raw_child = with_pattern(
        str(child.regex_subpattern), child.regex_capturing_group_count
    )(lambda value: child.parse(value))
    middle = compile("{sub:Child}{seq:2.2d}", extra_types={"Child": raw_child})
    raw_middle = with_pattern(
        "(?:" + middle.regex_subpattern + ")", middle.regex_capturing_group_count
    )(lambda value: middle.parse(value))
    text = "20/1/1972 10:21:36 AM +01:0042435719"
    result = search("{wrapped:Middle}{:2.2d}", text, extra_types={"Middle": raw_middle})
    assert result is not None
    assert result.span == (0, len(text))
    assert result.fixed == (19,)
    assert result.named["wrapped"].named["seq"] == 57


def test_composed_type_offset_context_preserves_child_custom_types():
    inner = compile(
        "{label:Code} {dt:tg}",
        extra_types={"Code": with_pattern(r"[A-Z]+")(lambda text: text.lower())},
    )
    child = compile("{inner:Child}", extra_types={"Child": composed_type(inner)})
    parser = compile(
        "{event:Child}{id:2.2d} {tail:Code}",
        extra_types={
            "Child": composed_type(child),
            "Code": with_pattern(r"[a-z]+")(lambda text: text.upper()),
        },
    )
    result = parser.parse("LOG 20/1/1972 10:21:36 AM +01:0042 end")
    assert result is not None
    event = result.named["event"].named["inner"]
    assert event.named["label"] == "log"
    assert event.named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == 42
    assert result.named["tail"] == "END"


def test_composed_type_offset_guard_tracks_the_parent_end():
    code = with_pattern(r"(?P<digits>[0-9]{1,2}?)\k<digits>", 1)(lambda text: text)
    stamp = "20/1/1972 10:21:36 AM +01:00"
    timestamp = composed_type(compile("{dt:tg}"))
    result = search(
        "{dt:Timestamp}{:Code}",
        stamp + "4444",
        extra_types={"Timestamp": timestamp, "Code": code},
    )
    assert result is not None
    assert result.span == (0, len(stamp) + 4)
    assert result.fixed == ("4444",)
    assert result.named["dt"].named["dt"].utcoffset() == timedelta(hours=1)

    child = composed_type(compile("{dt:tg}{id:Code}", extra_types={"Code": code}))
    result = parse("{event:Event}{:l}", stamp + "4444END", extra_types={"Event": child})
    assert result is not None
    assert result.fixed == ("END",)
    assert result.named["event"].named["id"] == "4444"


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
@pytest.mark.parametrize("separator", ["", " "])
@pytest.mark.parametrize(
    "child_format, format_pattern",
    [
        ("{value:Code} ", "{dt:tg}{child:Child}{id:2.2d}"),
        ("{dt:tg}{value:Code} ", "{child:Child}{id:2.2d}"),
    ],
)
def test_global_offset_through_composed_optional_whitespace(
    api, separator, child_format, format_pattern
):
    code = with_pattern(r"(?=42)[0-9]{4}")(lambda text: text)
    child = composed_type(compile(child_format, extra_types={"Code": code}))
    stamp = "20/1/1972 10:21:36 AM +01:00"
    text = stamp + "4243" + separator + "57"
    matches = api(format_pattern, text, extra_types={"Child": child})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.span == (0, len(text))
    child_result = result.named["child"]
    dt = child_result.named["dt"] if "dt" in child_result.named else result.named["dt"]
    assert dt.utcoffset() == timedelta(hours=1)
    assert child_result.named["value"] == "4243"
    assert result.named["id"] == 57


@pytest.mark.parametrize("api", [parse, search, findall, findall_iter])
def test_composed_type_uses_its_own_cached_offset_boundary(api):
    child = compile("{dt:tg}")
    plain = with_pattern(
        str(child.regex_subpattern), child.regex_capturing_group_count
    )(lambda text: child.parse(text))
    # Each API gets a distinct parser, warmed by a regex-only converter.
    prefix = f"{api.__name__} "
    pattern = prefix + "{stamp:Event}{id:2.2d}"
    stamp = prefix + "20/1/1972 10:21:36 AM +01:00"
    assert (
        compile(pattern, extra_types={"Event": plain}).parse(stamp + " 42") is not None
    )

    matches = api(pattern, stamp + "42", extra_types={"Event": composed_type(child)})
    (result,) = [matches] if api in (parse, search) else matches
    assert result is not None
    assert result.named["stamp"].named["dt"].utcoffset() == timedelta(hours=1)
    assert result.named["id"] == 42

    # A warm composed entry must not change the regex of the plain converter either.
    cached_plain = compile(pattern, extra_types={"Event": plain})
    fresh_plain = compile(
        pattern.replace(":Event", ":PlainEvent"), extra_types={"PlainEvent": plain}
    )
    assert cached_plain.regex_subpattern == fresh_plain.regex_subpattern


def test_composed_type_cache_distinguishes_child_sources_with_equal_regexes():
    leaf = compile("{dt:tg}")
    plain = with_pattern(str(leaf.regex_subpattern), leaf.regex_capturing_group_count)(
        lambda text: leaf.parse(text)
    )
    plain_child = compile("{stamp:Leaf}", extra_types={"Leaf": plain})
    composed_child = compile("{stamp:Leaf}", extra_types={"Leaf": composed_type(leaf)})
    assert plain_child.regex_subpattern == composed_child.regex_subpattern

    pattern = "{event:Event}{id:2.2d}"
    stamp = "20/1/1972 10:21:36 AM +01:00"
    warm = compile(pattern, extra_types={"Event": composed_type(plain_child)})
    assert warm.parse(stamp + " 42") is not None
    result = parse(
        pattern, stamp + "42", extra_types={"Event": composed_type(composed_child)}
    )
    assert result is not None
    assert result.named["event"].named["stamp"].named["dt"].utcoffset() == timedelta(
        hours=1
    )
    assert result.named["id"] == 42
