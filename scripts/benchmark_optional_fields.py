"""Run with python -m scripts.benchmark_optional_fields on a release build."""

from functools import partial
from statistics import median
from timeit import repeat

import formatparse as fp


def main():
    native = fp.compile("{title?}, {id:d}, {city?}").parse
    alternatives = [
        fp.compile(pattern).parse
        for pattern in (
            "{title}, {id:d}, {city}",
            "{title}, {id:d}",
            "{id:d}, {city}",
            "{id:d}",
        )
    ]

    def explicit(text):
        for parse in alternatives:
            result = parse(text)
            if result is not None:
                return result
        return None

    for text in ("Dr, 42, London", "Dr, 42", "42", "miss"):
        actual, expected = native(text), explicit(text)
        if expected is None:
            assert actual is None
        else:
            assert actual.named == expected.named
            assert actual.spans == expected.spans
        for label, parse in (("native", native), ("loop", explicit)):
            times = repeat(partial(parse, text), number=20000, repeat=7)
            print(f"{text:16} {label:6} {median(times) * 1e9 / 20000:7.0f} ns/parse")


if __name__ == "__main__":
    main()
