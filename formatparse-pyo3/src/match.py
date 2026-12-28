class Match:
    """A deferred result. Keep the converter mapping visible to Python's GC."""

    __slots__ = ("_converters", "_raw", "_scan")

    def __init__(self, raw, converters, scan=None):
        self._scan = scan
        self._raw = raw
        self._converters = converters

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
            # Share progress only for the same callable identities. Keep the
            # default pass and one override pass, even for unhashable callables.
            if extra_types is None:
                state = self._scan.setdefault("default", {})
            else:
                previous = self._scan.get("converters")
                if (
                    previous is None
                    or previous.keys() != converters.keys()
                    or any(previous[k] is not v for k, v in converters.items())
                ):
                    self._scan["converters"] = converters
                    self._scan["override"] = {}
                state = self._scan["override"]
        return self._raw.evaluate_result(extra_types=converters, _state=state)
