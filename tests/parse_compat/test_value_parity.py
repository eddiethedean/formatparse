"""Regression cases for numeric, timezone and deferred conversion in parse 1.22.4."""

import gc
import math
import weakref
from datetime import date, datetime, time, timedelta
from decimal import Decimal, InvalidOperation, localcontext

import pytest

import formatparse as fp

SCAN_APIS = [
    "search",
    "compiled.search",
    "findall",
    "findall_iter",
    "compiled.findall_iter",
]

APIS = [
    "parse",
    "search",
    "findall",
    "findall_iter",
    "parse_batch",
    "compiled.parse",
    "compiled.search",
    "compiled.findall_iter",
]


def match(api, pattern, text, *, extra_types=None, deferred=False):
    if api.startswith("compiled."):
        api = api.split(".")[1]
        parser = fp.compile(pattern, extra_types=extra_types)
        result = getattr(parser, api)(text, evaluate_result=not deferred)
    else:
        value = [text] if api == "parse_batch" else text
        result = getattr(fp, api)(
            pattern, value, extra_types=extra_types, evaluate_result=not deferred
        )
    if api in ("findall", "findall_iter", "parse_batch"):
        (result,) = result
    assert result is not None
    return result


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("deferred", [False, True])
def test_decimal_preserves_input_digits_and_scale(api, deferred):
    number = "9007199254740993.001200"
    with localcontext() as context:
        context.prec = 4
        result = match(
            api, "雪{amount:F}|{:f}", "雪" + number + "|1.5", deferred=deferred
        )
        if deferred:
            result = result.evaluate_result()
    assert isinstance(result["amount"], Decimal)
    assert result["amount"].as_tuple() == Decimal(number).as_tuple()
    assert result.spans["amount"] == (1, 1 + len(number))
    assert isinstance(result[0], float)


@pytest.mark.parametrize(
    "text", ["-0.000", "+.025", "1.234e-500", "nan", "-inf", "+INF"]
)
def test_decimal_signed_and_special_values(text):
    value = fp.parse("{:F}", text)[0]
    assert isinstance(value, Decimal)
    assert value.as_tuple() == Decimal(text).as_tuple()


def test_fixed_point_special_values():
    assert math.isnan(fp.parse("{:f}", "nan")[0])
    assert fp.parse("{:f}", "-INF")[0] == -math.inf
    assert fp.parse("{:.0F}", "9007199254740993")[0] == Decimal(9007199254740993)


def test_decimal_formatting_precision_does_not_round_the_input():
    value = fp.parse("{:.2F}", " 1.234500")[0]
    assert value.as_tuple() == Decimal("1.234500").as_tuple()


def test_decimal_type_is_distinct_for_converters_and_validation():
    result = fp.parse("{:F}|{:f}", "2.00|3.5", extra_types={"F": str})
    assert result.fixed == ("2.00", 3.5)
    with pytest.raises(fp.RepeatedNameError):
        fp.compile("{x:F}/{x:f}")
    parsed = fp.BidirectionalPattern("{amount:.2F}").parse("9007199254740993.10")
    assert parsed.validate() == (True, [])
    assert parsed.format() == "9007199254740993.10"
    parsed.named["amount"] = "invalid"
    assert not parsed.validate()[0]


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("deferred", [False, True])
def test_time_offset_and_fraction(api, deferred):
    text = "12:34:56.012300-04:30"
    result = match(api, "{:%H:%M:%S.%f%z}", text, deferred=deferred)
    if deferred:
        result = result.evaluate_result()
    expected = datetime.strptime(text, "%H:%M:%S.%f%z").timetz()
    assert result[0] == expected
    assert result[0].utcoffset() == expected.utcoffset()


@pytest.mark.parametrize(
    "offset", ["+0530", "-0430", "+00:00", "+0000", "Z", "+01:02:03"]
)
def test_time_only_timezone(offset):
    text = "12:30" + offset
    expected = datetime.strptime(text, "%H:%M%z").timetz()
    assert fp.parse("{:%H:%M%z}", text)[0] == expected


def test_time_without_offset_stays_naive():
    assert fp.parse("{:%H:%M}", "12:30")[0] == time(12, 30)


def test_repeated_time_directive_preserves_offset_in_fallback():
    text = "12 12:30 +05:30"
    clock = fp.parse("{:%H %H:%M %z}", text)[0]
    assert clock.utcoffset() == timedelta(hours=5, minutes=30)


def test_merged_time_fragments_keep_offset():
    result = fp.parse("{t:%H}:{t:%M} {t:%z}", "12:30 -0430", evaluate_result=False)
    assert result.evaluate_result()["t"].utcoffset() == -timedelta(hours=4, minutes=30)


@pytest.mark.parametrize(
    ("pattern", "stamp"),
    [
        ("{:tt}", "12:00 "),
        ("{:ti}", "2024-01-01T12:00"),
        ("{:te}", "Mon, 01 Jan 2024 12:00:00 "),
        ("{:th}", "01/Jan/2024:12:00:00 "),
        ("{:ta}", "01/01/2024 12:00 "),
    ],
)
@pytest.mark.parametrize("zone", ["+01:60", "-0199", "+24:00", "-2400"])
def test_invalid_offset_components(pattern, stamp, zone):
    with pytest.raises(ValueError, match="timezone (minute|hour)"):
        fp.parse(pattern, stamp + zone)


@pytest.mark.parametrize("zone", ["+160", "-1:99"])
def test_invalid_short_offset(zone):
    with pytest.raises(ValueError, match="timezone minute"):
        fp.parse("{:tt}", "12:00 " + zone)


def test_offset_limits_and_deferred_validation():
    assert fp.parse("{:tt}", "12:00 -2359")[0].utcoffset() == -timedelta(
        hours=23, minutes=59
    )
    assert fp.parse("{:tg}", "1/1/2024 12:00 +23:59")[0].utcoffset() == timedelta(
        hours=23, minutes=59
    )
    with pytest.raises(ValueError, match="timezone hour"):
        fp.parse("{:tg}", "1/1/2024 12:00 +24:00")
    raw = fp.parse("{:ti}", "2024-01-01T12:00+01:60", evaluate_result=False)
    with pytest.raises(ValueError, match="timezone minute"):
        raw.evaluate_result()


@pytest.mark.parametrize("api", APIS)
def test_deferred_converters_are_specific_to_each_call(api):
    calls = []

    @fp.with_pattern(r"([a-z]+)", regex_group_count=1)
    def upper(value):
        calls.append(value)
        return value.upper()

    @fp.with_pattern(r"([a-z]+)", regex_group_count=1)
    def reverse(value):
        return value[::-1]

    types = {"Word": upper, "d": lambda text: int(text) + 1}
    pattern = "雪{word:Word}|{:d}"
    first = match(api, pattern, "雪abc|3", extra_types=types, deferred=True)
    types["Word"] = reverse
    second = match(api, pattern, "雪abc|3", extra_types=types, deferred=True)
    assert calls == []
    assert second.evaluate_result()["word"] == "cba"
    result = first.evaluate_result(extra_types={"d": int})
    assert result["word"] == "ABC"
    assert result[0] == 3
    assert result.spans == {"word": (1, 4), 0: (5, 6)}
    assert first.evaluate_result()[0] == 4
    assert calls == ["abc", "abc"]


def test_deferred_conversion_error_occurs_at_evaluation():
    def fail(value):
        raise ValueError("bad token")

    raw = fp.parse(
        "{:Token}", "abc", extra_types={"Token": fail}, evaluate_result=False
    )
    with pytest.raises(ValueError, match="bad token"):
        raw.evaluate_result()
    assert raw.evaluate_result(extra_types={"Token": str.upper})[0] == "ABC"


@pytest.mark.parametrize("kind", ["f", "F"])
@pytest.mark.parametrize("bounds", [(0, 1), (0, None), (None, 1)])
def test_nan_cannot_pass_range_validation(kind, bounds):
    with localcontext() as context:
        context.traps[InvalidOperation] = False
        with pytest.raises(fp.ValidationError, match="NaN"):
            fp.parse("{n:" + kind + "}", "nan", validators={"n": fp.in_range(*bounds)})


@pytest.mark.parametrize("bounds", [(0, 10), (0, None), (None, 10)])
def test_in_range_rejects_signaling_nan(bounds):
    with localcontext() as context:
        context.traps[InvalidOperation] = True
        with pytest.raises(fp.ValidationError, match="NaN"):
            fp.in_range(*bounds)(Decimal("sNaN"))


@pytest.mark.parametrize("month,code", [("Mar", "%b"), ("March", "%B")])
def test_named_month_with_offset_keeps_date(month, code):
    value = fp.parse("{:" + code + " %z}", month + " +0530")[0]
    assert isinstance(value, datetime)
    assert value.month == 3
    assert value.utcoffset() == timedelta(hours=5, minutes=30)


def test_escaped_offset_is_literal():
    assert fp.parse("{:%Y-%m-%d %%z}", "2024-01-01 %z")[0] == date(2024, 1, 1)


@pytest.mark.parametrize("api", ["findall", "findall_iter", "parse_batch"])
def test_deferred_converter_cycles_are_collectible(api):
    class Converter:
        def __call__(self, text):
            return text.upper()

    def collect_matches(converter):
        text = ["abc"] * 10 if api == "parse_batch" else "abc " * 10
        return list(
            getattr(fp, api)(
                "{:CycleWord}",
                text,
                extra_types={"CycleWord": converter},
                evaluate_result=False,
            )
        )

    converter = Converter()
    ref = weakref.ref(converter)
    converter.matches = collect_matches(converter)
    assert len(converter.matches) == 10
    assert converter.matches[0].evaluate_result()[0] == "ABC"
    del converter
    # PyPy can release temporary extension references in a later GC pass.
    for _ in range(5):
        gc.collect()
        if ref() is None:
            break
    assert ref() is None


@pytest.mark.parametrize("api", ["findall", "findall_iter"])
@pytest.mark.parametrize("value", ["inf", "-inf"])
def test_repeated_infinities_in_scans(api, value):
    pattern = "{x:f}|{x:f}"
    assert match(api, pattern, value + "|" + value)["x"] == float(value)
    assert list(getattr(fp, api)(pattern, "inf|-inf")) == []


def test_decimal_findall_preserves_results_and_scale():
    empty = fp.findall("{n:F}", "")
    assert isinstance(empty, fp.Results)
    assert empty.to_list() == []
    results = fp.findall("{n:F}", "雪9007199254740993.0100|1.20")
    assert isinstance(results, fp.Results)
    assert len(results) == 2
    assert results[0]["n"].as_tuple() == Decimal("9007199254740993.0100").as_tuple()
    assert results[0].spans["n"] == (1, 22)
    assert results.to_list()[-1]["n"].as_tuple() == Decimal("1.20").as_tuple()


def test_repeated_decimal_scans_compare_exact_values():
    results = fp.findall(
        "{x:F}|{x:F}", "1.0|1.00;9007199254740992.0|9007199254740993.0"
    )
    assert isinstance(results, fp.Results)
    assert [item["x"] for item in results] == [Decimal("1.0")]


@pytest.mark.parametrize("deferred", [False, True])
def test_optional_decimal_mismatch_never_calls_converter(deferred):
    def fail(text):
        raise AssertionError(f"converted rejected capture {text}")

    parser = fp.compile("{prefix?}:{word:Word}:{x:F}|{x:F}", {"Word": fail})
    for pair in ["1.0|2.0", "9007199254740992.0|9007199254740993.0"]:
        assert parser.parse("a:hello:" + pair, evaluate_result=not deferred) is None


@pytest.mark.parametrize("week", ["%U", "%W"])
def test_week_and_weekday_keep_date_with_zone(week):
    pattern = week + " %w %z"
    year = datetime.now().astimezone().year
    expected = datetime.strptime(f"10 1 +0530 {year}", f"{week} %w %z %Y")
    assert fp.parse("{:" + pattern + "}", "10 1 +0530")[0] == expected


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("first,second", [("1.0", "1.00"), ("-0.00", "0.0")])
def test_repeated_decimal_representation(api, first, second):
    for deferred in (False, True):
        result = match(api, "{x:F}|{x:F}", first + "|" + second, deferred=deferred)
        if deferred:
            result = result.evaluate_result()
        assert result["x"].as_tuple() == Decimal(first).as_tuple()


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("text", ["-inf", "-1.25"])
def test_explicit_sign_keeps_negative_input(api, text):
    result = match(api, "{:+f}", text)
    assert result[0] == float(text)
    assert result.spans[0] == (0, len(text))


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize(
    "pattern, magnitude",
    [
        ("{x:+d}", 10),
        ("{x:+.2f}", 1.25),
        ("{x:+n}", 1234),
        ("{x:+e}", 1.25),
        ("{x:+g}", 1.25),
        ("{x:+%}", 0.125),
    ],
)
def test_plus_flag_preserves_sign_and_span(api, pattern, magnitude):
    for value in (-magnitude, magnitude):
        text = pattern.format(x=value)
        result = match(api, pattern, text)
        assert result["x"] == value
        assert result.span == result.spans["x"] == (0, len(text))

    unsigned = pattern.format(x=magnitude).removeprefix("+")
    assert match(api, pattern, unsigned)["x"] == magnitude


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize(
    "text, expected",
    [
        ("1234", 1234),
        ("123456", 123456),
        ("+123456", 123456),
        ("-123456", -123456),
        ("1,234,567", 1234567),
        ("1.234.567", 1234567),
    ],
)
def test_n_matches_one_complete_number(api, text, expected):
    result = match(api, "{x:n}", text)
    assert isinstance(result["x"], int)
    assert result["x"] == expected
    assert result.span == result.spans["x"] == (0, len(text))


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("text", ["-1,234", "-1.234"])
def test_plus_flag_preserves_grouped_number(api, text):
    result = match(api, "{x:+n}", text)
    assert result["x"] == -1234
    assert result.span == result.spans["x"] == (0, len(text))


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("pattern", ["{x:+e}", "{x:+g}"])
def test_plus_flag_preserves_nan_span(api, pattern):
    for text in (pattern.format(x=math.nan), "-NAN", "nan"):
        result = match(api, pattern, text)
        assert math.isnan(result["x"])
        assert result.span == result.spans["x"] == (0, len(text))


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("kind", ["f", "F"])
def test_repeated_nan(api, kind):
    pattern = "{x:" + kind + "}|{x:" + kind + "}"
    for deferred in (False, True):
        result = match(api, pattern, "nan|nan", deferred=deferred)
        if deferred:
            result = result.evaluate_result()
        assert math.isnan(result["x"])
    assert fp.parse(pattern, "nan|inf") is None
    assert fp.parse(pattern, "-nan|nan") is None


def test_repeated_nan_in_optional_and_bracketed_fields():
    assert fp.parse("{p?}/{x:F}|{x:F}", "a/nan|nan")["x"].is_nan()
    assert math.isnan(fp.parse("{d[x]:f}|{d[x]:f}", "nan|nan")["d"]["x"])


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("kind", ["f", "F"])
@pytest.mark.parametrize("deferred", [False, True])
def test_rejected_pair_does_not_hide_later_match(api, kind, deferred):
    pattern = "{x:" + kind + "}|{x:" + kind + "}"
    raw = match(api, pattern, "雪nan|1.0|1.0", deferred=deferred)
    assert raw.span == (5, 12)
    result = raw.evaluate_result() if deferred else raw
    assert result["x"] == 1
    assert result.spans["x"] == (5, 8)
    assert result.spans_for("x") == [(5, 8), (9, 12)]


@pytest.mark.parametrize("api", ["findall", "findall_iter"])
def test_retry_after_rejection_preserves_limits_and_unicode(api):
    pattern = "{x:F}|{x:F}"
    text = "雪inf|1.0|1.0|1.0 雪2.0|2.0"
    for extra in [None, {"F": Decimal}]:
        results = getattr(fp, api)(pattern, text, extra_types=extra, max_matches=2)
        assert [(item["x"], item.span) for item in results] == [
            (1, (5, 12)),
            (2, (18, 25)),
        ]
    assert len(list(getattr(fp, api)(pattern, text, max_matches=1))) == 1
    assert [m.span for m in getattr(fp, api)("", "雪a")] == [(0, 0), (1, 1), (2, 2)]


def test_repeated_float_scan_distinguishes_values_near_zero():
    pattern = "{x:f}|{x:f}"
    text = "0.0|0.00000000000000001"
    assert fp.search(pattern, text) is None
    assert list(fp.findall(pattern, text)) == []
    assert list(fp.findall_iter(pattern, text)) == []


def test_decimal_inclusive_range_uses_decimal_bounds():
    from decimal import FloatOperation

    with localcontext() as ctx:
        ctx.traps[FloatOperation] = True
        for bounds in [(0.1, 0.3), (Decimal("0.1"), Decimal("0.3"))]:
            validators = {"x": fp.in_range(*bounds)}
            for value in ["0.1", "0.2", "0.3"]:
                assert fp.parse("{x:F}", value, validators=validators)["x"] == Decimal(
                    value
                )
                validators["x"](float(value))
            for value in ["0.09999999999999999999", "0.30000000000000000001"]:
                with pytest.raises(fp.ValidationError):
                    fp.parse("{x:F}", value, validators=validators)


@pytest.mark.parametrize(
    "value", ["1.0e+2", "1.", "-0.", "inf", "-inf", "nan", "-nan", "1.2500"]
)
def test_bidirectional_decimal_formats_parseable_values(value):
    pattern = fp.BidirectionalPattern("{n:F}|{:+F}")
    result = pattern.parse(value + "|" + value)
    rendered = result.format()
    reparsed = pattern.parse(rendered, case_sensitive=True)
    assert reparsed is not None
    for actual in (reparsed.named["n"], reparsed.fixed[0]):
        expected = Decimal(value)
        assert actual.is_signed() == expected.is_signed()
        assert actual.is_nan() if expected.is_nan() else actual == expected


def test_bidirectional_decimal_respects_scale_and_explicit_precision():
    pattern = fp.BidirectionalPattern("{:F}|{:.0F}|{:.2F}")
    assert pattern.parse("1.0000|1|1.00").format() == "1.0000|1|1.00"


@pytest.mark.parametrize("kind", ["Custom", "f", "F"])
@pytest.mark.parametrize("name", ["x", "data[x]"])
@pytest.mark.parametrize("nan", [float("nan"), Decimal("NaN")])
def test_converter_nan_does_not_make_different_inputs_equal(kind, name, nan):
    field = "{" + name + ":" + kind + "}"
    pattern = field + "|" + field
    extra = {kind: lambda _: nan}
    assert fp.parse(pattern, "1.0|2.0", extra_types=extra) is None
    assert list(fp.findall(pattern, "1.0|2.0", extra_types=extra)) == []
    raw = fp.parse(pattern, "1.0|2.0", extra_types=extra, evaluate_result=False)
    if name == "x":
        with pytest.raises(ValueError, match="Repeated name"):
            raw.evaluate_result()
    else:
        assert raw.evaluate_result() is None


@pytest.mark.parametrize(
    "fmt,text",
    [
        ("%U %w %z", "10 1 +0530"),
        ("%W %w %z", "10 1 -0430"),
        ("%Y %j %z", "2024 100 +0530"),
        ("%m-%d %z", "02-03 +0200"),
        ("%I:%M %p %z", "01:28 PM +0530"),
    ],
)
def test_repeated_zone_preserves_other_directives(fmt, text):
    expected = fp.parse("{:" + fmt + "}", text)[0]
    repeated = fp.parse("{:" + fmt + " %z}", text + " " + text.split()[-1])[0]
    assert repeated == expected
    assert repeated.utcoffset() == expected.utcoffset()


def test_repeated_hour_keeps_inferred_year_and_zone():
    result = fp.parse("{:%H %H %m-%d %z}", "08 09 02-03 +0530")[0]
    assert result.hour == 9
    assert result.year == datetime.now().astimezone().year
    assert result.utcoffset() == timedelta(hours=5, minutes=30)


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize(
    "kind,text,expected", [("d", "1|2|2", 2), ("w", "no|yes|yes", "yes")]
)
def test_rejected_builtin_pair_retries_overlapping_match(api, kind, text, expected):
    field = "{x:" + kind + "}"
    for deferred in (False, True):
        raw = match(api, field + "|" + field, "雪" + text, deferred=deferred)
        assert raw.span == (text.index("|") + 2, len(text) + 1)
        result = raw.evaluate_result() if deferred else raw
        assert result["x"] == expected


@pytest.mark.parametrize("api", SCAN_APIS)
def test_rejected_custom_pair_retries_with_converter(api):
    result = match(
        api, "{x:Word}|{x:Word}", "no|yes|YES", extra_types={"Word": str.lower}
    )
    assert result.span == (3, 10)
    assert result["x"] == "yes"


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("text", ["1|1.0", "1.0|1", "0|-0.0"])
def test_general_number_scan_compares_int_and_float(api, text):
    for deferred in (False, True):
        raw = match(api, "{x:g}|{x:g}", text, deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result.span == (0, len(text))
        assert type(result["x"]) is (float if "." in text.split("|")[0] else int)


def test_mixed_number_comparison_does_not_round_large_integers():
    pattern = "a{x:g}|{x:g}"
    text = "a9007199254740993|9007199254740992.0"
    assert fp.search(pattern, text) is None
    assert list(fp.findall(pattern, text)) == []
    # A deferred candidate remains available to an explicit override, but
    # default evaluation must reject the inexact equality.
    for api in SCAN_APIS:
        raw = match(api, pattern, text, deferred=True)
        assert raw.evaluate_result() is None
        assert raw.evaluate_result(extra_types={"g": float})["x"] == 9007199254740992.0


@pytest.mark.parametrize("kind", ["f", "F"])
@pytest.mark.parametrize("api", SCAN_APIS)
def test_long_rejected_number_keeps_valid_suffix_and_next_pair(api, kind):
    pattern = "{x:" + kind + "}|{x:" + kind + "}"
    digits = "1" * 1024
    for tail, start in [("0002.0|2.0", 1024), (".0|2.0|2.0", 1027)]:
        text = digits + tail
        result = match(api, pattern, text)
        assert result.span == (start, len(text))
        assert result["x"] == 2


@pytest.mark.parametrize("api", SCAN_APIS)
def test_decimal_suffix_with_unicode_digits(api):
    text = "12.0|٠٠٠٢.٠"
    result = match(api, "{x:F}|{x:F}", text)
    assert result.span == (1, len(text))
    assert result["x"] == Decimal("2.0")


@pytest.mark.parametrize("spec", ["8F", ">8F", "+8F", "<8F", "^8F", "08F", "08.2F"])
@pytest.mark.parametrize("value", ["1.2", "1.0e+2", "-0.", "inf", "-inf", "nan"])
def test_padded_decimal_roundtrip(spec, value):
    pattern = fp.BidirectionalPattern("{n:" + spec + "}")
    rendered = pattern.parse(value).format()
    assert len(rendered) == 8
    reparsed = pattern.parse(rendered, case_sensitive=True)
    assert reparsed is not None
    actual = reparsed.named["n"]
    expected = Decimal(value)
    assert actual.is_signed() == expected.is_signed()
    assert actual.is_nan() if expected.is_nan() else actual == expected


@pytest.mark.parametrize("fmt", ["%c %c", "%x %c", "%X %c", "%x %X %c", "%c %c %z"])
def test_locale_directives_keep_internal_spaces(fmt):
    from datetime import timezone

    zone = timezone(timedelta(hours=5, minutes=30)) if "%z" in fmt else None
    first = datetime(2023, 2, 3, 4, 5, 6, tzinfo=zone)
    last = datetime(2024, 1, 1, 12, 34, 56, tzinfo=zone)
    prefix, suffix = fmt.rsplit("%c", 1)
    text = first.strftime(prefix) + last.strftime("%c" + suffix)
    assert fp.parse("{:" + fmt + "}", text)[0] == last


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize(
    "kind,text,converter,expected",
    [
        ("w", "a|A", str.lower, "a"),
        ("d", "1|2", lambda _: 0, 0),
        ("F", "1.1|1.2", lambda n: int(Decimal(n)), 1),
        ("f", "1.1|1.2", lambda n: int(float(n)), 1),
    ],
)
def test_deferred_scan_keeps_candidate_for_late_override(
    api, kind, text, converter, expected
):
    field = "{x:" + kind + "}"
    raw = match(api, field + "|" + field, text, deferred=True)
    assert raw.evaluate_result(extra_types={kind: converter})["x"] == expected
    assert raw.evaluate_result() is None
    assert raw.evaluate_result(extra_types={kind: converter})["x"] == expected


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("kind", ["w", "Word"])
def test_deferred_converter_retries_original_scan(api, kind):
    calls = []

    def lower(s):
        calls.append(s)
        return s.lower()

    field = "{x:" + kind + "}"
    raw = match(
        api,
        field + "|" + field,
        "雪no|yes|YES",
        extra_types={kind: lower},
        deferred=True,
    )
    assert calls == []
    result = raw.evaluate_result()
    assert result.span == (4, 11)
    assert result.spans["x"] == (4, 7)
    assert result.spans_for("x") == [(4, 7), (8, 11)]
    assert result["x"] == "yes"
    assert raw.evaluate_result(extra_types={kind: str}) is None
    assert raw.evaluate_result()["x"] == "yes"


def test_deferred_scan_replay_keeps_bounds_and_unicode_offsets():
    raw = fp.search(
        "{x:w}|{x:w}",
        "雪a|a é|oui|OUI b|b",
        pos=5,
        endpos=14,
        extra_types={"w": str.lower},
        evaluate_result=False,
    )
    assert raw.evaluate_result().span == (7, 14)
    assert raw.evaluate_result(extra_types={"w": str}) is None


@pytest.mark.parametrize("api", SCAN_APIS)
def test_deferred_override_can_select_earlier_candidate(api):
    raw = match(api, "{x:w}|{x:w}", "雪a|A|A", deferred=True)
    assert raw.evaluate_result().span == (3, 6)
    assert raw.evaluate_result(extra_types={"w": str.lower}).span == (1, 4)


@pytest.mark.parametrize(
    "spec", ["=8F", "*<8F", "0>8F", "0=8F", ">08F", "=+8F", "·^8F", "_=+9.2F"]
)
@pytest.mark.parametrize("value", ["-1.2", "1.2", "-0.", "inf", "-inf", "nan"])
def test_decimal_explicit_fill_and_sign_alignment(spec, value):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    rendered = pattern.parse(value).format()
    assert len(rendered) == (9 if "9" in spec else 8)
    actual = pattern.parse(rendered).fixed[0]
    expected = Decimal(value)
    assert actual.is_signed() == expected.is_signed()
    assert actual.is_nan() if expected.is_nan() else actual == expected


@pytest.mark.parametrize(
    "fmt,text",
    [("%H%M", "930"), ("%H%M", "259"), ("%m%d%Y", "1312024"), ("%m%d%Y", "2282023")],
)
def test_compact_directives_with_repeated_zone(fmt, text):
    expected = fp.parse("{:" + fmt + " %z}", text + " +0530")[0]
    actual = fp.parse("{:" + fmt + " %z %z}", text + " +0100 +0530")[0]
    assert actual == expected
    assert actual.utcoffset() == timedelta(hours=5, minutes=30)


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("fmt", ["%X %X", "%c %c", "%x %x", "%x %X %c"])
def test_locale_scan_does_not_capture_surrounding_text(api, fmt):
    stamp = datetime.now().astimezone().replace(microsecond=0).strftime(fmt)
    pattern = "{when:" + fmt + "}"
    expected = fp.parse(pattern, stamp)["when"]
    for deferred in (False, True):
        raw = match(api, pattern, "雪at " + stamp + " end", deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result.span == (4, 4 + len(stamp))
        assert result["when"] == expected


@pytest.mark.parametrize("api", ["findall", "findall_iter"])
def test_deferred_converter_chain_never_reuses_a_capture(api):
    text = "雪no|yes|YES|yes|yes"
    results = list(
        getattr(fp, api)(
            "{x:w}|{x:w}", text, extra_types={"w": str.lower}, evaluate_result=False
        )
    )
    assert [m.evaluate_result().span for m in reversed(results)] == [(12, 19), (4, 11)]


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize(
    "kind,text,expected",
    [
        ("w", "snow雪|雪", (4, 7)),
        ("d", "12003|3", (2, 7)),
        ("d", "1234|+   34", (2, 11)),
        ("F", "1110.00.0", (3, 9)),
        ("F", "1112.0+2.0", (3, 10)),
        ("F", "١١١٢.0|٢.0", (3, 10)),
    ],
)
def test_scan_skips_only_impossible_suffixes(api, kind, text, expected):
    field = "{x:" + kind + "}"
    pattern = field + ("|" if "|" in text else "") + field
    assert match(api, pattern, text).span == expected


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize(
    "spec,text",
    [
        ("->8F", "-12345678.9"),
        ("-^8F", "-0.00"),
        ("1>8F", "12345678.9"),
        ("1=8F", "-12345678.9"),
        ("1<8F", "12.111"),
        ("1^8F", "123.111"),
    ],
)
def test_decimal_fill_preserves_sign_and_digits(api, spec, text):
    result = match(api, "{:" + spec + "}", text)
    assert result[0].as_tuple() == Decimal(text).as_tuple()


@pytest.mark.parametrize(
    "spec,value",
    [
        ("->8F", "-1.2"),
        ("-^8F", "-1.2"),
        ("->8F", "-inf"),
        ("1>8F", "12345678.9"),
        ("-=8F", "-1.0"),
        ("I^8F", "inf"),
        ("+=8F", "-1.2"),
    ],
)
def test_decimal_fill_keeps_negative_sign(spec, value):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    rendered = pattern.format((Decimal(value),))
    assert pattern.parse(rendered).fixed[0] == Decimal(value)


@pytest.mark.parametrize(
    "spec,value", [("1>8F", "2.0"), ("0<8.0F", "1"), ("->8F", "1.2")]
)
def test_ambiguous_decimal_fill_cannot_silently_change_value(spec, value):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    with pytest.raises(ValueError, match="ambiguous"):
        pattern.format((Decimal(value),))


def deferred_items(api, pattern, text, extra_types=None):
    if api == "compiled.findall_iter":
        parser = fp.compile(pattern, extra_types=extra_types)
        return list(parser.findall_iter(text, evaluate_result=False))
    return list(
        getattr(fp, api)(pattern, text, extra_types=extra_types, evaluate_result=False)
    )


ALL_SCANS = ["findall", "findall_iter", "compiled.findall_iter"]


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("reverse", [False, True])
def test_late_override_keeps_all_pairs(api, reverse):
    items = deferred_items(api, "{x:w}|{x:w}", "雪a|A|A|a")
    assert len(items) == 2
    assert items[0].span == (3, 6)
    for extra, expected in [
        ({"w": str.lower}, [(1, 4), (5, 8)]),
        (None, [(3, 6), None]),
        ({"w": str.lower}, [(1, 4), (5, 8)]),
    ]:
        order = [1, 0] if reverse else [0, 1]
        for i in order:
            result = items[i].evaluate_result(extra_types=extra)
            assert (result.span if result is not None else None) == expected[i]


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("reverse", [False, True])
def test_repeated_field_after_prefix_does_not_reuse_capture(api, reverse):
    pattern = "{prefix:w}|{x:w}|{x:w}"
    text = "a|b|c|c|c|c"
    extra = {"w": str.lower}
    items = deferred_items(api, pattern, text, extra)
    for _ in range(2):
        results = [m.evaluate_result() for m in (reversed(items) if reverse else items)]
        assert [r.span for r in results if r is not None] == [(2, 7)]


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize("override", [False, True])
def test_deferred_chain_converts_each_accepted_pair_once(api, reverse, override):
    calls = []

    def record(value):
        calls.append(value)
        return value

    extra = {"w": record}
    text = "|".join(["é"] * 1000)
    items = deferred_items(api, "{x:w}|{x:w}", text, None if override else extra)
    assert not calls
    indices = range(499, -1, -1) if reverse else range(500)
    for order in (indices, reversed(indices)):
        calls.clear()
        for i in order:
            result = items[i].evaluate_result(extra_types=extra if override else None)
            assert result.span == (4 * i, 4 * i + 3)
        assert len(calls) == 1000


@pytest.mark.parametrize("bad", ["+2460", "-2400", "+00:60", "+015960"])
@pytest.mark.parametrize("pattern", ["{:%H:%M %z %z}", "{t:%H:%M} {t:%z} {t:%z}"])
def test_invalid_discarded_zone_is_rejected(pattern, bad):
    text = "12:30 " + bad + " +0200"
    raw = fp.parse(pattern, text, evaluate_result=False)
    with pytest.raises(ValueError):
        raw.evaluate_result()
    with pytest.raises(ValueError):
        fp.parse(pattern, text)


@pytest.mark.parametrize("api", ["parse", "search", "findall", "findall_iter"])
def test_repeated_datetime_respects_case_insensitive_literal(api):
    pattern = "{:%Y-%m-%dT%H:%M%z %z}"
    text = "2024-01-01t14:15+0400 +0200"
    result = getattr(fp, api)(pattern, text, case_sensitive=False)
    if api.startswith("findall"):
        (result,) = result
    assert result[0].utcoffset() == timedelta(hours=2)
    assert fp.parse(pattern, text, case_sensitive=True) is None


def test_cached_locale_pattern_tracks_lc_time():
    import locale

    original = locale.setlocale(locale.LC_TIME)
    pattern = "local {:%x}"
    day = date(2025, 4, 25)
    try:
        locale.setlocale(locale.LC_TIME, "C")
        first = day.strftime("local %x")
        compiled = fp.compile(pattern)
        assert compiled.parse(first)[0] == day
        assert fp.parse(pattern, first)[0] == day
        for name in ("de_DE.UTF-8", "en_GB.UTF-8", "German_Germany.1252", ""):
            try:
                locale.setlocale(locale.LC_TIME, name)
            except locale.Error:
                continue
            second = day.strftime("local %x")
            if second != first:
                break
        else:
            pytest.skip("no alternative LC_TIME date format installed")
        assert fp.parse(pattern, second)[0] == day
        assert fp.search(pattern, second).span == (0, len(second))
        assert compiled.parse(second)[0] == compiled.search(second)[0] == day
        assert compiled.parse(second, evaluate_result=False).evaluate_result()[0] == day
        locale.setlocale(locale.LC_TIME, "C")
        assert compiled.parse(first)[0] == day
        assert fp.parse(pattern, first)[0] == day
    finally:
        locale.setlocale(locale.LC_TIME, original)


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize(
    "pattern,text,expected",
    [
        ("{x:02d}1{x:02d}1", "1111212121", (4, 8)),
        ("1{x:02d}1{x:02d}", "1112122122122", (4, 10)),
        ("{x:02d}{x:02d}12", "11121222212", (5, 11)),
    ],
)
def test_bounded_retries_check_every_crossing(api, reverse, pattern, text, expected):
    assert [r.span for r in fp.findall(pattern, text)] == [expected]
    items = deferred_items(api, pattern, text)
    for extra in (None, {"d": int}, None):
        results = [
            m.evaluate_result(extra_types=extra)
            for m in (reversed(items) if reverse else items)
        ]
        assert [r.span for r in results if r is not None] == [expected]


@pytest.mark.parametrize("value", [2, 2.0, Decimal("2.0")])
@pytest.mark.parametrize("spec", ["->10F", "1>10.1F", "0<8.0F"])
@pytest.mark.parametrize("named", [False, True])
def test_ambiguous_fill_rejected_for_every_numeric_operand(value, spec, named):
    pattern = fp.BidirectionalPattern("{" + ("x" if named else "") + ":" + spec + "}")
    args = {"x": value} if named else (value,)
    assert pattern.validate(args)[0]
    with pytest.raises(ValueError, match="ambiguous"):
        pattern.format(args)


@pytest.mark.parametrize("value", [2, -2.5, -0.0, 2.675, float("inf")])
@pytest.mark.parametrize("spec", ["F", ">010.2F", "+.2F", "*<8.2F"])
def test_float_and_integer_formatting_preserves_native_rounding(value, spec):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    rendered = pattern.format((value,))
    assert rendered == format(value, spec)
    assert pattern.parse(rendered) is not None


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("reverse", [False, True])
def test_bound_method_override_reuses_progress(api, reverse):
    class Converter:
        __hash__ = None

        def __init__(self):
            self.calls = 0

        def normalize(self, text):
            self.calls += 1
            return text.lower()

    items = deferred_items(api, "{x:w}|{x:w}", "|".join(["a", "A"] * 500))
    for obj in (Converter(), Converter()):
        for item in reversed(items) if reverse else items:
            assert item.evaluate_result(extra_types={"w": obj.normalize})["x"] == "a"
        assert obj.calls == 1000


def test_bound_method_progress_distinguishes_instance_and_function():
    class Converter:
        def __init__(self, lower):
            self.lower = lower

        def normalize(self, text):
            return text.lower() if self.lower else text

        def identity(self, text):
            return text

    a, b = Converter(True), Converter(False)
    first, second = deferred_items("findall", "{x:w}|{x:w}", "a|A|A|a")
    for method, expected in [
        (a.normalize, (4, 7)),
        (b.normalize, None),
        (a.normalize, (4, 7)),
        (a.identity, None),
    ]:
        result = second.evaluate_result(extra_types={"w": method})
        assert (result.span if result else None) == expected
    assert first.evaluate_result().span == (2, 5)


def test_streaming_shifted_pairs_release_consumed_offsets():
    import sys

    if sys.implementation.name != "cpython":
        pytest.skip("tracemalloc measures CPython allocations")
    import tracemalloc

    items = fp.findall_iter("{x:w}|{x:w}", "b" + "|a" * 20000, evaluate_result=False)
    first = next(items)
    assert first.evaluate_result().span == (2, 5)
    tracing = tracemalloc.is_tracing()
    if not tracing:
        tracemalloc.start()
    try:
        before = tracemalloc.get_traced_memory()[0]
        for item in items:
            item.evaluate_result()
        growth = tracemalloc.get_traced_memory()[0] - before
        assert growth < 512 * 1024
        assert first.evaluate_result().span == (2, 5)
        assert item.evaluate_result().span == (39998, 40001)
    finally:
        if not tracing:
            tracemalloc.stop()


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize(
    "spec,left,right",
    [
        ("8d", "0003", "3"),
        (">8F", "0003.0", "3.0"),
        ("^8F", "0003.0", "  3.0 "),
        ("*>8F", "0003.0", "*****3.0"),
        ("*<8F", "0003.0***", "3.0*****"),
        ("=8F", "0003.0", "+    3.0"),
    ],
)
def test_padded_retries_preserve_earliest_suffix(api, spec, left, right):
    field = "{x:" + spec + "}"
    text = "雪12" + left + "|" + right
    result = match(api, field + "|" + field, text)
    assert result.span == (3, len(text))
    assert result["x"] == 3


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("stamp", ["2024153", "2020537", "2025011"])
def test_compact_iso_week_with_repeated_offsets(api, stamp):
    text = stamp + " +0100 +0200"
    result = match(api, "{:%G%V%u %z %z}", text)
    assert result[0] == datetime.strptime(stamp + " +0200", "%G%V%u %z")
    assert result[0].utcoffset() == timedelta(hours=2)


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize(
    "fmt", ["%Y %x", "%x %Y", "%I %p %X", "%X %I %p", "%Y %c", "%c %Y"]
)
def test_locale_components_respect_order_with_repeated_zone(api, fmt):
    import locale
    from datetime import timezone

    original = locale.setlocale(locale.LC_TIME)
    try:
        locale.setlocale(locale.LC_TIME, "C")
        earlier = datetime(2023, 2, 10, 21, 15, 16, tzinfo=timezone.utc)
        later = datetime(2024, 4, 25, 4, 14, 25, tzinfo=timezone.utc)
        first, second = (
            fmt.rsplit(" ", 1) if fmt.startswith("%I") else fmt.split(" ", 1)
        )
        text = earlier.strftime(first) + " " + later.strftime(second)
        actual = match(api, "{:" + fmt + " %z %z}", text + " +0100 +0200")[0]
        assert actual.utcoffset() == timedelta(hours=2)
        if "%X" in fmt:
            assert actual.hour == later.hour
        else:
            assert actual.year == later.year
    finally:
        locale.setlocale(locale.LC_TIME, original)


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("left", ["F", ">8F", "·^8F"])
def test_mixed_decimal_padding_uses_each_capture_spec(api, left):
    pattern = "{x:" + left + "}|{x:*>8F}"
    text = "12003.0|*****3.0"
    assert match(api, pattern, text).span == (2, len(text))


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize(
    "kind,value,other", [("w", "abcdefghijkl", "ok"), ("F", "123456789012.0", "2.0")]
)
def test_long_separate_matches_do_not_run_each_others_converters(
    api, kind, value, other
):
    calls = []

    def record(text):
        calls.append(text)
        return text

    field = "{x:" + kind + "}"
    first, last = deferred_items(
        api, field + "|" + field, f"{value}|{value};{other}|{other}", {kind: record}
    )
    assert last.evaluate_result()["x"].strip() == other
    assert [c.strip() for c in calls] == [other, other]
    assert first.evaluate_result()["x"] == value


def test_builtin_bound_method_keeps_converter_progress():
    class Counter:
        calls = 0

        def __eq__(self, other):
            self.calls += 1
            return False

    counter = Counter()
    values = [counter]
    items = deferred_items("findall_iter", "{x:w}|{x:w}", "|".join(["a"] * 100))
    for item in items:
        assert item.evaluate_result(extra_types={"w": values.count})["x"] == 0
    assert counter.calls == 100


@pytest.mark.parametrize("api", ALL_SCANS)
def test_replayed_matches_keep_all_unicode_capture_offsets(api):
    items = deferred_items(api, "{x:w}|{x:w}", "雪a|É|é|b|B")
    expected = [[(3, 4), (5, 6)], [(7, 8), (9, 10)]]
    for i in (1, 0, 1):
        result = items[i].evaluate_result(extra_types={"w": str.lower})
        assert result.spans_for("x") == expected[i]


@pytest.mark.parametrize("deferred", [True, False])
def test_bounded_decimal_search_returns_absolute_occurrence_spans(deferred):
    result = fp.search(
        "{x:F}|{x:F}", "雪1.0|1.0 猫2.00|2.0", pos=9, evaluate_result=not deferred
    )
    if deferred:
        result = result.evaluate_result()
    assert result["x"].as_tuple() == Decimal("2.00").as_tuple()
    assert result.spans_for("x") == [(10, 14), (15, 18)]


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("reverse", [False, True])
@pytest.mark.parametrize("override", [False, True])
def test_deferred_retry_can_split_one_raw_match(api, reverse, override):
    pattern = "{x:d}{x:d}"
    text = "雪0x11a11b12 猫22"
    expected = [(3, 5), (6, 8), (13, 15)]
    assert [r.span for r in fp.findall(pattern, text)] == expected
    # A converter may accept the original long match or multiple shorter
    # matches. Both choices must survive changes of evaluation order.
    items = deferred_items(api, pattern, text)
    assert len(items) == 4
    extra = {"d": lambda s: int(s, 0)} if override else None
    for mapping, spans in [
        (extra, [(3, 5), (6, 8), None, (13, 15)]),
        ({"d": lambda s: 1}, [(1, 11), None, None, (13, 15)]),
        (extra, [(3, 5), (6, 8), None, (13, 15)]),
    ]:
        for i in range(3, -1, -1) if reverse else range(4):
            result = items[i].evaluate_result(extra_types=mapping)
            assert (result.span if result else None) == spans[i]
            if result and spans[i] in expected:
                start = spans[i][0]
                assert result.spans_for("x") == [
                    (start, start + 1),
                    (start + 1, start + 2),
                ]


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    "sep,tail,expected", [("x", "12x18", 18), ("o", "12o10", 10), ("b", "11b3", 3)]
)
def test_zero_run_can_end_in_radix_prefix(api, deferred, sep, tail, expected):
    text = "000" + sep + tail
    pattern = "{x:d}" + sep + "{x:d}"
    raw = match(api, pattern, text, deferred=deferred)
    result = raw.evaluate_result() if deferred else raw
    assert result.span == (2, len(text))
    assert result["x"] == expected


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("target", ["0x12", "0o22", "0b10010"])
def test_radix_target_keeps_leading_zeros_on_matching_suffix(api, target):
    text = "0" * 100 + "12300018|" + target
    result = match(api, "{x:d}|{x:d}", text)
    assert result.span == (103, len(text))
    assert result["x"] == 18


@pytest.mark.parametrize("api", ["parse", "compiled.parse", "parse_batch"])
def test_deferred_decimal_mismatch_is_a_nonmatch(api):
    pattern = "{x:F}|{x:F}"
    text = "1.00000000000000001|1.00000000000000002"
    assert fp.parse(pattern, text) is None
    item = match(api, pattern, text, deferred=True)
    assert item.evaluate_result() is None
    assert item.evaluate_result(extra_types={"F": float})["x"] == 1.0
    assert item.evaluate_result() is None


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize(
    "fmt,text,clock",
    [
        ("%z%H%M%S %z", "+010063015 +0200", "063015"),
        ("%z %z%H%M%S", "+0100 +020093015", "093015"),
        ("%z%H%M%S %z", "+010030063015 +0200", "063015"),
        ("%z%H%M%S %z", "+01:00:30.123456063015 +0200", "063015"),
    ],
)
def test_compact_time_after_repeated_offset(api, fmt, text, clock):
    expected = datetime.strptime(clock + "+0200", "%H%M%S%z").timetz()
    for deferred in (False, True):
        raw = match(api, "{:" + fmt + "}", text, deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result[0] == expected
        assert result[0].utcoffset() == expected.utcoffset()


@pytest.mark.parametrize(
    "api",
    [
        "parse",
        "parse_batch",
        "findall",
        "findall_iter",
        "compiled.parse",
        "compiled.findall_iter",
    ],
)
@pytest.mark.parametrize(
    "spec,text",
    [
        ("X>6F", "xxx1.2"),
        ("x<6F", "1.2XxX"),
        ("X^8F", "xX1.2Xxx"),
        ("X=7F", "-xXx1.2"),
        ("É>6F", "éÉé1.2"),
        ("K>6F", "KkK1.2"),
        ("K>8F", "kKKkK1.2"),
    ],
)
def test_case_insensitive_decimal_fill(api, spec, text):
    pattern = "{:" + spec + "}"
    assert fp.parse(pattern, text, case_sensitive=True) is None
    expected = Decimal("-1.2" if text.startswith("-") else "1.2")
    for deferred in (False, True):
        raw = match(api, pattern, text, deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result[0] == expected
        assert result.span == (0, len(text))


@pytest.mark.parametrize("spec", ["08F", "+08F", " 08.0F", "010.2F"])
@pytest.mark.parametrize("value", [math.inf, -math.inf, math.nan])
def test_implicit_zero_padding_special_float_roundtrip(spec, value):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    rendered = pattern.format((value,))
    assert len(rendered) == len(format(value, spec))
    parsed = pattern.parse(rendered, case_sensitive=True).fixed[0]
    assert parsed.is_nan() if math.isnan(value) else parsed == Decimal(value)


@pytest.mark.parametrize("value", [2, 2.0, Decimal("2.0")])
@pytest.mark.parametrize("spec", ["->#10.2F", "1>10,.2F", "1=+#10.2F", "->#10,.2F"])
def test_decimal_flags_cannot_hide_ambiguous_padding(value, spec):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    with pytest.raises(ValueError, match="ambiguous"):
        pattern.format((value,))


@pytest.mark.parametrize("spec", ["+#08F", "#08.0F"])
@pytest.mark.parametrize("value", [math.inf, -math.inf, math.nan, Decimal("-Infinity")])
def test_alternate_form_specials_preserve_width_and_sign(spec, value):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    text = pattern.format((value,))
    assert len(text) == 8
    parsed = pattern.parse(text).fixed[0]
    assert parsed.is_nan() if math.isnan(value) else parsed == value


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    "kind,token,tail,expected",
    [
        ("w", "猫", "éé", "é"),
        ("l", "a", "bb", "b"),
        ("d", "0", "122", 2),
        ("d", "0", "11", 1),
    ],
)
def test_adjacent_retries_keep_first_matching_suffix(
    api, deferred, kind, token, tail, expected
):
    pattern = ("{x:" + kind + "}") * 2
    text = token * 1000 + tail
    raw = match(api, pattern, text, deferred=deferred)
    result = raw.evaluate_result() if deferred else raw
    start = 0 if kind == "d" and tail == "11" else len(text) - 2
    assert result.span == (start, len(text))
    assert result["x"] == expected


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("fill,pad", [("X", "x"), ("K", "K"), ("K", "kKK"), ("É", "é")])
def test_deferred_case_folded_padding_keeps_retry_spans(api, fill, pad):
    field = "{x:" + fill + ">8F}"
    padding = pad * 1000
    text = padding + "12.0|2.0"
    (item,) = deferred_items(api, field + "|" + field, text)
    assert item.evaluate_result().span == (len(padding) + 1, len(text))


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize(
    "kind,stamp",
    [
        ("tt", "12:34"),
        ("ta", "1/1/2025 12:34"),
        ("te", "21 Nov 2011 10:21:36"),
        ("th", "21/Nov/2011:10:21:36"),
    ],
)
@pytest.mark.parametrize("zone,minutes", [("+0100", 60), ("-01:30", -90)])
def test_timezone_leaves_digits_for_next_field(api, kind, stamp, zone, minutes):
    prefix = stamp + " " + zone
    pattern = "{t:" + kind + "}{id:02d}"
    for deferred in (False, True):
        raw = match(api, pattern, prefix + "42", deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result["t"].utcoffset() == timedelta(minutes=minutes)
        assert result["id"] == 42
        assert result.spans["id"] == (len(prefix), len(prefix) + 2)


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize(
    "spec,target",
    [("*=8d", "****2"), ("*=8d", "+****2"), ("1=8d", "11112"), ("*=8d", "****0x2")],
)
def test_integer_retry_uses_second_fields_fill(api, spec, target):
    pattern = "{x:d}|{x:" + spec + "}"
    text = "12|" + target
    for deferred in (False, True):
        raw = match(api, pattern, text, deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result.span == (1, len(text))
        assert result["x"] == 2


def assert_collected(ref):
    for _ in range(5):
        gc.collect()
        if ref() is None:
            return
    assert ref() is None


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("override", [False, True])
def test_unread_pending_result_releases_converter(api, override):
    class Owner:
        def __call__(self, text):
            return self

    def create_cycle():
        owner = Owner()
        extra = {"w": owner}
        owner.items = deferred_items(
            api, "{x:w}|{x:w}", "a|a|a|a", None if override else extra
        )
        result = owner.items[-1].evaluate_result(
            extra_types=extra if override else None
        )
        assert result["x"] is owner
        return weakref.ref(owner)

    assert_collected(create_cycle())


@pytest.mark.parametrize("compiled", [True, False])
@pytest.mark.parametrize("bound", [True, False])
@pytest.mark.parametrize("supplied", [True, False])
def test_stream_override_releases_iterator(compiled, bound, supplied):
    class Owner:
        def __call__(self, text):
            return text

    def create_cycle():
        owner = Owner()
        pattern = "{x:w}|{x:w}"
        text = "a|a|a|a"
        convert = owner.__call__ if bound else owner
        extra = {"w": convert} if supplied else None
        owner.items = (
            fp.compile(pattern, extra_types=extra).findall_iter(
                text, evaluate_result=False
            )
            if compiled
            else fp.findall_iter(
                pattern, text, extra_types=extra, evaluate_result=False
            )
        )
        assert isinstance(owner.items, fp.FindallIter)
        assert iter(owner.items) is owner.items
        assert next(owner.items).evaluate_result(extra_types={"w": convert})["x"] == "a"
        return weakref.ref(owner)

    assert_collected(create_cycle())


@pytest.mark.parametrize("api", ALL_SCANS)
def test_pending_values_keep_identity_and_spans(api):
    sentinel = object()
    calls = []

    def convert(text):
        calls.append(text)
        return sentinel

    first, second = deferred_items(
        api, "{:w}|{x:w}|{x:w}", "猫|a|a|b|c|c", {"w": convert}
    )
    assert second.evaluate_result()[0] is sentinel
    saved = first.evaluate_result()
    assert saved[0] is saved["x"] is sentinel
    assert saved.spans[0] == (0, 1)
    assert saved.spans_for("x") == [(2, 3), (4, 5)]
    assert calls == ["猫", "a", "a", "b", "c", "c"]


@pytest.mark.parametrize("api", ALL_SCANS)
@pytest.mark.parametrize("override", [False, True])
@pytest.mark.parametrize("read_first", [False, True])
def test_pending_nested_converter_lifetime(api, override, read_first):
    class Owner:
        def __call__(self, text):
            return self

    def create_cycle():
        owner = Owner()
        extra = {"w": owner}
        owner.items = deferred_items(
            api,
            "{child:{inner:{y:w}}}|{x:w}|{x:w}",
            "猫|a|a|b|c|c",
            None if override else extra,
        )
        first, second = owner.items
        converters = extra if override else None
        assert second.evaluate_result(extra_types=converters)["x"] is owner
        if read_first:
            result = first.evaluate_result(extra_types=converters)
            assert result["child"]["inner"]["y"] is result["x"] is owner
            assert result.path_spans["child", "inner", "y"] == (0, 1)
        return weakref.ref(owner)

    assert_collected(create_cycle())


@pytest.mark.parametrize("api", APIS)
@pytest.mark.parametrize("first,second", [("-0.00", "0.0"), ("1.200", "1.2")])
def test_repeated_bracketed_decimal_keeps_first_representation(api, first, second):
    pattern = "{row[a]:F}|{row[a]:F}"
    for deferred in (False, True):
        raw = match(api, pattern, first + "|" + second, deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result["row"]["a"].as_tuple() == Decimal(first).as_tuple()
        assert len(result.spans_for("row[a]")) == 2


@pytest.mark.parametrize(
    "spec,number,expected",
    [
        ("#08.0F", "2.", "0000002."),
        ("+#08.0F", "2.", "+000002."),
        ("#08.0F", "-0.", "-000000."),
        ("*^#8.0F", "2.", "***2.***"),
        ("*=#8.0F", "-2.", "-*****2."),
        ("#<8.0F", "2", "2#######"),
        ("#08.0F", "NaN", "     NAN"),
        ("#.0F", "9007199254740993.", "9007199254740993."),
    ],
)
def test_decimal_alternate_zero_precision_roundtrip(spec, number, expected):
    pattern = fp.BidirectionalPattern("{:" + spec + "}")
    rendered = pattern.parse(number).format()
    assert rendered == expected
    assert pattern.parse(rendered).fixed[0].as_tuple() == Decimal(number).as_tuple()


@pytest.mark.parametrize("api", SCAN_APIS)
@pytest.mark.parametrize(
    "pattern,run,tail,accepted",
    [
        ("{x:.0F}{x:.0F}", "0", "122", "22"),
        ("{x:g}{x:g}", "0", "122", "22"),
        ("a{x:w}{x:w}", "a", "abb", "abb"),
        ("猫{x:w}{x:w}", "猫", "猫éé", "猫éé"),
        ("{x:1=8d}|{x:1=8d}", "1", "322|22", "22|22"),
        ("{x:1=8d}|{x:1=8d}", "0", "11112|2", "11112|2"),
        ("{x:*=8d}|{x:*=8d}", "*", "322|22", "22|22"),
        ("{x:0=8d}|{x:0=8d}", "0", "322|22", "22|22"),
    ],
)
def test_long_retries_keep_earliest_valid_suffix(api, pattern, run, tail, accepted):
    text = run * 1000 + tail
    for deferred in (False, True):
        raw = match(api, pattern, text, deferred=deferred)
        result = raw.evaluate_result() if deferred else raw
        assert result.span == (len(text) - len(accepted), len(text))
