"""Core parse API wrappers."""

from __future__ import annotations

import sys
from typing import (
    Any,
    Generator,
    Iterable,
    Iterator,
    List,
    Literal,
    Mapping,
    Optional,
    Sequence,
    TypeVar,
    Union,
    cast,
    overload,
)

from ._native import (
    FormatParser,
    Match,
    MultiFormatParser,
    ParseResult,
    Results,
    _BatchParser,
    _compile,
    _findall,
    _findall_iter,
    _parse,
    _parse_batch,
    _search,
)
from .exceptions import RepeatedNameError
from .types import BatchConversionError, ExtraTypes, ValidationMode, ValidatorMap
from .validation import ValidationPipeline, post_parse_validate


def compile(pattern: str, extra_types: Optional[ExtraTypes] = None) -> FormatParser:
    """Compile a pattern into a FormatParser for repeated use.

    Compiling a pattern allows you to reuse the same pattern multiple times
    without recompiling the regex, which improves performance for repeated
    parsing operations.

    Repeated ``compile`` calls with the same *pattern* and equivalent
    ``extra_types`` (same converter ``pattern`` and ``regex_group_count`` per
    name) share the same internal compiled-regex cache as :func:`parse`,
    :func:`search`, and :func:`findall`, so hot loops that call ``compile`` do
    not pay full pattern-to-regex compilation on every iteration (see
    `issue #29 <https://github.com/eddiethedean/formatparse/issues/29>`_).

    **Custom types:** keys are the *type names* used after ``:`` in fields (for example
    ``Number`` in ``{:Number}`` or ``{x:Number}``). Values are callables, usually from
    :func:`with_pattern`, which attach a ``pattern`` regex fragment and optional
    ``regex_group_count`` when the regex contains capturing parentheses. See the
    `Custom types guide <https://formatparse.readthedocs.io/en/latest/user_guides/custom_types.html>`_
    for examples with :func:`search` / :func:`findall` and for ``regex_group_count``.

    A compiled parser keeps its own mapping of names to converters. Each call to
    ``parser.parse`` checks the converters' current ``pattern`` and ``regex_group_count``.
    To replace a converter, pass an ``extra_types`` override to ``parser.parse`` or
    compile again with the updated mapping.

    To avoid rescanning the same string for null bytes, ``parser.parse`` may
    retain one built-in ``str`` of 1 to 64 KiB in UTF-8 until another string
    replaces it or the parser is released. If Python reuses a temporary
    string's memory address, the parser may retain a new string even on its
    first call. It always validates the new string before storing it. Only
    the same live object can skip validation on a later call. The shared
    pattern cache does not retain these inputs.

    :param pattern: Format specification pattern (e.g., ``"{name}: {age:d}"``)
    :type pattern: str
    :param extra_types: Optional mapping of custom type names to converters (see above)
    :type extra_types: dict, optional
    :returns: FormatParser object that can be used to parse strings
    :rtype: FormatParser
    :raises RepeatedNameError: If a repeated field name has mismatched types
    :raises PatternParseMismatch: For some malformed patterns (missing ``}`` after a field);
        subclass of :exc:`ValueError`. :func:`parse` returns ``None`` for the same pattern.
    :raises ValueError: If a required field is also a dictionary parent
        (for example, ``{a} {a[b]}``), or for other invalid patterns or internal errors

    **Pickling:** A :class:`FormatParser` only round-trips the pattern string.
    If you compiled with ``extra_types``, unpickling yields a parser **without**
    those converters; call :func:`compile` again with the same ``extra_types``
    if you need them after ``pickle.loads``.

    Example::

        >>> parser = compile("{name}: {age:d}")
        >>> result = parser.parse("Alice: 30")
        >>> result.named['name']
        'Alice'
        >>> result.named['age']
        30
        >>> result2 = parser.parse("Bob: 25")
        >>> result2.named['name']
        'Bob'
        >>> result2.named['age']
        25
    """
    try:
        return _compile(pattern, extra_types)
    except ValueError as e:
        if "Repeated name" in str(e) and "mismatched types" in str(e):
            raise RepeatedNameError(str(e)) from e
        raise


_PatternName = TypeVar("_PatternName", bound=str)


def compile_many(
    patterns: Mapping[_PatternName, str], extra_types: Optional[ExtraTypes] = None
) -> MultiFormatParser:
    """Compile named formats for repeated whole-string parsing.

    The mapping's iteration order sets priority. Call ``parse(string,
    case_sensitive=False)`` on the returned parser to get the first successful
    :class:`ParseResult`. Its ``pattern_name`` is the matching key. A mismatch
    tries the next format, while a conversion error propagates immediately.
    If no format matches, including when the mapping is empty, return ``None``.

    :param patterns: Names mapped to format strings, in priority order.
    :param extra_types: Custom converters shared by all formats, as in :func:`compile`.
    :raises ValueError: If a format fails to compile. The message names the
        failing entry and the original exception is available as ``__cause__``.
    """
    if not isinstance(patterns, Mapping):
        raise TypeError("patterns must be a mapping of names to format strings")
    entries = []
    for name in patterns:
        if not isinstance(name, str):
            raise TypeError(f"Pattern name must be a string, got {name!r}")
        pattern = patterns[name]
        try:
            parser = compile(pattern, extra_types)
        except Exception as exc:
            raise ValueError(f"Cannot compile pattern {name!r}: {exc}") from exc
        entries.append((name, parser))
    return MultiFormatParser(entries)


def parse(
    pattern: str,
    string: str,
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    validators: Optional[ValidatorMap] = None,
    pipeline: Optional[ValidationPipeline] = None,
    validation_mode: ValidationMode = "strict",
) -> Optional[ParseResult]:
    """Parse a string using a format specification.

    This function parses a string according to a format pattern and extracts
    named or positional fields from it. The pattern syntax is based on Python's
    format() function syntax. General numeric fields (``g`` and ``G``) return an
    exact Python ``int`` for plain integers and a ``float`` for numbers with a
    decimal point or exponent, infinity and NaN. For ordinal dates, ``%j`` must
    fall within the supplied year (or the current year if omitted). For example,
    ``parse("{dt:%Y/%j}", "2023/366")`` raises ``ValueError``.

    :param pattern: Format specification pattern (e.g., ``"{name}: {age:d}"``)
    :type pattern: str
    :param string: String to parse
    :type string: str
    :param extra_types: Optional mapping of custom type names (after ``:`` in the field)
        to callables, typically from :func:`with_pattern`. Uses the same compiled-parser
        cache as :func:`compile` (pattern plus per-name ``pattern`` /
        ``regex_group_count``). See the
        `Custom types guide <https://formatparse.readthedocs.io/en/latest/user_guides/custom_types.html>`_.
    :type extra_types: dict, optional
    :param case_sensitive: Whether matching should be case sensitive (default: False)
    :type case_sensitive: bool
    :param evaluate_result: Whether to evaluate and convert result types (default: True)
    :type evaluate_result: bool
    :param validators: Optional map of field key to validator; see :func:`apply_validators`.
    :param pipeline: Optional :class:`ValidationPipeline` (mutually exclusive with ``validators``).
    :param validation_mode: ``\"strict\"``, ``\"collect\"``, or ``\"lenient\"`` for validation.
    :returns: ParseResult object if match found, None otherwise
    :rtype: ParseResult or None
    :raises ValueError: If the pattern is invalid in a way that still raises from the native
        compiler (for example some unclosed nested format specs), if ``validation_mode``
        is invalid, or if both ``validators`` and ``pipeline`` are set. For a narrow class of
        malformed patterns (missing ``}`` after a field), this function returns ``None``
        while :func:`compile` raises :exc:`PatternParseMismatch`, which is a
        :exc:`ValueError` subclass (same split as the original ``parse`` library).
    :raises NotImplementedError: For unsupported pattern features (for example quoted dict keys).
    :raises ValidationError: If validation fails in strict mode
    :raises MultipleValidationErrors: If ``validation_mode='collect'`` and any validator fails

    Example::

        >>> result = parse("{name}: {age:d}", "Alice: 30")
        >>> result.named['name']
        'Alice'
        >>> result.named['age']
        30
        >>> result = parse("{}, {}", "Hello, World")
        >>> result.fixed
        ('Hello', 'World')
    """
    r = _parse(pattern, string, extra_types, case_sensitive, evaluate_result)
    return post_parse_validate(
        r,
        validators=validators,
        pipeline=pipeline,
        validation_mode=validation_mode,
    )


def parse_with_validation(
    parser: FormatParser,
    string: str,
    pipeline: ValidationPipeline,
    *,
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    validation_mode: ValidationMode = "strict",
) -> Optional[ParseResult]:
    """Parse ``string`` with a compiled ``parser``, then run ``pipeline``.

    Equivalent to applying ``pipeline`` to the result of ``parser.parse(...)`` with
    the same ``case_sensitive``, ``extra_types``, and ``evaluate_result`` defaults as
    :func:`parse`. Use :func:`parse` or :meth:`ValidatedParser.parse` when you pass a
    ``validators`` map instead of a :class:`ValidationPipeline`.

    :param parser: Output of :func:`compile`.
    :type parser: FormatParser
    :param string: Text to parse.
    :type string: str
    :param pipeline: Validation pipeline (required).
    :type pipeline: ValidationPipeline
    :param extra_types: Same as :func:`parse` (custom type converters).
    :type extra_types: dict, optional
    :param case_sensitive: Same default as :func:`parse` (``False``).
    :type case_sensitive: bool
    :param evaluate_result: Whether to convert captured values (default ``True``).
    :type evaluate_result: bool
    :param validation_mode: Passed to :meth:`ValidationPipeline.apply`.
    :type validation_mode: str
    :returns: Same as :meth:`FormatParser.parse` after validation, or ``None`` if parse failed.
        In ``lenient`` mode, validation failures emit :exc:`ValidationWarning` and do not raise.
    :raises ValidationError: In ``strict`` mode when validation fails.
    :raises MultipleValidationErrors: In ``collect`` mode when validation fails.
    """
    r = parser.parse(string, case_sensitive, extra_types, evaluate_result)
    return pipeline.apply(r, mode=validation_mode)


class ValidatedParser:
    """Thin wrapper around :class:`FormatParser` with optional ``validators`` / ``pipeline`` on :meth:`parse`.

    Also provides :meth:`parse_with_validation` for the compile-once + pipeline case.

    Other attributes and methods are forwarded to the inner parser (e.g. ``search``,
    ``pattern``). Use when you compile once and want the same validation ergonomics
    as :func:`parse` keyword arguments.
    """

    __slots__ = ("_parser",)

    def __init__(self, parser: FormatParser) -> None:
        object.__setattr__(self, "_parser", parser)

    def __getattr__(self, name: str) -> Any:
        return getattr(self._parser, name)

    def parse(
        self,
        string: str,
        case_sensitive: bool = False,
        extra_types: Optional[ExtraTypes] = None,
        evaluate_result: bool = True,
        *,
        validators: Optional[ValidatorMap] = None,
        pipeline: Optional[ValidationPipeline] = None,
        validation_mode: ValidationMode = "strict",
    ) -> Optional[ParseResult]:
        """Parse ``string`` with optional ``validators`` or ``pipeline`` (same rules as :func:`parse`).

        :param string: Text to parse.
        :type string: str
        :param case_sensitive: Whether matching is case sensitive (default ``False``).
        :type case_sensitive: bool
        :param extra_types: Custom type converters (same as :func:`parse`).
        :type extra_types: dict, optional
        :param evaluate_result: Whether to convert captured values (default ``True``).
        :type evaluate_result: bool
        :param validators: Per-field validator map (mutually exclusive with ``pipeline``).
        :type validators: dict, optional
        :param pipeline: :class:`ValidationPipeline` (mutually exclusive with ``validators``).
        :type pipeline: ValidationPipeline, optional
        :param validation_mode: ``\"strict\"``, ``\"collect\"``, or ``\"lenient\"``.
        :type validation_mode: str
        :raises ValueError: If ``validation_mode`` is invalid, even without validators.
        """
        r = self._parser.parse(string, case_sensitive, extra_types, evaluate_result)
        return post_parse_validate(
            r,
            validators=validators,
            pipeline=pipeline,
            validation_mode=validation_mode,
        )

    def parse_with_validation(
        self,
        string: str,
        pipeline: ValidationPipeline,
        *,
        extra_types: Optional[ExtraTypes] = None,
        case_sensitive: bool = False,
        evaluate_result: bool = True,
        validation_mode: ValidationMode = "strict",
    ) -> Optional[ParseResult]:
        """Parse ``string`` with the inner parser, then ``pipeline``.

        Same as :func:`parse_with_validation` on the wrapped :class:`FormatParser`.

        :param string: Text to parse.
        :type string: str
        :param pipeline: Validation pipeline (required).
        :type pipeline: ValidationPipeline
        :param extra_types: Custom type converters.
        :type extra_types: dict, optional
        :param case_sensitive: Whether matching is case sensitive (default ``False``).
        :type case_sensitive: bool
        :param evaluate_result: Whether to convert captured values (default ``True``).
        :type evaluate_result: bool
        :param validation_mode: ``\"strict\"``, ``\"collect\"``, or ``\"lenient\"``.
        :type validation_mode: str
        """
        return parse_with_validation(
            self._parser,
            string,
            pipeline,
            extra_types=extra_types,
            case_sensitive=case_sensitive,
            evaluate_result=evaluate_result,
            validation_mode=validation_mode,
        )


_BatchResults = List[Optional[ParseResult]]
_BatchMatches = List[Optional[Match]]
_BatchOutcome = Union[ParseResult, BatchConversionError, None]
_BatchOutcomes = List[_BatchOutcome]
_EagerBatchList = Union[_BatchResults, _BatchOutcomes]
_EagerBatchStream = Generator[_BatchOutcome, None, None]
_BatchList = Union[_EagerBatchList, _BatchMatches]
_BatchStream = Generator[Union[_BatchOutcome, Match], None, None]
_ResultStream = Generator[Optional[ParseResult], None, None]
_MatchStream = Generator[Optional[Match], None, None]
_UncollectedList = Union[_BatchResults, _BatchMatches]
_UncollectedStream = Union[_ResultStream, _MatchStream]


class _BatchValues(dict):
    """Weak-referenceable storage for converter values on PyPy."""


def _stream_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes],
    case_sensitive: bool,
    evaluate_result: bool,
    collect_errors: bool,
    workers: int,
) -> _BatchStream:
    # Keep converters visible to Python's GC even when one owns the stream.
    converters = None if extra_types is None else dict(extra_types)
    batch = _BatchParser(
        pattern, converters, case_sensitive, evaluate_result, collect_errors, workers
    )
    try:
        storage = (
            _BatchValues
            if sys.implementation.name == "pypy" and converters and evaluate_result
            else None
        )
        source = iter(strings)
        start = 0
        while True:
            results, error, done = batch.read_chunk(source, start, converters, storage)
            start += len(results)
            if converters and evaluate_result:
                # Release each converter output as soon as the caller takes it.
                results.reverse()
                while results:
                    yield results.pop()
            else:
                yield from results
            if error is not None:
                raise error
            if done:
                return
            del results
    finally:
        batch.close()


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: Literal[True] = True,
    *,
    collect_errors: Literal[False] = False,
    stream: Literal[False] = False,
    workers: int = 1,
) -> _BatchResults: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: Literal[True] = True,
    *,
    collect_errors: Literal[False] = False,
    stream: Literal[True],
    workers: int = 1,
) -> _ResultStream: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: Literal[True] = True,
    *,
    collect_errors: Literal[False] = False,
    stream: bool,
    workers: int = 1,
) -> Union[_BatchResults, _ResultStream]: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes],
    case_sensitive: bool,
    evaluate_result: Literal[False],
    *,
    collect_errors: Literal[False] = False,
    stream: Literal[False] = False,
    workers: int = 1,
) -> _BatchMatches: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    *,
    evaluate_result: Literal[False],
    collect_errors: Literal[False] = False,
    stream: Literal[False] = False,
    workers: int = 1,
) -> _BatchMatches: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes],
    case_sensitive: bool,
    evaluate_result: Literal[False],
    *,
    collect_errors: Literal[False] = False,
    stream: Literal[True],
    workers: int = 1,
) -> _MatchStream: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    *,
    evaluate_result: Literal[False],
    collect_errors: Literal[False] = False,
    stream: Literal[True],
    workers: int = 1,
) -> _MatchStream: ...


# The literal stream modes above already cover the intersections with
# the bool evaluate_result fallbacks. Require an explicit False here,
# whether it is passed positionally or by keyword.
@overload
def parse_batch(  # type: ignore[overload-overlap]
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes],
    case_sensitive: bool,
    evaluate_result: Literal[False],
    *,
    collect_errors: Literal[False] = False,
    stream: bool,
    workers: int = 1,
) -> Union[_BatchMatches, _MatchStream]: ...


@overload
def parse_batch(  # type: ignore[overload-overlap]
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    *,
    evaluate_result: Literal[False],
    collect_errors: Literal[False] = False,
    stream: bool,
    workers: int = 1,
) -> Union[_BatchMatches, _MatchStream]: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: Literal[True],
    stream: Literal[False] = False,
    workers: int = 1,
) -> _BatchOutcomes: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: Literal[True],
    stream: Literal[True],
    workers: int = 1,
) -> _EagerBatchStream: ...


# The literal evaluate_result=True, collect_errors=False overloads above
# handle the overlap with dynamic stream and collection flags below.
@overload
def parse_batch(  # type: ignore[overload-overlap]
    pattern: str,
    strings: Iterable[str],
    extra_types: ExtraTypes | None = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: Literal[False] = False,
    stream: Literal[False] = False,
    workers: int = 1,
) -> _UncollectedList: ...


@overload
def parse_batch(  # type: ignore[overload-overlap]
    pattern: str,
    strings: Iterable[str],
    extra_types: ExtraTypes | None = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: Literal[False] = False,
    stream: Literal[True],
    workers: int = 1,
) -> _UncollectedStream: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: ExtraTypes | None = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: Literal[False] = False,
    stream: bool,
    workers: int = 1,
) -> _UncollectedList | _UncollectedStream: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: Literal[True] = True,
    *,
    collect_errors: bool = False,
    stream: Literal[False] = False,
    workers: int = 1,
) -> _EagerBatchList: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: Literal[True] = True,
    *,
    collect_errors: bool = False,
    stream: Literal[True],
    workers: int = 1,
) -> _EagerBatchStream: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: Literal[True] = True,
    *,
    collect_errors: bool = False,
    stream: bool,
    workers: int = 1,
) -> Union[_EagerBatchList, _EagerBatchStream]: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: bool = False,
    stream: Literal[False] = False,
    workers: int = 1,
) -> _BatchList: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: bool = False,
    stream: Literal[True],
    workers: int = 1,
) -> _BatchStream: ...


@overload
def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: bool = False,
    stream: bool,
    workers: int = 1,
) -> Union[_BatchList, _BatchStream]: ...


def parse_batch(
    pattern: str,
    strings: Iterable[str],
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: bool = False,
    stream: bool = False,
    workers: int = 1,
) -> Union[_BatchList, _BatchStream]:
    """Parse complete records in input order with one compiled pattern.

    The default returns a list and validates all input before conversion.
    With ``stream=True``, iteration starts on the first ``next()``. Each record
    yields a result or ``None`` for a mismatch. Ordinary record errors raise
    after earlier results have been yielded. Interrupts and resource limits
    propagate immediately, even during read-ahead. Close the generator when
    stopping early to release workers and discard any buffered results.

    By default, the first conversion exception stops the batch. With
    ``collect_errors=True``, a :class:`BatchConversionError` replaces the
    failed result and parsing continues with the next row. Use ``is None``
    to select only mismatches for a fallback pattern. Input validation,
    compilation errors and resource limits still abort the batch.

    :param pattern: Format specification pattern
    :param strings: Iterable of strings, one complete record per string
    :param extra_types: Same as :func:`parse`
    :param case_sensitive: Same as :func:`parse`
    :param evaluate_result: Same as :func:`parse`
    :param collect_errors: Return conversion failures alongside results.
        Requires ``evaluate_result=True``.
    :param stream: Return a generator instead of a list.
    :param workers: Positive integer limiting native matching threads. The
        default (1) reads one record at a time when streaming. Larger values
        process up to 64 records at once with at most 64 workers. Converters
        always run sequentially on the calling thread.
    :returns: A list or generator of results, deferred matches (when
        ``evaluate_result=False``), mismatches or collected errors.
    :raises ValueError: For nonpositive workers or collecting errors with deferred evaluation.
    :raises PatternParseMismatch: For malformed patterns such as a missing
        closing brace when collecting errors. The default mode returns a
        list of ``None`` for these patterns, like :func:`parse`.

    Example::

        >>> out = parse_batch("{:d}", ["1", "2", "x"])
        >>> out[0].fixed[0]
        1
        >>> out[2] is None
        True
    """
    builtin_rows = type(strings) is list or type(strings) is tuple
    if not builtin_rows and isinstance(strings, (str, bytes)):
        raise TypeError("expected a sequence of strings, not a single str")
    if not isinstance(workers, int) or isinstance(workers, bool):
        raise TypeError("workers must be an integer")
    if workers < 1:
        raise ValueError("workers must be positive")
    if stream:
        if collect_errors and not evaluate_result:
            raise ValueError("collect_errors requires evaluate_result=True")
        return _stream_batch(
            pattern,
            strings,
            extra_types,
            case_sensitive,
            evaluate_result,
            collect_errors,
            workers,
        )
    # Only exact built-ins can skip list(): subclasses may override iteration.
    rows = cast("Sequence[str]", strings) if builtin_rows else list(strings)
    return _parse_batch(
        pattern,
        rows,
        extra_types,
        case_sensitive,
        evaluate_result,
        collect_errors=collect_errors,
        workers=workers,
    )


def search(
    pattern: str,
    string: str,
    pos: int = 0,
    endpos: Optional[int] = None,
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = True,
    evaluate_result: bool = True,
) -> Optional[ParseResult]:
    """Search for a pattern anywhere in a string.

    Unlike parse(), which matches the entire string, search() finds the first
    occurrence of the pattern anywhere within the string.

    :param pattern: Format specification pattern
    :type pattern: str
    :param string: String to search
    :type string: str
    :param pos: Start position for search as a Unicode character index (default: 0)
    :type pos: int
    :param endpos: End position for search as a Unicode character index (default: end of string)
    :type endpos: int, optional
    :param extra_types: Same semantics as :func:`parse` (custom types / cache); see
        `Custom types guide <https://formatparse.readthedocs.io/en/latest/user_guides/custom_types.html>`_.
    :type extra_types: dict, optional
    :param case_sensitive: Whether matching should be case sensitive (default: True)
    :type case_sensitive: bool
    :param evaluate_result: Whether to evaluate and convert result types (default: True)
    :type evaluate_result: bool
    :returns: ParseResult object if match found, None otherwise
    :rtype: ParseResult or None
    :raises ValueError: If pattern is invalid

    Example::

        >>> result = search("age: {age:d}", "Name: Alice, age: 30, City: NYC")
        >>> result.named['age']
        30
        >>> result = search("age: {age:d}", "No age here")
        >>> result is None
        True
    """
    # Negative bounds count from the end, as in string[pos:endpos] (#226)
    if pos < 0:
        pos = max(len(string) + pos, 0)
    if pos > len(string):
        return None

    # Validate endpos parameter
    if endpos is not None:
        if endpos < 0:
            endpos = max(len(string) + endpos, 0)
        if endpos > len(string):
            endpos = len(string)
        if endpos < pos:
            return None

    return _search(
        pattern, string, pos, endpos, extra_types, case_sensitive, evaluate_result
    )


def findall(
    pattern: str,
    string: str,
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    max_matches: Optional[int] = None,
) -> Union[Results, List[Any]]:
    """Find all matches of a pattern in a string.

    Searches for all non-overlapping occurrences of the pattern in the string.
    Returns a list-like :class:`Results` when the fast Rust path applies (no
    ``extra_types``, ``evaluate_result`` is True, and no nested dict field names).
    Otherwise returns a plain Python ``list`` of :class:`ParseResult` or
    :class:`Match` objects (same values as the original ``parse`` library).

    :param pattern: Format specification pattern
    :type pattern: str
    :param string: String to search
    :type string: str
    :param extra_types: Same semantics as :func:`parse`. When provided, the Rust fast
        path that returns :class:`Results` is disabled and a Python ``list`` is built
        instead (see returns below). See the
        `Custom types guide <https://formatparse.readthedocs.io/en/latest/user_guides/custom_types.html>`_.
    :type extra_types: dict, optional
    :param case_sensitive: Whether matching should be case sensitive (default: False)
    :type case_sensitive: bool
    :param evaluate_result: Whether to evaluate and convert result types (default: True)
    :type evaluate_result: bool
    :param max_matches: Stop after this many matches (default: no limit). Useful for
        untrusted input; see the Security guide in the project docs (``docs/security.rst``).
    :type max_matches: int, optional
    :returns: ``Results`` (preferred) or ``list`` of matches, depending on options
    :rtype: Results | list

    Example::

        >>> results = findall("ID:{id:d}", "ID:1 ID:2 ID:3")
        >>> len(results)
        3
        >>> results[0].named['id']
        1
        >>> results[1].named['id']
        2
        >>> results[2].named['id']
        3
        >>> for result in results:
        ...     print(result.named['id'])
        1
        2
        3
    """
    return _findall(
        pattern,
        string,
        extra_types,
        case_sensitive,
        evaluate_result,
        max_matches,
    )


def findall_iter(
    pattern: str,
    string: str,
    extra_types: Optional[ExtraTypes] = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    max_matches: Optional[int] = None,
) -> Iterator[Any]:
    """Yield non-overlapping matches for ``pattern`` in ``string``, one at a time.

    Semantics match :func:`findall` (same ``extra_types``, ``case_sensitive``, and
    ``evaluate_result``), but each step converts at most one match. This lowers peak
    memory when you stream results instead of building a full :class:`Results` or list.

    This is a **partial** answer to `issue #13 <https://github.com/eddiethedean/formatparse/issues/13>`_:
    it does **not** implement arbitrary chunked file reads with backtracking across
    chunk boundaries. For logs, a common pattern is line-sized strings (matches must not
    span lines)::

        parser = compile("ID:{id:d}")
        with open("log.txt") as f:
            for line in f:
                for m in parser.findall_iter(line.strip()):
                    process(m.named["id"])

    :param pattern: Format specification pattern
    :type pattern: str
    :param string: String to search within
    :type string: str
    :param max_matches: Stop after this many non-overlapping matches (default: no limit).
    :type max_matches: int, optional
    :param extra_types: Same as :func:`findall`.
    :type extra_types: dict, optional
    :param case_sensitive: Same default as :func:`findall` (``False``).
    :type case_sensitive: bool
    :param evaluate_result: Same as :func:`findall` (default ``True``).
    :type evaluate_result: bool

    :returns: Iterator of :class:`ParseResult` or :class:`Match` (same as ``findall``)
    """
    return _findall_iter(
        pattern,
        string,
        extra_types,
        case_sensitive,
        evaluate_result,
        max_matches,
    )
