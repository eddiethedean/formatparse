"""Bidirectional parse and format."""

from __future__ import annotations

import math
import re
from datetime import date, datetime, time
from decimal import Decimal
from string import Formatter
from typing import Any, Dict, List, Optional, Tuple, Union, cast

from ._native import FormatParser, ParseResult, _parse
from .api import compile
from .types import ExtraTypes, FieldConstraint

_UNSAFE_FORMAT_FIELD_RE = re.compile(r"\{([^}:]*[.\[][^}:]*)(?::[^}]*)?\}")


def _reject_unsafe_format_pattern(pattern: str) -> None:
    """Reject patterns that could use str.format attribute or item access."""
    if _UNSAFE_FORMAT_FIELD_RE.search(pattern):
        raise ValueError(
            "bidirectional pattern contains unsafe format field access "
            "(`.` or `[` in a field); use trusted patterns with simple field names only"
        )


class _FixedDecimal:
    """Render numeric values without letting F padding change their value."""

    def __init__(self, value: float | Decimal) -> None:
        self.value = value

    def __format__(self, spec: str) -> str:
        if not spec.endswith("F"):
            return format(self.value, spec)
        # Decimal requires an explicit fill with an alignment and zero flag.
        # Normalize >08F to 0>8F, respecting an existing fill character.
        spec = re.sub(
            r"^(.?)([<>=^])([+ -]?#?)0(?=\d)",
            lambda m: (m[1] or "0") + m[2] + m[3],
            spec,
        )
        rendered = self._render(spec)
        # Digit and sign fills can make distinct values indistinguishable.
        # Only check these formats, comparing against the rounded, unpadded
        # value, so normal decimal formatting stays independent of parsing.
        fill = re.fullmatch(r"([+\-\d.])[<>=^]([+ -]?)#?\d+,?(\.\d+)?F", spec)
        if fill:
            plain = self._render(fill[2] + (fill[3] or "") + "F")
            if rendered != plain:
                result = _parse("{:" + spec + "}", rendered)
                expected = Decimal(plain)
                actual = result[0] if result is not None else None
                if (
                    actual is None
                    or actual.is_signed() != expected.is_signed()
                    or not (
                        actual == expected or (actual.is_nan() and expected.is_nan())
                    )
                ):
                    raise ValueError(f"ambiguous decimal padding for {spec!r}")
        return rendered

    def _render(self, spec: str) -> str:
        if (isinstance(self.value, float) and not math.isfinite(self.value)) or (
            isinstance(self.value, Decimal) and self.value.is_infinite()
        ):
            # Implicit zero padding would place digits before INF or NAN.
            return format(float(self.value), re.sub(r"^([+ -]?#?)0(?=\d)", r"\1", spec))
        if not isinstance(self.value, Decimal):
            # Preserve Python's default precision and binary float rounding.
            return format(self.value, spec)
        if "#" in spec:
            # Older Decimal implementations reject the alternate form flag.
            # At zero precision its point occupies one column of the width.
            if spec.endswith(".0F") and self.value.is_finite():
                try:
                    return format(self.value, spec)
                except ValueError:
                    pass
                alternate = re.fullmatch(
                    r"(?:(.?)([<>=^]))?([+ -]?)#(0?)(\d*)(,?)\.0F", spec
                )
                if alternate:
                    fill, align, sign, zero, width, grouping = alternate.groups()
                    text = format(self.value, sign + grouping + ".0F") + "."
                    fill = fill or ("0" if zero else " ")
                    align = align or ("=" if zero else ">")
                    size = int(width or 0)
                    if align == "=":
                        start = int(text[0] in "+- ")
                        return text[:start] + text[start:].rjust(size - start, fill)
                    return format(text, f"{fill}{align}{size}")
            spec = re.sub(r"^((?:.?[<>=^])?[+ -]?)#(?=[\d,.F])", r"\1", spec)
        if self.value.is_nan():
            return format(self.value, spec).replace("NaN", "NAN")
        # Decimal.__format__ may omit the point for integral values. A bare
        # integer is valid only when the caller explicitly requested .0F.
        exponent = self.value.as_tuple().exponent
        if (
            isinstance(exponent, int)
            and exponent >= 0
            and not re.search(r"\.\d+F$", spec)
        ):
            spec = spec[:-1] + ".1F"
        return format(self.value, spec)


def _offset(value: datetime | time) -> str:
    """The UTC offset as ``+HHMM``, or an empty string for a naive value."""
    offset = value.utcoffset()
    if offset is None:
        if value.tzinfo is not None:
            raise ValueError("its timezone has no fixed UTC offset")
        return ""
    seconds = offset.total_seconds()
    if seconds % 60:
        raise ValueError("its UTC offset is not a whole number of minutes")
    hours, minutes = divmod(int(abs(seconds)) // 60, 60)
    return f"{'-' if seconds < 0 else '+'}{hours:02d}{minutes:02d}"


def _render_date(value: date | time, code: str) -> str:
    """Write a date or time in the layout that a ``:ti``-style field parses.

    Raises ValueError if the layout has no place for a part of the value.
    """
    if code == "tt":
        if not isinstance(value, time):
            raise ValueError(f"expected time, got {type(value).__name__}")
    elif isinstance(value, time):
        raise ValueError("expected datetime, got time")
    elif not isinstance(value, datetime):
        if code == "ti":
            return value.isoformat()
        if code == "tg":
            return f"{value.day:02d}/{value.month:02d}/{value.year:04d}"
        if code == "ta":
            return f"{value.month:02d}/{value.day:02d}/{value.year:04d}"
        raise ValueError(f"expected datetime, got {type(value).__name__}")

    offset = _offset(value)
    if code == "ti":
        return value.isoformat()
    if value.microsecond:
        raise ValueError("this format has no fractional seconds")
    clock = f"{value.hour:02d}:{value.minute:02d}:{value.second:02d}"
    zoned = f"{clock} {offset}" if offset else clock
    if not isinstance(value, datetime):
        return zoned
    if code == "tg":
        return f"{value.day:02d}/{value.month:02d}/{value.year:04d} {zoned}"
    if code == "ta":
        return f"{value.month:02d}/{value.day:02d}/{value.year:04d} {zoned}"

    # Unlike strftime, ctime() names the day and month in English in any locale.
    text = value.ctime()
    weekday, month = text[:3], text[4:7]
    if code in ("tc", "ts"):
        if offset:
            raise ValueError("this format has no UTC offset")
        return text if code == "tc" else text[4:19]
    if not offset:
        raise ValueError("this format needs a UTC offset")
    if code == "te":
        return f"{weekday}, {value.day:02d} {month} {value.year:04d} {zoned}"
    return f"{value.day:02d}/{month}/{value.year:04d}:{zoned}"


_DATE_TYPES = frozenset(("ti", "tg", "ta", "te", "th", "tt", "tc", "ts"))


class _Date:
    """Render a value of a built-in date type, which ``strftime`` does not know."""

    def __init__(self, value: date | time) -> None:
        self.value = value

    def __str__(self) -> str:
        return str(self.value)

    def __repr__(self) -> str:
        return repr(self.value)

    def __format__(self, spec: str) -> str:
        code = spec[-2:]
        if code not in _DATE_TYPES:
            return format(self.value, spec)
        try:
            text = _render_date(self.value, code)
        except ValueError as exc:
            raise ValueError(
                f"cannot format {self.value!r} as {code!r}: {exc}"
            ) from None
        return format(text, spec[:-2])


_FIELD_TOKEN_RE = re.compile(r"\{\{|\}\}|\{([^{}]*)\}")
_OPTIONAL_NAME_RE = re.compile(r"[^\W\d]\w*\?")


def _escaped_braces_prefix(separator: str) -> str:
    """Keep the literal ``{{`` / ``}}`` escapes of a separator that is being dropped."""
    idx = max(separator.rfind("{{"), separator.rfind("}}"))
    return separator[: idx + 2] if idx != -1 else ""


def _resolve_optional_layout(pattern: str, named: Dict[str, Any]) -> str:
    """Resolve optional ``{name?}`` placeholders to plain names or drop omitted segments."""
    tokens = list(_FIELD_TOKEN_RE.finditer(pattern))
    fields = [m for m in tokens if m.group(1) is not None]
    if not fields:
        return pattern

    parsed: List[Tuple[re.Match[str], str, str, bool]] = []
    has_optional = False
    for m in fields:
        inner = m.group(1)
        # Split field name from optional !conversion / :format_spec.
        sep_idx = len(inner)
        for ch in ("!", ":"):
            idx = inner.find(ch)
            if idx != -1 and idx < sep_idx:
                sep_idx = idx
        field_name = inner[:sep_idx]
        suffix = inner[sep_idx:]
        # Only a plain ``{name?}`` is optional for the parser; ``{b?:d}``,
        # ``{?}`` and ``{0?}`` are required fields.
        is_optional = not suffix and _OPTIONAL_NAME_RE.fullmatch(field_name) is not None
        if field_name.endswith("?"):
            has_optional = True
            field_name = field_name[:-1]
        parsed.append((m, field_name, suffix, is_optional))

    if not has_optional:
        return pattern

    out: List[str] = [pattern[: parsed[0][0].start()]]
    first = True
    prev_end = parsed[0][0].start()
    for m, field_name, suffix, is_optional in parsed:
        separator = pattern[prev_end : m.start()]
        prev_end = m.end()
        if is_optional and (field_name not in named or named[field_name] is None):
            out.append(_escaped_braces_prefix(separator))
            continue
        if not first:
            out.append(separator)
        else:
            out.append(_escaped_braces_prefix(separator))
        first = False
        out.append(f"{{{field_name}{suffix}}}")
    out.append(pattern[prev_end:])
    return "".join(out)


def _prepare_capture_pattern(pattern: str) -> tuple[str, list[int]]:
    """Use one slot per positional capture, retaining indices for direct calls."""
    if not re.search(r"\{[0-9]+[!:}]", pattern):
        return pattern, []

    try:
        fields = list(Formatter().parse(pattern))
    except ValueError:
        # The native parser accepts some literal braces that only fail in format().
        return pattern, []

    parts = []
    indices = []
    for literal, name, spec, conversion in fields:
        # Formatter.parse has already unescaped literal braces.
        parts.append(literal.replace("{", "{{").replace("}", "}}"))
        if name is None:
            continue
        if not name:
            # Keep str.format's error for mixed automatic and manual numbering.
            return pattern, []
        if spec and "{" in spec:
            # Nested width and precision fields index the original arguments.
            return pattern, []
        if name.isascii() and name.isdecimal():
            indices.append(int(name))
            name = ""
        if conversion:
            name += "!" + conversion
        if spec:
            name += ":" + spec
        parts.append("{" + name + "}")
    return "".join(parts), indices


def _format_args_kwargs(
    pattern: str,
    field_constraints: List[FieldConstraint],
    named: Dict[str, Any],
    fixed: List[Any],
) -> str:
    """Format using field constraint order for mixed named and positional fields."""

    def operand(value: Any, constraint: FieldConstraint) -> Any:
        if constraint["type"] == "F" and isinstance(value, (int, float, Decimal)):
            return _FixedDecimal(value)
        if constraint["type"] in _DATE_TYPES and isinstance(value, (date, time)):
            return _Date(value)
        return value

    args: List[Any] = []
    kwargs: Dict[str, Any] = {}
    pos_idx = 0
    for constraint in field_constraints:
        name = constraint["name"]
        if name:
            if name in named:
                kwargs[name] = operand(named[name], constraint)
        elif pos_idx < len(fixed):
            args.append(operand(fixed[pos_idx], constraint))
            pos_idx += 1
    resolved = _resolve_optional_layout(pattern, named)
    return resolved.format(*args, **kwargs)


def _constraints_from_parser(parser: FormatParser) -> List[FieldConstraint]:
    """Build validation constraints from compiled field metadata."""
    constraints: List[FieldConstraint] = []
    for item in parser.field_constraints:
        name = item.get("name")
        if name is not None and not isinstance(name, str):
            name = None
        width = item.get("width")
        precision = item.get("precision")
        constraints.append(
            cast(
                FieldConstraint,
                {
                    "name": name,
                    "type": str(item["type"]),
                    "width": int(width) if width is not None else None,
                    "precision": int(precision) if precision is not None else None,
                },
            )
        )
    return constraints


_EXPLICIT_PRESENTATION_RE = re.compile(
    r"(?:.?[<>=^])?[+ -]?#?0?[0-9]*,?(?:\.[0-9]+)?([seEgG%])", re.DOTALL
)


# Keep the sign and alternate form, but omit padding when measuring width.
_RADIX_SPEC_RE = re.compile(r"(?:.?[<>=^])?([+ -]?#?)[0-9]*([boxX])", re.DOTALL)


def _explicit_presentations(
    pattern: str, field_count: int
) -> list[tuple[str, str | None, str]]:
    try:
        fields = [
            (spec, conversion)
            for _, name, spec, conversion in Formatter().parse(pattern)
            if name is not None
        ]
    except ValueError:
        return []
    if len(fields) != field_count:
        return []
    presentations = []
    for spec, conversion in fields:
        match = _EXPLICIT_PRESENTATION_RE.fullmatch(spec)
        radix = _RADIX_SPEC_RE.fullmatch(spec)
        presentations.append(
            (
                match[1] if match else "",
                conversion,
                radix[1] + radix[2] if radix else "",
            )
        )
    return presentations


class BidirectionalPattern:
    """A bidirectional pattern that can parse and format strings.

    Enables round-trip parsing: parse → modify → format back, with built-in validation.
    This class combines parsing and formatting capabilities, allowing you to parse
    a string, modify the extracted values, and format them back while maintaining
    the original format constraints.

    :param pattern: Format string pattern (e.g., ``"{name:>10}: {value:05d}"``)
    :type pattern: str
    :param extra_types: Optional dictionary of custom type converters
    :type extra_types: dict, optional

    Example::

        >>> formatter = BidirectionalPattern("{name:>10}: {value:05d}")
        >>> result = formatter.parse("      John: 00042")
        >>> result.named['name']
        'John'
        >>> result.named['value']
        42
        >>> result.format()
        '      John: 00042'
        >>> result.named['value'] = 100
        >>> result.format()
        '      John: 00100'
    """

    def __init__(self, pattern: str, extra_types: Optional[ExtraTypes] = None) -> None:
        """Initialize a bidirectional pattern.

        :param pattern: Format string pattern (e.g., ``"{name:>10}: {value:05d}"``)
        :type pattern: str
        :param extra_types: Optional dictionary of custom type converters
        :type extra_types: dict, optional
        """
        _reject_unsafe_format_pattern(pattern)
        self._parser: FormatParser = compile(pattern, extra_types=extra_types)
        self._pattern: str = pattern
        self._capture_pattern, self._indices = _prepare_capture_pattern(pattern)
        self._extra_types: Optional[ExtraTypes] = extra_types
        self._field_constraints: List[FieldConstraint] = _constraints_from_parser(
            self._parser
        )
        self._presentations = _explicit_presentations(
            pattern, len(self._field_constraints)
        )

    def parse(
        self, string: str, case_sensitive: bool = False, evaluate_result: bool = True
    ) -> Optional["BidirectionalResult"]:
        """Parse a string and return BidirectionalResult.

        :param string: String to parse
        :type string: str
        :param case_sensitive: Whether matching is case-sensitive (default: False)
        :type case_sensitive: bool
        :param evaluate_result: Whether to evaluate result (convert types) (default: True)
        :type evaluate_result: bool
        :returns: BidirectionalResult if match found, None otherwise
        :rtype: BidirectionalResult or None

        Example::

            >>> formatter = BidirectionalPattern("{name:>10}: {value:05d}")
            >>> result = formatter.parse("      John: 00042")
            >>> result.named['name']
            'John'
            >>> result.named['value']
            42
        """
        result = self._parser.parse(
            string,
            extra_types=self._extra_types,
            case_sensitive=case_sensitive,
            evaluate_result=evaluate_result,
        )
        if result:
            return BidirectionalResult(self, result)
        return None

    def format(self, values: Union[dict, tuple, list, ParseResult]) -> str:
        """Format values back into the pattern.

        Formats the provided values according to the pattern specification,
        maintaining format constraints like width, precision, and alignment.
        Numbered fields index a tuple or list directly. A ParseResult supplies
        a separate value for each positional field in capture order.

        :param values: Dictionary (for named fields), tuple or list (for positional), or ParseResult
        :type values: dict, tuple, list, or ParseResult
        :returns: Formatted string matching the pattern
        :rtype: str

        Example::

            >>> formatter = BidirectionalPattern("{name:>10}: {value:05d}")
            >>> formatter.format({"name": "John", "value": 42})
            '      John: 00042'
            >>> positional = BidirectionalPattern("{:>10}: {:05d}")
            >>> positional.format(["John", 42])
            '      John: 00042'
        """
        if isinstance(values, ParseResult):
            named = dict(values.named) if values.named else {}
            fixed = list(values.fixed) if values.fixed else []
        elif isinstance(values, dict):
            named = cast(Dict[str, Any], values)
            fixed = []
        elif isinstance(values, (tuple, list)):
            named = {}
            fixed = (
                [values[i] for i in self._indices] if self._indices else list(values)
            )
        else:
            return self._pattern.format(values)
        return _format_args_kwargs(
            self._capture_pattern, self._field_constraints, named, fixed
        )

    def validate(
        self, values: Union[dict, tuple, list, ParseResult, "_MixedValues"]
    ) -> Tuple[bool, List[str]]:
        """
        Validate values against format constraints.

        Explicit string fields require strings (or a string conversion).
        Scientific, general-number and percentage fields require int, float or
        Decimal values. Fields without a presentation code stay unconstrained
        by type. Binary, octal and hexadecimal widths include the sign
        and any base prefix. For example, 255 fits in ``{n:02x}`` as ``ff``.

        Args:
            values: Dict (for named fields), tuple or list (for positional), or ParseResult

        Returns:
            Tuple of (is_valid, list_of_errors)
        """
        errors = []

        # Convert values to dict/list format
        if isinstance(values, ParseResult):
            named_values = dict(values.named) if values.named else {}
            fixed_values = list(values.fixed) if values.fixed else []
        elif isinstance(values, _MixedValues):
            named_values = values.named
            fixed_values = values.fixed
        elif isinstance(values, dict):
            named_values = values
            fixed_values = []
        elif isinstance(values, (tuple, list)):
            named_values = {}
            fixed_values = list(values)
        else:
            return False, [
                "Invalid values type: expected dict, tuple, list, or ParseResult"
            ]

        # Validate each field
        pos_idx = 0
        indices = self._indices if isinstance(values, (tuple, list)) else []
        for i, constraint in enumerate(self._field_constraints):
            field_name = constraint["name"]
            field_type = constraint["type"]
            width = constraint["width"]
            precision = constraint["precision"]

            # Get value
            if field_name:
                if field_name not in named_values:
                    continue  # Field not present, skip validation
                value = named_values[field_name]
            else:
                index = indices[pos_idx] if indices else pos_idx
                pos_idx += 1
                if index >= len(fixed_values):
                    continue  # Positional field not present
                value = fixed_values[index]

            # Type validation (single-letter built-in tags only; custom types are multi-char)
            if len(field_type) == 1:
                if field_type == "d" and not isinstance(value, int):
                    errors.append(
                        f"Field '{field_name or i}': expected int, got {type(value).__name__}"
                    )
                elif field_type == "F" and not isinstance(value, (int, float, Decimal)):
                    errors.append(
                        f"Field '{field_name or i}': expected a decimal number, got {type(value).__name__}"
                    )
                elif field_type == "f" and not isinstance(value, (int, float)):
                    errors.append(
                        f"Field '{field_name or i}': expected float, got {type(value).__name__}"
                    )

            elif field_type in _DATE_TYPES and field_type not in (
                self._extra_types or {}
            ):
                if isinstance(value, (date, time)):
                    try:
                        _render_date(value, field_type)
                    except ValueError as exc:
                        errors.append(f"Field '{field_name or i}': {exc}")
                else:
                    expected = "time" if field_type == "tt" else "datetime"
                    errors.append(
                        f"Field '{field_name or i}': expected {expected}, got {type(value).__name__}"
                    )

            radix_spec = ""
            if self._presentations:
                presentation, conversion, radix_spec = self._presentations[i]
                converts_to_string = conversion in ("s", "r", "a")
                value_type = "str" if converts_to_string else type(value).__name__
                if presentation == "s" and not (
                    converts_to_string or isinstance(value, str)
                ):
                    errors.append(
                        f"Field '{field_name or i}': expected str, got {value_type}"
                    )
                elif presentation in ("e", "E", "g", "G", "%") and (
                    converts_to_string or not isinstance(value, (int, float, Decimal))
                ):
                    errors.append(
                        f"Field '{field_name or i}': expected a number, got {value_type}"
                    )

            # Width/precision validation for strings
            if isinstance(value, str):
                if precision is not None and len(value) > precision:
                    errors.append(
                        f"Field '{field_name or i}': string length {len(value)} exceeds precision {precision}"
                    )
                if width is not None and len(value) > width:
                    errors.append(
                        f"Field '{field_name or i}': string length {len(value)} exceeds width {width}"
                    )

            # Width validation for integers (zero-padded)
            if isinstance(value, int) and width is not None:
                if radix_spec and field_type == "d":
                    size = len(int.__format__(value, radix_spec))
                else:
                    size = len(str(abs(value))) + (1 if value < 0 else 0)
                if size > width:
                    errors.append(
                        f"Field '{field_name or i}': integer {value} exceeds width {width} (with zero-padding)"
                    )

        return len(errors) == 0, errors


class _MixedValues:
    """Named + fixed values for mixed-field validate (not a public API)."""

    __slots__ = ("named", "fixed")

    def __init__(self, named: Dict[str, Any], fixed: List[Any]) -> None:
        self.named = named
        self.fixed = fixed


class BidirectionalResult:
    """Result from BidirectionalPattern.parse() that allows modification and formatting.

    Stores parsed values in a mutable format and provides methods to format back
    and validate against the original pattern constraints. Unlike ParseResult, this
    class allows you to modify the extracted values and format them back while
    maintaining the original format constraints.

    Example::

        >>> formatter = BidirectionalPattern("{name:>10}: {value:05d}")
        >>> result = formatter.parse("      John: 00042")
        >>> result.named['value'] = 100
        >>> result.format()
        '      John: 00100'
        >>> result.validate()
        (True, [])
    """

    def __init__(self, pattern: BidirectionalPattern, result: ParseResult) -> None:
        """Initialize a bidirectional result.

        :param pattern: The BidirectionalPattern that created this result
        :type pattern: BidirectionalPattern
        :param result: The ParseResult from parsing
        :type result: ParseResult
        """
        self._pattern: BidirectionalPattern = pattern
        self._result: ParseResult = result
        self._named: Dict[str, Any] = dict(result.named) if result.named else {}
        self._fixed: List[Any] = list(result.fixed) if result.fixed else []

    @property
    def named(self) -> Dict[str, Any]:
        """Mutable named fields dictionary.

        :returns: Dictionary of named fields (can be modified)
        :rtype: Dict[str, Any]

        Example::

            >>> formatter = BidirectionalPattern("{name}: {age:d}")
            >>> result = formatter.parse("Alice: 30")
            >>> result.named['age'] = 31
            >>> result.format()
            'Alice: 31'
        """
        return self._named

    @property
    def fixed(self) -> List[Any]:
        """Mutable fixed (positional) fields list.

        Values follow capture order, including separate occurrences of
        repeated numbered fields.

        :returns: List of positional fields (can be modified)
        :rtype: List[Any]

        Example::

            >>> formatter = BidirectionalPattern("{}, {}")
            >>> result = formatter.parse("Hello, World")
            >>> result.fixed[1] = "Python"
            >>> result.format()
            'Hello, Python'
        """
        return self._fixed

    def format(self) -> str:
        """Format values back using the pattern.

        Formats the current (potentially modified) values according to the
        original pattern specification.

        :returns: Formatted string matching the original pattern
        :rtype: str

        Example::

            >>> formatter = BidirectionalPattern("{name:>10}: {value:05d}")
            >>> result = formatter.parse("      John: 00042")
            >>> result.named['value'] = 100
            >>> result.format()
            '      John: 00100'
        """
        return _format_args_kwargs(
            self._pattern._capture_pattern,
            self._pattern._field_constraints,
            self._named,
            self._fixed,
        )

    def validate(self) -> Tuple[bool, List[str]]:
        """Validate current values against format constraints.

        Checks if the current (potentially modified) values conform to the
        pattern's constraints (type, width, precision).

        :returns: Tuple of (is_valid, list_of_errors)
        :rtype: Tuple[bool, List[str]]

        Example::

            >>> formatter = BidirectionalPattern("{name:>10}: {value:05d}")
            >>> result = formatter.parse("      John: 00042")
            >>> result.validate()
            (True, [])
            >>> result.named['value'] = "not a number"
            >>> is_valid, errors = result.validate()
            >>> is_valid
            False
            >>> len(errors) > 0
            True
        """
        return self._pattern.validate(_MixedValues(self._named, self._fixed))

    def __repr__(self) -> str:
        """String representation"""
        if self._named:
            return f"<BidirectionalResult {self._named}>"
        return f"<BidirectionalResult {self._fixed}>"
