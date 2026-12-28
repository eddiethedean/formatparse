"""Inspect the compiled layout before parsing a sample (#243)."""

from datetime import date

import formatparse as fp


def test_metadata_uses_output_keys_in_capture_order():
    parser = fp.compile("{user-id} {person[age]:d} {person.name} {user-id}")
    fields = parser.capture_metadata
    assert [(f["key"], f["path"], f["occurrence"]) for f in fields] == [
        ("user-id", ("user-id",), 0),
        ("person[age]", ("person", "age"), 0),
        ("person.name", ("person.name",), 0),
        ("user-id", ("user-id",), 1),
    ]
    result = parser.parse("A 42 Ada A")
    assert result.named == {"user-id": "A", "person": {"age": 42}, "person.name": "Ada"}
    assert {f["path"] for f in fields} == set(result.path_spans)


def test_inline_children_have_absolute_paths_and_local_indices():
    parser = fp.compile("{} {person:{name}|{age:d}|{addr[zip]:{:w}}}")
    parent = parser.capture_metadata[1]
    assert parent["format_spec"] == "{name}|{age:d}|{addr[zip]:{:w}}"
    name, age, address = parent["children"]
    assert name["path"] == ("person", "name")
    assert age["path"] == ("person", "age")
    assert age["format_spec"] == "d"
    assert age["children"] == []
    (code,) = address["children"]
    assert code["key"] == 0
    assert code["path"] == ("person", "addr", "zip", 0)
    assert code["path"] in parser.parse("id Ada|42|AB").path_spans
    parent["children"].clear()
    assert len(parser.capture_metadata[1]["children"]) == 3


def test_escaped_literals_positions_and_original_specifications():
    assert fp.compile("{{literal}}").capture_metadata == []
    parser = fp.compile("{{x}} {} {3:d} {result:界>8.2f} {3:d} {a[b]!r:d}")
    assert [(f["key"], f["format_spec"]) for f in parser.capture_metadata] == [
        (0, ""),
        (1, "d"),
        ("result", "界>8.2f"),
        (2, "d"),
        ("a[b]", "d"),
    ]
    assert parser.parse("{x} ok 1 2.20 1 5").fixed == ("ok", 1, 1)


def test_optional_captures_describe_the_full_layout():
    parser = fp.compile("{prefix?} {value:d}")
    prefix, value = parser.capture_metadata
    assert prefix["optional"] and not value["optional"]
    assert prefix["format_spec"] == ""
    assert parser.parse("3").named == {"value": 3}


def test_metadata_never_calls_or_reinspects_a_converter():
    class Converter:
        reads = 0

        @property
        def pattern(self):
            self.reads += 1
            return r"\w+"

        def __call__(self, text):
            raise AssertionError("introspection must not run the converter")

    converter = Converter()
    parser = fp.compile(
        "{x:Item} {n:d}", extra_types={"Item": converter, "d": converter}
    )
    before = converter.reads
    custom, overridden = parser.capture_metadata
    assert custom["format_spec"] == "Item"
    assert custom["children"] is None
    assert overridden["children"] is None
    assert converter.reads == before


def test_inline_captures_inherit_compile_time_overrides():
    pattern = "{person:{age:d}}"
    parser = fp.compile(pattern, {"d": lambda text: {"number": int(text)}})
    age = parser.capture_metadata[0]["children"][0]
    assert parser.parse("42")["person"]["age"] == {"number": 42}
    assert age["children"] is None

    # The same layout without the override still has a built-in leaf.
    plain = fp.compile(pattern)
    assert plain.capture_metadata[0]["children"][0]["children"] == []


def test_only_standalone_strftime_uses_the_converter():
    calls = []

    def year(text):
        calls.append(text)
        return {"year": int(text)}

    parser = fp.compile("{day:%Y}-{day:%m}-{day:%d}|{other:%Y}", {"strftime": year})
    fields = parser.capture_metadata
    assert calls == []
    assert parser.parse("2024-02-29|2025").named == {
        "day": date(2024, 2, 29),
        "other": {"year": 2025},
    }
    assert calls == ["2025"]
    assert [field["children"] for field in fields] == [[], [], [], None]
