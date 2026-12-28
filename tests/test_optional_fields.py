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
