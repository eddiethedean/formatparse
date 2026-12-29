"""Type stubs for the native ``_formatparse`` extension (PyO3)."""

from collections.abc import Hashable, Iterable, Iterator, Mapping, Sequence
from typing import Any, SupportsIndex

from formatparse.types import BatchConversionError, CaptureMetadata

class OptionalFieldLimitError(RuntimeError): ...
class PatternParseMismatch(ValueError): ...

class ParseResult:
    named: dict[str, Any]
    span: tuple[int, int]
    @property
    def pattern_name(self) -> str | None: ...
    @property
    def fixed(self) -> tuple[Any, ...]: ...
    @property
    def start(self) -> int: ...
    @property
    def end(self) -> int: ...
    @property
    def spans(self) -> dict[Hashable, tuple[int, int]]: ...
    @property
    def field_spans(self) -> dict[str, tuple[int, int]]: ...
    def spans_for(self, name: str) -> list[tuple[int, int]]: ...
    @property
    def path_spans(self) -> dict[tuple[str | int, ...], tuple[int, int]]: ...
    def __getitem__(self, key: SupportsIndex | str | slice) -> Any: ...
    def __contains__(self, key: object) -> bool: ...

class Format:
    def format(self, *args: Any) -> str: ...

class FormatParser:
    def __init__(
        self, pattern: str | None = None, extra_types: Mapping[str, Any] | None = None
    ) -> None: ...
    def parse(
        self,
        string: str,
        case_sensitive: bool = False,
        extra_types: Mapping[str, Any] | None = None,
        evaluate_result: bool = True,
    ) -> ParseResult | None: ...
    def is_match(
        self,
        string: str,
        case_sensitive: bool = False,
        extra_types: Mapping[str, Any] | None = None,
    ) -> bool: ...
    def count_matches(
        self,
        string: str,
        case_sensitive: bool = False,
        extra_types: Mapping[str, Any] | None = None,
    ) -> int: ...
    def match_mask(
        self,
        strings: Iterable[str],
        case_sensitive: bool = False,
        extra_types: Mapping[str, Any] | None = None,
    ) -> list[bool]: ...
    def search(
        self,
        string: str,
        case_sensitive: bool = True,
        extra_types: Mapping[str, Any] | None = None,
        evaluate_result: bool = True,
    ) -> ParseResult | None: ...
    def findall_iter(
        self,
        string: str,
        case_sensitive: bool = False,
        extra_types: Mapping[str, Any] | None = None,
        evaluate_result: bool = True,
        max_matches: int | None = None,
    ) -> FindallIter: ...
    @property
    def named_fields(self) -> list[str]: ...
    @property
    def capture_metadata(self) -> list[CaptureMetadata]: ...
    @property
    def field_constraints(self) -> list[dict[str, Any]]: ...
    def _for_composition(self) -> tuple[FormatParser, dict[str, Any] | None]: ...
    @property
    def regex_subpattern(self) -> str: ...
    @property
    def regex_capturing_group_count(self) -> int: ...
    @property
    def _expression(self) -> str: ...
    @property
    def format(self) -> Format: ...
    def __getstate__(self) -> dict[str, Any]: ...
    def __setstate__(self, state: dict[str, Any]) -> None: ...

class MultiFormatParser:
    def __init__(self, entries: Sequence[tuple[str, FormatParser]]) -> None: ...
    def parse(
        self, string: str, case_sensitive: bool = False
    ) -> ParseResult | None: ...

class FindallIter:
    def __iter__(self) -> Iterator[ParseResult]: ...
    def __next__(self) -> ParseResult | None: ...

class Results:
    def __len__(self) -> int: ...
    def __getitem__(self, key: int | slice) -> Any: ...
    def __iter__(self) -> Iterator[Any]: ...

class Match:
    pattern: str
    span: tuple[int, int]
    def evaluate_result(
        self, *, extra_types: Mapping[str, Any] | None = None
    ) -> ParseResult | None: ...

class FixedTzOffset:
    def __init__(self, offset_minutes: int, name: str) -> None: ...
    def utcoffset(self, dt: Any = None) -> Any: ...
    def dst(self, dt: Any = None) -> Any: ...
    def tzname(self, dt: Any = None) -> str: ...

def parse(
    pattern: str,
    string: str,
    extra_types: Mapping[str, Any] | None = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
) -> ParseResult | None: ...

class _BatchParser:
    def __init__(
        self,
        pattern: str,
        extra_types: Mapping[str, Any] | None,
        case_sensitive: bool,
        evaluate_result: bool,
        collect_errors: bool,
        workers: int,
    ) -> None: ...
    def read_chunk(
        self,
        source: Iterator[str],
        start: int,
        extra_types: Mapping[str, Any] | None,
    ) -> tuple[
        list[Any],
        BaseException | None,
        bool,
    ]: ...
    @staticmethod
    def restore(item: Any) -> ParseResult | BatchConversionError | None: ...
    def close(self) -> None: ...

def parse_batch(
    pattern: str,
    strings: Sequence[str],
    extra_types: Mapping[str, Any] | None = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    *,
    collect_errors: bool = False,
    workers: int = 1,
) -> (
    list[ParseResult | None]
    | list[Match | None]
    | list[ParseResult | BatchConversionError | None]
): ...
def search(
    pattern: str,
    string: str,
    pos: int = 0,
    endpos: int | None = None,
    extra_types: Mapping[str, Any] | None = None,
    case_sensitive: bool = True,
    evaluate_result: bool = True,
) -> ParseResult | None: ...
def findall(
    pattern: str,
    string: str,
    extra_types: Mapping[str, Any] | None = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    max_matches: int | None = None,
) -> Results: ...
def findall_iter(
    pattern: str,
    string: str,
    extra_types: Mapping[str, Any] | None = None,
    case_sensitive: bool = False,
    evaluate_result: bool = True,
    max_matches: int | None = None,
) -> FindallIter: ...
def compile(
    pattern: str, extra_types: Mapping[str, Any] | None = None
) -> FormatParser: ...
def extract_format(
    format_string: str, _match_dict: dict[str, Any] | None = None
) -> dict[str, Any]: ...
