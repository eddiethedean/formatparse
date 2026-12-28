class Match:
    """A deferred result. Keep the converter mapping visible to Python's GC."""

    __slots__ = ("_converters", "_raw")

    def __init__(self, raw, converters):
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
        return self._raw.evaluate_result(extra_types=converters)
