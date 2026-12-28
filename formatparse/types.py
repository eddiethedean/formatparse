"""Type aliases and protocols for formatparse."""

from __future__ import annotations

from dataclasses import dataclass
from typing import (
    Any,
    Callable,
    Dict,
    List,
    Literal,
    Optional,
    Protocol,
    Tuple,
    TypedDict,
    Union,
)


class ConverterProtocol(Protocol):
    """Protocol for custom type converter functions."""

    pattern: str
    regex_group_count: int

    def __call__(self, text: str) -> Any:
        """Convert a text string to a value."""
        ...


ExtraTypes = Dict[str, ConverterProtocol]


class _CaptureDetails:
    path: Tuple[Union[str, int], ...]

    def __post_init__(self) -> None:
        if not self.path:
            raise ValueError("A conversion error requires a non-empty capture path")

    @property
    def field(self) -> Union[str, int]:
        """Return the innermost field name or positional index."""
        return self.path[-1]


@dataclass(frozen=True)
class ConversionContext(_CaptureDetails):
    """The capture that failed conversion, available as ``exc.formatparse_context``.

    ``path`` lists keys from the outermost capture to the failing field.
    Each key is a name or a zero-based positional index. ``specifier`` is
    the type or strftime format. ``span`` is a half-open pair of character
    indices in the original input, or ``None`` when there is no exact range.
    """

    path: Tuple[Union[str, int], ...]
    specifier: str
    span: Optional[Tuple[int, int]]


@dataclass(frozen=True)
class BatchConversionError(_CaptureDetails):
    """The first failed conversion in a row of :func:`parse_batch`.

    ``index`` is the zero-based input index and ``cause`` is the original
    exception. ``path`` contains the capture keys from outermost to innermost,
    as in :attr:`ParseResult.path_spans`. ``specifier`` identifies the type or
    strftime format. ``span`` is the half-open character range in the input
    row, or ``None`` for a datetime assembled from multiple captures.
    """

    index: int
    cause: Exception
    path: Tuple[Union[str, int], ...]
    specifier: str
    span: Optional[Tuple[int, int]]


_CaptureKey = Union[str, int]
_CapturePath = Tuple[_CaptureKey, ...]
_CaptureChildren = Optional[List["CaptureMetadata"]]


class CaptureMetadata(TypedDict):
    """One compiled capture. A converter with unknown output has children=None."""

    key: _CaptureKey
    path: _CapturePath
    occurrence: int
    format_spec: str
    optional: bool
    children: _CaptureChildren


class FieldConstraint(TypedDict, total=False):
    """Type for field constraint dictionaries."""

    name: Optional[str]
    type: str
    width: Optional[int]
    precision: Optional[int]


ValidationMode = Literal["strict", "collect", "lenient"]

ValidatorMap = Dict[Union[str, int], Callable[..., Any]]
"""Validators keyed by field name (:class:`str`) or positional index (:class:`int`)."""
