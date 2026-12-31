from types import BuiltinMethodType as _BuiltinMethodType
from types import MethodType as _MethodType
from weakref import WeakKeyDictionary as _WeakKeys
from weakref import WeakValueDictionary as _WeakValues


def _same_converter(left, right):
    # A bound method is recreated on attribute access. Avoid calling an
    # arbitrary converter's __eq__ or hashing its (possibly unhashable) owner.
    if left is right:
        return True
    if type(left) is _MethodType and type(right) is _MethodType:
        return left.__self__ is right.__self__ and left.__func__ is right.__func__
    if type(left) is _BuiltinMethodType and type(right) is _BuiltinMethodType:
        return left.__self__ is right.__self__ and left == right
    return False


class _ScanPass:
    """Progress for one converter mapping, shared by overlapping matches."""

    def __init__(self, live):
        self.progress = None
        self._live = live
        self._saved = _WeakKeys()

    def window(self, start):
        # A stream can discard an item before a later retry crosses into it.
        # Only keep offsets and pending results for items still in use.
        item = self._live.get(start)
        if item is None:
            return None
        return self._saved.setdefault(item, {})


class Match:
    """A deferred result. Keep the converter mapping visible to Python's GC."""

    __slots__ = ("__weakref__", "_converters", "_raw", "_scan")

    def __init__(self, raw, converters, scan=None):
        self._raw = raw
        self._converters = converters
        self._scan = None
        if scan is not None:
            self._scan, start = scan
            if "live" not in self._scan:
                self._scan["live"] = _WeakValues()
            self._scan["live"][start] = self

    @property
    def pattern(self):
        return self._raw.pattern

    @property
    def span(self):
        return self._raw.span

    def evaluate_result(self, *, extra_types=None):
        converters = self._converters
        if extra_types is not None:
            converters = dict(converters or {}, **extra_types)
        state = None
        if self._scan is not None:
            if extra_types is None:
                if "default" not in self._scan:
                    self._scan["default"] = _ScanPass(self._scan["live"])
                state = self._scan["default"]
            else:
                previous = self._scan.get("converters")
                if (
                    previous is None
                    or previous.keys() != converters.keys()
                    or any(
                        not _same_converter(previous[k], v)
                        for k, v in converters.items()
                    )
                ):
                    self._scan["converters"] = converters
                    self._scan["override"] = _ScanPass(self._scan["live"])
                state = self._scan["override"]
        return self._raw.evaluate_result(extra_types=converters, _state=state)


# Registered by the extension before it executes this module.
_MultiFormatParser: type


class _NamedParseResult(globals()["ParseResult"]):
    """Keep a str subclass that may point back to this result visible to GC."""

    __slots__ = ("_name",)

    def __new__(cls, name):
        result = super().__new__(cls, (), {})
        result._name = name
        return result

    @property
    def pattern_name(self):
        return self._name


class MultiFormatParser:
    """Compiled named formats in priority order. Build with ``formatparse.compile_many``."""

    __slots__ = ("_converters", "_names", "_raw")

    def __init__(self, entries):
        # Both a str subclass and a bound converter can refer back to this
        # parser. Keep those references visible to Python's GC, including PyPy.
        names = []
        parsers = []
        for name, parser in entries:
            if not isinstance(name, str):
                raise TypeError("Pattern name must be a string")
            names.append(name)
            parsers.append(parser)
        # Passing a tuple to the extension can pin its items on PyPy.
        self._names = names
        converters = {}
        self._raw = _MultiFormatParser(parsers, converters)  # noqa: F821
        self._converters = converters or None

    def parse(self, string, case_sensitive=False):
        """Return the first successful ParseResult with its pattern_name, or None.

        A conversion error stops matching immediately.
        """
        return self._raw.parse(string, case_sensitive, self._names, self._converters)


class FindallIter:
    """Yield non-overlapping matches one at a time from a single input string.

    Use findall_iter() to avoid building the full list of matches. Each call
    scans one string, so matches cannot span separate chunks of input.
    """

    # A converter can own this iterator. Keep both mappings visible to the GC.
    __slots__ = ("_converters", "_raw", "_stream")

    def __init__(self, raw, converters):
        self._raw = raw
        self._stream = {}
        self._converters = converters

    def __iter__(self):
        return self

    def __next__(self):
        try:
            item = self._raw._next(self._stream, self._converters)
        except StopIteration as exc:
            err = RuntimeError(f"converter raised StopIteration: {exc}")
            if hasattr(exc, "formatparse_context"):
                err.formatparse_context = exc.formatparse_context
            raise err from exc
        if item is None:
            self._stream.clear()
            raise StopIteration
        return item

    def __repr__(self):
        return "<FindallIter>"
