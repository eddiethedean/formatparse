"""Order and result parity with a loop over compiled formats (#250)."""

import gc
import weakref
from collections import UserDict
from enum import Enum

import pytest

import formatparse as fp


@pytest.mark.parametrize("case_sensitive", [False, True])
@pytest.mark.parametrize(
    "patterns, rows",
    [
        (
            {
                "z": "User {name:w}",
                "a": "ERROR {code:d}: {message}",
                "end": "🚀 {} {:d}",
            },
            ["User Zoë", "user Zoë", "ERROR 404: Not found\n雪", "🚀 猫 24", "miss"],
        ),
        (
            {
                "literal": "skip",
                "same": "{x:d}/{x:d}",
                "pair": "{:d}/{:d}",
                "other": "{text}",
            },
            ["01/1", "1/2", "abc", ""],
        ),
        ({"any": "{text}", "specific": "id={id:d}"}, ["id=7", "", "text"]),
        ({"one": "X", "two": "X"}, ["X", "x", "XY"]),
        ({"upper": "Äpfel", "lower": "äpfel"}, ["äpfel", "ÄPFEL"]),
        ({"literal": "X", "defaults": "{}{}"}, ["", "X", "ab"]),
        (
            {"first": "head", "optional": "{id:d}/{note?}", "last": "{text}"},
            ["head", "7", "7/猫", "other"],
        ),
        (
            {"first": "1px", "look": "{n:d(?=px)}", "last": "{:d}px", "other": "ok"},
            ["1px", "2px", "3PX", "ok", "miss"],
        ),
        (
            {"first": "1", "look": "{n:d(?!px)}", "last": "{:d}px", "any": "{}"},
            ["1", "2", "2px", "miss"],
        ),
    ],
)
def test_ordered_loop(patterns, rows, case_sensitive):
    parsers = [(key, fp.compile(pattern)) for key, pattern in patterns.items()]
    many = fp.compile_many(UserDict(patterns))
    for row in rows:
        actual = many.parse(row, case_sensitive=case_sensitive)
        for key, parser in parsers:
            expected = parser.parse(row, case_sensitive=case_sensitive)
            if expected is not None:
                assert isinstance(actual, fp.ParseResult)
                assert actual.pattern_name == key
                assert expected.pattern_name is None
                assert actual.named == expected.named
                assert actual.fixed == expected.fixed
                assert actual.span == expected.span
                assert actual.spans == expected.spans
                assert actual.path_spans == expected.path_spans
                assert actual.spans_for("x") == expected.spans_for("x")
                break
        else:
            assert actual is None


def test_priority_follows_mapping_iteration_when_items_order_differs():
    class Priority(dict):
        def __iter__(self):
            return iter(sorted(self.keys()))

    patterns = Priority({"other": "{}", "date": "{day:ti}"})
    parser = fp.compile_many(patterns)
    assert parser.parse("2024-02-29").pattern_name == "date"
    assert parser.parse("unknown").pattern_name == "other"
    with pytest.raises(ValueError) as caught:
        parser.parse("2024-02-31")
    assert caught.value.formatparse_context.path == ("day",)


def test_empty_mapping_and_snapshot():
    empty = fp.compile_many({})
    for row in ("anything", "\0", "\ud800", "x" * 10_000_001):
        assert empty.parse(row) is None
    patterns = {"": "🚀 {pattern_name} {:d}"}
    parser = fp.compile_many(patterns)
    patterns.clear()
    result = parser.parse("🚀 猫 42")
    assert result.pattern_name == ""
    assert result["pattern_name"] == "猫"
    assert result[0] == 42
    assert result.spans == {"pattern_name": (2, 3), 0: (4, 6)}


def _assert_collected(ref):
    for _ in range(5):
        gc.collect()
        if ref() is None:
            break
    assert ref() is None


def test_pattern_name_preserves_original_key():
    class Event(str, Enum):
        LOG = "log"
        ERROR = "error"

    class Name(str):
        pass

    def create_cycle():
        key = Name("other")
        patterns = {Event.LOG: "LOG", Event.ERROR: "ERROR", key: "{}"}
        parser = fp.compile_many(patterns)
        assert parser.parse("LOG").pattern_name is Event.LOG
        assert parser.parse("ERROR").pattern_name is Event.ERROR
        assert parser.parse("anything").pattern_name is key
        key.parser = parser
        return weakref.ref(key)

    _assert_collected(create_cycle())


def test_enum_mapping_keeps_typed_key() -> None:
    class Event(str, Enum):
        LOGIN = "login"

    patterns: dict[Event, str] = {Event.LOGIN: "Login {user}"}
    result = fp.compile_many(patterns).parse("Login Lee")
    assert result is not None and result.pattern_name is Event.LOGIN


def test_key_caching_latest_result_is_collectible():
    class Name(str):
        pass

    def create_cycle():
        key = Name("log")
        parser = fp.compile_many({"skip": "skip", key: "雪{item:{n:d}} {}"})
        key.latest = parser.parse("雪42 ok")
        assert isinstance(key.latest, fp.ParseResult)
        assert key.latest.pattern_name is key
        assert key.latest["item"]["n"] == 42
        assert key.latest.path_spans[("item", "n")] == (1, 3)
        assert key.latest.fixed == ("ok",)
        return weakref.ref(key)

    _assert_collected(create_cycle())


def test_nested_case_and_path_spans():
    parser = fp.compile_many({"weight": "雪{item:{n:d}KG {kind:w}}", "other": "{}"})
    result = parser.parse("雪42kg ice")
    assert result.pattern_name == "weight"
    assert result["item"]["n"] == 42
    assert result.path_spans[("item", "n")] == (1, 3)
    assert parser.parse("雪42kg ice", case_sensitive=True).pattern_name == "other"


def test_converter_order_and_errors():
    calls = []
    failure = LookupError("bad code")

    @fp.with_pattern(r"\w+")
    def convert(value):
        calls.append(value)
        if value == "bad":
            raise failure
        return value.upper()

    parser = fp.compile_many(
        {
            "first": "雪 ok",
            "convert": "雪 {v:Code}",
            "again": "雪 {:Code}",
            "any": "{}",
        },
        extra_types={"Code": convert},
    )
    assert parser.parse("雪 ok").pattern_name == "first"
    assert not calls
    assert parser.parse("雪 valid").named == {"v": "VALID"}
    with pytest.raises(LookupError) as caught:
        parser.parse("雪 bad")
    assert caught.value is failure
    assert failure.formatparse_context == fp.ConversionContext(("v",), "Code", (2, 5))
    assert calls == ["valid", "bad"]


def test_live_converter_metadata():
    @fp.with_pattern("x")
    def token(value):
        return value

    parser = fp.compile_many({"token": "{v:Token}", "other": "{}"}, {"Token": token})
    token.pattern = "y"
    assert parser.parse("y").pattern_name == "token"
    assert parser.parse("x").pattern_name == "other"


@pytest.mark.parametrize("direct", [False, True])
def test_bound_converter_owner_is_collectible(direct):
    class Decoder:
        @fp.with_pattern("[a-f0-9]+")
        def convert(self, text):
            return int(text, 16)

    def create_cycle():
        owner = Decoder()
        types = {"Hex": owner.convert}
        pattern = "{item:{value:Hex}}"
        if direct:
            owner.parser = fp.MultiFormatParser(
                [("hex", fp.FormatParser(pattern, types))]
            )
        else:
            owner.parser = fp.compile_many({"hex": pattern, "other": "{}"}, types)
        types.clear()
        assert owner.parser.parse("ff")["item"]["value"] == 255
        return weakref.ref(owner)

    _assert_collected(create_cycle())


@pytest.mark.parametrize("depth", [1, 2])
def test_composed_converter_owner_is_collectible(depth):
    class Decoder:
        @fp.with_pattern("[a-f0-9]+")
        def convert(self, text):
            return int(text, 16)

    def create_cycle():
        owner = Decoder()
        leaf = child = fp.compile("{value:Hex}", {"Hex": owner.convert})
        assert fp.composed_type(leaf)("ff")["value"] == 255
        for _ in range(depth - 1):
            child = fp.compile("{item:Child}", {"Child": fp.composed_type(child)})
        owner.parser = fp.compile_many(
            {"skip": "skip", "hex": "{item:Child}", "other": "{}"},
            {"Child": fp.composed_type(child)},
        )
        result = owner.parser.parse("ff")
        assert result.pattern_name == "hex"
        for _ in range(depth):
            result = result["item"]
        assert result["value"] == 255
        assert leaf.parse("ff")["value"] == 255
        return weakref.ref(owner)

    _assert_collected(create_cycle())


def test_manual_regex_composition_does_not_keep_child_converters_alive():
    class Decoder:
        @fp.with_pattern("[a-f0-9]+")
        def convert(self, text):
            return int(text, 16)

    def create_cycle():
        owner = Decoder()
        child = fp.compile("{n:Hex}", {"Hex": owner.convert})

        @fp.with_pattern(child.regex_subpattern, child.regex_capturing_group_count)
        def token(text):
            return text.upper()

        owner.parser = fp.compile_many({"hex": "{v:Token}"}, {"Token": token})
        assert owner.parser.parse("ff")["v"] == "FF"
        assert child.parse("ff")["n"] == 255
        return weakref.ref(owner)

    _assert_collected(create_cycle())


def test_shared_converter_rechecks_metadata_after_rejection():
    @fp.with_pattern("[xy]")
    def token(value):
        token.pattern = "x/y"
        return value

    parser = fp.compile_many(
        {"skip": "skip", "same": "{t:T}/{t:T}", "next": "{t:T}", "other": "{}"},
        {"T": token},
    )
    assert parser.parse("x/y").pattern_name == "next"


def test_per_entry_converter_snapshots():
    @fp.with_pattern("[0-9]+")
    def decimal(text):
        return int(text)

    @fp.with_pattern("[0-9]+")
    def hexadecimal(text):
        return int(text, 16)

    parser = fp.MultiFormatParser(
        [
            ("first", fp.compile("D {:Number}", {"Number": decimal})),
            ("literal", fp.compile("H 0")),
            ("last", fp.compile("H {:Number}", {"Number": hexadecimal})),
            ("other", fp.compile("{}")),
        ]
    )
    assert parser.parse("D 10")[0] == 10
    assert parser.parse("H 0").pattern_name == "literal"
    assert parser.parse("H 10")[0] == 16


def test_first_candidate_rejected_once():
    calls = []

    @fp.with_pattern("[0-9]+")
    def convert(text):
        calls.append(text)
        return int(text)

    parser = fp.compile_many(
        {"same": "{x:N}/{x:N}", "pair": "{:d}/{:d}", "other": "{}"}, {"N": convert}
    )
    assert parser.parse("1/2").pattern_name == "pair"
    assert calls == ["1", "2"]


def test_builtin_error_precedes_catch_all():
    parser = fp.compile_many({"date": "{day:ti}", "other": "{}"})
    with pytest.raises(ValueError) as caught:
        parser.parse("2024-02-31")
    assert caught.value.formatparse_context.path == ("day",)


def test_compilation_names_bad_entry_and_preserves_cause():
    with pytest.raises(ValueError, match="'broken'") as caught:
        fp.compile_many({"ok": "{}", "broken": "{v:d} {v:f}", "later": "{bad"})
    assert isinstance(caught.value.__cause__, fp.RepeatedNameError)


def test_invalid_arguments():
    with pytest.raises(TypeError, match="mapping"):
        fp.compile_many(["{}"])
    with pytest.raises(TypeError, match="name"):
        fp.compile_many({1: "{}"})
    with pytest.raises(ValueError, match="null byte"):
        fp.compile_many({"a": "a", "b": "b"}).parse("\0")
