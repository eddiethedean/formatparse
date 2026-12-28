"""Whole-string optional layouts, compared against ordinary compiled patterns."""

from itertools import combinations, product

import pytest

import formatparse as fp


def test_optional_city():
    parser = fp.compile("{name}, {city?}")
    assert parser.parse("Ada, London").named == {"name": "Ada", "city": "London"}
    for text in ("Ada", "Ada, "):
        assert parser.parse(text).named == {"name": "Ada"}
        assert parser.parse(text).spans == {"name": (0, 3)}
    assert parser.parse(", ").named == {"name": ""}
    assert fp.parse("{a?}, {b?}", "").named == {}


def test_ambiguous_and_deferred():
    pattern = "{title?}, {name}, {suffix?}"
    results = fp.parse_batch(pattern, ["Dr, Ada", "Ada, ", "Dr, , Jr"])
    assert results[0].named == {"title": "Dr", "name": "Ada"}
    assert results[1].named == {"name": "Ada"}
    assert results[2].named == {"title": "Dr", "name": "", "suffix": "Jr"}
    raw = fp.compile(pattern).parse("Zoë, ", evaluate_result=False)
    assert raw.pattern == pattern
    result = raw.evaluate_result()
    assert result.named == {"name": "Zoë"}
    assert result.spans == {"name": (0, 3)}


def test_question_marks():
    assert fp.parse("{{x?}}? {n:d}", "{x?}? 7").named == {"n": 7}
    assert fp.parse("{x:?}", "").named == {"x": ""}
    for pattern in ("{a?}/{a}", "{a}/{a?}", "{a?}/{a?}"):
        with pytest.raises(ValueError):
            fp.compile(pattern)


def test_conversion_failure_is_final():
    @fp.with_pattern(r"\w+")
    def fail(value):
        raise ValueError("conversion failed")

    parser = fp.compile("{prefix?}/{value:Fail}", {"Fail": fail})
    for text in ("p/x", "x"):
        with pytest.raises(ValueError, match="conversion failed"):
            parser.parse(text)
    assert parser.parse("!") is None


def test_layout_budget():
    def pattern(n):
        return "|".join(["{id:d}"] + [f"{{v{i}?}}" for i in range(n)])

    assert fp.parse(pattern(6), "x") is None
    assert fp.parse(pattern(6), "42").named == {"id": 42}
    parser = fp.compile(pattern(24))
    assert parser.parse("1" + "|a" * 24).named["v23"] == "a"
    with pytest.raises(fp.OptionalFieldLimitError, match="64"):
        parser.parse("1|a")


def test_generated_layouts():
    separators = ("", "/", " - ", "::")
    for optional in product((True, False), repeat=4):
        if not any(optional):
            continue
        indices = [i for i in range(4) if optional[i]]
        fields = [f"{{f{i}}}" if optional[i] else f"{{f{i}:d}}" for i in range(4)]

        def render(parts, keep, optional=optional):
            selected = [i for i in range(4) if not optional[i] or i in keep]
            return "".join(
                (separators[i] if j else "") + parts[i] for j, i in enumerate(selected)
            )

        def wrap(body):
            return "Pre{{" + body + "}}End"

        marked = [s[:-1] + "?}" if optional[i] else s for i, s in enumerate(fields)]
        parser = fp.compile(wrap(render(marked, indices)))
        layouts = [
            keep
            for n in range(len(indices), -1, -1)
            for keep in combinations(indices, n)
        ]
        explicit = [fp.compile(wrap(render(fields, keep))) for keep in layouts]
        values = ["é" if flag else "42" for flag in optional]
        for keep, sensitive in product(layouts, (True, False)):
            body = render(values, keep)
            for text in ("Pre{" + body + "}End", "pre{" + body + "}end", "miss"):
                expected = None
                for alternative in explicit:
                    expected = alternative.parse(text, sensitive)
                    if expected is not None:
                        break
                actual = parser.parse(text, sensitive)
                if expected is None:
                    assert actual is None
                else:
                    named = {k: v for k, v in expected.named.items() if v != ""}
                    assert actual.named == named
                    assert actual.spans == {k: expected.spans[k] for k in named}


@pytest.mark.parametrize("deferred", [False, True])
def test_only_winning_layout_runs_converters(deferred):
    calls = []

    @fp.with_pattern("[A-Za-z]*")
    def name(value):
        calls.append(value)
        if not value:
            raise ValueError("discarded blank capture")
        return value.upper()

    types = {"Name": name}
    parser = fp.compile("{title?}, {name:Name}, {suffix?}", types)
    result = parser.parse("Ada, ", evaluate_result=not deferred)
    if deferred:
        assert calls == []
        result = result.evaluate_result(extra_types=types)
    assert result.named == {"name": "ADA"}
    assert calls == ["Ada"]


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    ("pattern", "text"),
    [
        ("{person?}/{person[id]:d}", "/123"),
        ("{person[id]:d}/{person?}", "123/"),
        ("{person?}/{person[id]:d}/{suffix?}", "/123"),
    ],
)
def test_blank_optional_preserves_required_dictionary(pattern, text, deferred):
    result = fp.parse(pattern, text, evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()
    assert result.named == {"person": {"id": 123}}
    assert "person" not in result.spans


def test_required_dictionary_capture_ranks_the_same_in_both_modes():
    parser = fp.compile("{title?}, {person[name]}, {suffix?}")
    for text in ("Ada, ", "Zoë, ", "Dr, Ada", "Dr, , Jr"):
        eager = parser.parse(text)
        deferred = parser.parse(text, evaluate_result=False).evaluate_result()
        assert eager.named == deferred.named
        assert eager.spans == deferred.spans
    assert parser.parse("Ada, ").named == {"person": {"name": "Ada"}}
    assert parser.parse("Dr, , Jr").named["person"] == {"name": ""}


def test_embedded_parsers_use_the_complete_child_layout():
    child = fp.compile("{name}, {city?}")
    assert child.parse("Ada").named == {"name": "Ada"}
    for parent in (
        fp.compile("{person:{name}, {city?}}"),
        fp.compile("{person:Person}", {"Person": fp.composed_type(child)}),
    ):
        assert parent.parse("Ada") is None
        assert parent.parse("Ada, ").named["person"].named == {"name": "Ada"}
        assert parent.parse("Ada, London").named["person"].named["city"] == "London"


def test_blank_required_tie_converts_only_the_earlier_layout():
    calls = []

    @fp.with_pattern("[A-Za-z]*")
    def record(value):
        calls.append(value)
        return value

    parser = fp.compile("{title?}, {name:Record}, {suffix?}", {"Record": record})
    assert parser.parse(", ").named == {"name": ""}
    assert calls == [""]


def test_empty_default_strings_skip_optional_before_dict_insertion():
    parser = fp.compile("{person?}{person[name]}{}")
    eager = parser.parse("")
    deferred = parser.parse("", evaluate_result=False).evaluate_result()
    assert eager.named == deferred.named == {"person": {"name": ""}}
    assert eager.fixed == deferred.fixed == ("",)
    assert eager.spans == deferred.spans == {"person[name]": (0, 0), 0: (0, 0)}


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize("tail", ["", "/{suffix?}"])
def test_repeated_mismatch_skips_converter_before_fallback(deferred, tail):
    calls = []

    @fp.with_pattern("[A-Za-z]+")
    def word(value):
        calls.append(value)
        if value == "a":
            raise ValueError("converted a discarded layout")
        return value

    types = {"Word": word}
    parser = fp.compile("{prefix?}:{word:Word}:{x}|{x}" + tail, types)
    result = parser.parse("Hello:a:b|a:b", evaluate_result=not deferred)
    if deferred:
        assert calls == []
        result = result.evaluate_result(extra_types=types)
    assert result.named == {"word": "Hello", "x": "a:b"}
    assert result.spans["x"] == (10, 13)
    assert calls == ["Hello"]


@pytest.mark.parametrize("deferred", [False, True])
def test_repeated_builtin_values_use_converted_equality(deferred):
    parser = fp.compile("{prefix?}:{x:d}|{x:d}")
    assert parser.parse("a:1|2", evaluate_result=not deferred) is None
    result = parser.parse("a:01|1", evaluate_result=not deferred)
    if deferred:
        result = result.evaluate_result()
    assert result.named == {"prefix": "a", "x": 1}


def test_repeated_builtin_override_preserves_converter_equality():
    parser = fp.compile("{prefix?}:{x}|{x}", {"s": str.lower})
    assert parser.parse("a:ONE|one").named == {"prefix": "a", "x": "one"}


@pytest.mark.parametrize("deferred", [False, True])
@pytest.mark.parametrize(
    ("pattern", "text"),
    [
        ("{person?}/{person[id]:d}", "John/123"),
        ("{person[id]:d}/{person?}", "123/John"),
        ("{person?}/{person[info][id]:d}/{suffix?}", "John/123"),
    ],
)
def test_populated_optional_cannot_overwrite_dictionary(pattern, text, deferred):
    parser = fp.compile(pattern)
    with pytest.raises(ValueError, match="person.*dictionary"):
        parser.parse(text, evaluate_result=not deferred)
    result = parser.parse("123")
    assert isinstance(result.named["person"], dict)
