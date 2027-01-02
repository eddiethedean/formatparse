# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Fixed

- Stop width-only strings at the first matching non-whitespace literal after their minimum width, so scanning delimited records no longer joins records together or splits at the last delimiter (#384).
- Match hex, octal and binary digits in zero-padded `x`, `X`, `o` and `b` fields, such as `{x:04x}` on `00ff`. Digits outside the base no longer match, so `{x:04b}` on `0021` returns `None` instead of raising `ValueError` (#169).
- Validate binary, octal and hexadecimal field widths in their own base, including signs and prefixes (#191).

- Reject invalid validation modes even when validators are empty or the input does not match (#135).

- Accept scientific notation with an integer mantissa, such as `1e5` and `-2e+3`, in `e` and `E` fields (#312).
- Accept a decimal point with no digits after it in `e`, `E` and `%` fields, such as `4.e+01` and `42.%`. Python writes these for formats like `{:#.0e}` and `{:#.0%}` (#391).
- Raise `RuntimeError` (with the original `StopIteration` as its cause and the capture context) when a converter raises `StopIteration` during `findall_iter`, instead of ending the loop as if the text were exhausted (#316).
- **Breaking:** `extra_types` (and `with_pattern` converters) now match the exact presentation code of a field. A converter registered under `d` no longer changes `x`, `X`, `o`, `b` or `i` fields, and `e`/`g` converters no longer apply to `E`/`G` fields. Register the exact code you want to override, for example `{"i": ...}`, `{"E": ...}` or `{"G": ...}` (#318).
- Convert positive scientific-notation numbers written with a space sign, such as `{: e}` on `" 4.2e+01"`, instead of raising `ValueError` (#323).
- Stop integer formats with zero width or precision (such as `{x:2.0d}`, `{x:00.2d}`, and `{x:2.0x}`) from matching empty text, lone signs, or non-numeric letters while preserving the maximum digit count on zero-padded specs like `{x:00.2d}`. A zero precision with a non-zero-padded width, such as `{x:2.0d}`, now accepts any number of digits (#326).
- Make `findall()` results accept index objects like a list does: a negative `__index__` value selects the right item with one call, oversized integers raise `IndexError`, and errors from `__index__` propagate (#327).
- Keep field boundaries when a width-only string is followed by a float with a width, such as `{:1} {:5.1f}`. The string no longer absorbs the float's padding, and patterns without a padded float parse as before (#311).
- Follow Python slice semantics for negative `pos` and `endpos` in `search`. Before, both were treated as 0, so `search(..., pos=-3)` now searches the last three characters (#226).
- Accept comma-grouped numbers in `d`, `f` and `F` fields when the format spec has the `,` flag, such as `{:,d}` and `{:,.2f}`. Grouped values now parse and scan to the right number instead of failing or splitting (#310).
- Read non-ASCII decimal digits (for example Arabic-Indic or fullwidth) in `f`, `e`, `E`, `g`, `G`, `%` and `n` fields instead of raising `ValueError` (#325).
- Preserve plain integers beyond the signed 64-bit range in `g` and `G` fields. For example, `9223372036854775809` now returns the exact Python `int` (#212).
- Parse signed decimal integers with leading padding, such as `{x:8d}` on `   -1234` and `{x:+8d}` on `   +1234`. Scan spans for these signed values now include the leading padding, as they already did for unsigned values (#307).
- Reject day 366 in a common year for `%j` fields, including when the year is inferred (#183).
- Preserve the minus sign when parsing or searching for numbers with the `+` flag, such as `{amount:+d}` (#167).
- Match all digits of ungrouped numbers when scanning with `n` fields. For example, `findall("{count:n}", "1234")` now returns a single match for `1234` (#168, #305).
- Treat lists like tuples in positional `BidirectionalPattern.format()` and `validate()`, including parsed `fixed` values (#136).
- Keep numbered fields in capture order when formatting parsed results, including conversions, sparse indices and repeated indices. Tuples and lists still use the field numbers as indices (#213).
- Reject width and precision values above 1000 even when the value overflows a machine-sized integer (#188).
- Reject incompatible values for explicit string, scientific, general-number and percentage fields in bidirectional validation; untyped fields and strftime formats keep their previous behavior (#192).
- Write built-in date and time fields (`ti`, `tg`, `ta`, `te`, `th`, `tt`, `tc`, `ts`) back in their own format in `BidirectionalPattern.format()`. Before, `format()` wrote the type code, such as `ti`, in place of the value. A value that the format cannot hold raises `ValueError`, and `validate()` reports it (#361).

### Changed

- Defer grouping capture spans by field name until a match created with `evaluate_result=False` is evaluated (#300).
- Compiled parsers on CPython reject long non-ASCII rows that start wrong without first converting the whole row to UTF-8. The stored UTF-8 copy is no longer added to those rows either (#285).
- Compiled parsers reuse input validation for repeated long strings and scan new rows faster on ARM64, including when the first character already rules out a match (#285).
- Avoid scanning long leading text for simple full matches such as `{message} END` and `{message} {id:d}` (#301).
- Skip the regex capture scan when parsing a whole input with one plain string field such as `{message}`, keeping spans in character offsets (#303).
- **Breaking change** — A required field can no longer double as a dictionary parent. Patterns such as `{a} {a[b]}` now raise `ValueError` at compile time in either order, even when the parent is a nested pattern or uses a converter that returns a dictionary. Give each capture its own key. For example, replace `{person:{id:d}}|{person[name]}` with `{person[details]:{id:d}}|{person[name]}` (#174).
- `search`, `findall`, `findall_iter` and `count_matches` now raise `ValueError` for an optional dictionary parent such as `{a?}/{a[b]}`. Whole-string matching still works when the parent is omitted (#174).
- Compiled parsers match long ASCII literals around a single integer or repeated character class faster, including when the suffix or field fails to match (#291).
- Compiled parsers reject invalid custom fields faster when a pattern such as `\w+` matches characters from alternating Unicode ranges above U+FFFF (#292).

### Planned

- Inline ``{...:validator(...)}`` syntax and **async** validation pipelines (currently deferred in API documentation).
- ``composed_type`` extensions: pattern ``+``, inheritance, and **flattening** nested parse results into the parent (see `#7 <https://github.com/eddiethedean/formatparse/issues/7>`_).

## [0.9.0]

This release adds streaming and parallel batch parsing, named formats and match-only APIs. Before upgrading, check the Python and Rust requirements below and review any patterns that use `{name?}`, `:F` or repeated field names.

### Changed

- **Breaking change** — formatparse now requires Python 3.11 or later. CPython wheels use the 3.11 stable ABI so compiled parsers can borrow UTF-8 input directly (#235).
- Development uses Rust 1.101.0. Both libraries build on Rust 1.83 again after switching the parser caches to `hashlink`.
- **Breaking change for Rust callers** (#247). The `build_regex`, `build_case_insensitive_regex`, and `build_search_regex` functions in `formatparse-core` now use `fancy_regex::Regex` from `fancy-regex` 0.22. Code that expects the 0.21 type will fail to compile. Update direct dependencies to `formatparse-core = "0.9"` and `fancy-regex = "0.22"` together. Python callers do not need to install these Rust dependencies.
- `parse_batch` skips an intermediate copy of list and tuple inputs, reducing overhead for small batches and peak Python memory for large batches (#237).
- Compiled parsers can reject mismatched literal prefixes and suffixes early. A single custom field with a repeated character class can also reject overlong values and disallowed characters early, including Unicode characters that share a UTF-8 leading byte with valid ones. Parsers still check live converter metadata and can reuse the compiled regex after you add, change or delete a single converter function's pattern (#235).

### Added

- `parse_batch` accepts one-pass iterables with `stream=True` and can match records in parallel with `workers=N`. Both options preserve input order (#249).
- `compile_many()` tries named formats in declaration order and returns the first successful `ParseResult` with its `pattern_name`, or `None` for a miss (#250).
- Compiled parsers now offer `is_match`, `count_matches` and `match_mask` for filtering and counting without calling converters or building a Python match per hit (#251).
- Conversion exceptions now expose `formatparse_context` with the failing capture's path, type specifier and character span in the original input (#244).
- `parse_batch(..., collect_errors=True)` returns indexed `BatchConversionError` objects for failed conversions and continues parsing later rows. Mismatches still return `None` (#245).
- `ParseResult.spans_for(name)` returns all character spans of a repeated named field in capture order (#242).
- Inspect output keys, paths, original format specifications and nested fields before matching with `FormatParser.capture_metadata` (#243).
- `ParseResult.path_spans` maps tuple paths to character spans in the original input, including captures inside nested patterns, composed parsers and bracketed fields (#241).
- Whole-string parsing supports optional named strings such as `{name}, {city?}` (#240). Use `{city}` to retain the previous required-field behavior of `{city?}`. Searches that need more than 64 layouts raise `OptionalFieldLimitError`.

### Fixed

- The Rust crate and Python source distribution now include the regex test module so `cargo test -p formatparse-core` works from the unpacked sources.
- The `:tt`, `:ta` and `:tg` converters now raise `ValueError` for hours outside 1 through 12 when AM or PM is present (#184).
- Signed integer fields accept the minimum 64-bit value in decimal, binary, octal and hexadecimal, including prefixed forms (#186).
- Nested fields and parsers embedded with `composed_type` now respect `case_sensitive` during parsing, deferred evaluation and scans, including when a field repeats (#180, #276).
- RFC 2822 `:te` timestamps with `-0000` now return a naive datetime to preserve unknown local timezone information (#221).
- Repeated nested fields now compare their parsed values, allowing different spellings and source spans for the same value (#217).
- RFC 2822 fields (`:te`) now raise `ValueError` when a supplied weekday disagrees with the local calendar date (#219).
- The `:ti`, `:tt`, `:ta` and `:tg` converters now raise `ValueError` for non-ASCII decimal digits in seconds or ISO fractions. Omitted seconds still default to zero (#215).
- `ParseResult.spans` and `field_spans` now report the first occurrence of a repeated field name, matching `parse` (#234). `spans_for` still returns all occurrences.
- Reject malformed dictionary field names such as `{a[]}` and `{a[b]c}` at compile time to prevent silent changes to result keys (#223).
- Uppercase `:F` now returns `decimal.Decimal` directly from the input, preserving significant digits and trailing zeros. Use `:f` for a Python `float`. Both types accept signed `nan` and `inf`.
- Time-only `%z` fields retain the UTC offset and fractional seconds (#171). Built-in date and time parsers reject out-of-range offset components before constructing a timezone (#182).
- Deferred matches retain the converters supplied when matching. Passing `extra_types` to `evaluate_result()` overrides only those keys for that evaluation.
- `Results.to_list()` now returns a shallow copy, so mutating the returned list no longer mutates the iteration cache (#178).
- Negative indices on `ParseResult` count from the end of `fixed`. Out-of-range integer indices raise `IndexError` (#225).
- Eager parsing and searching retain bracketed field spans (#194). Scans retain positional spans, and deferred matches can evaluate nested patterns.
- Deferred matches merge datetime fragments and preserve the original input for composed parsers, including multiline fields and built-in type overrides. Empty captures retain child spans.
- A field keeps its own value and span when a composed or nested child reuses its name. For example, `{n:P}` with `P` composed from `{u:d}-{n}` now reads all of `2024-01-02` instead of only `01-02`. Some patterns that returned `None` or raised `ValueError` now match.
- Integer fields convert values with spaces or tabs after the sign, such as `- 24`, instead of raising `ValueError`.
- Fixed offsets and timestamps parsed with them now preserve their offset and name through pickle and deep copy (#214).
- RFC 2822 timestamps accept colon-separated offsets without a weekday (#220) and reject offsets with hours above 23 or minutes above 59.

### Contributors

- [@eddiethedean](https://github.com/eddiethedean) added optional fields, capture paths, conversion errors, match-only APIs, named formats and streaming batches, and optimized compiled converters (#246, #248, #260, #262, #265, #267, #270, #277, #279, #281, #284).
- [@judelahage](https://github.com/judelahage) preserved unknown local time zones in RFC 2822 timestamps (#274).
- [@KecenLi](https://github.com/KecenLi) fixed parsing of the minimum signed 64-bit integer (#283).
- [@monlex13](https://github.com/monlex13) fixed pickling and deep copying of fixed offsets (#239).
- [@Pybsama](https://github.com/Pybsama) added negative indices, repeated capture spans and capture metadata, improved converter and batch performance, and fixed field and datetime validation (#261, #263, #264, #266, #268, #269, #271, #272, #273, #275).
- [@Sense-Uesugi](https://github.com/Sense-Uesugi) fixed validation of hours with AM and PM (#282).
- [@Vuap12](https://github.com/Vuap12) fixed RFC 2822 colon offsets without a weekday and made `Results.to_list()` return a copy (#259, #280).

Dependabot updated `fancy-regex` (#247).

## [0.8.9] - 2026-12-27

### Changed

- Release wheels use the `formatparse` distribution name and the stable CPython ABI. One wheel per platform supports CPython 3.8 through 3.14 (#202, #203).
- Updated `fancy-regex` to 0.21.0, `regex` to 1.13.2, `rand` to 0.10.5, `serde` to 1.0.230 and `lru` to 0.19.2 (#204–#208).
- Updated the documentation theme requirement and the Rust toolchain for Read the Docs (#209).
- Compiled `parse()` calls without custom converters now reuse the parser directly, reducing overhead for both early mismatches and successful matches (#230).
- Full parses of patterns such as `{name} | {message}` now capture the trailing text directly, reducing the cost of parsing long messages (#229).

### Fixed

- Source distributions include the native type stub so wheels built from source retain type information.
- Global datetime fields (`:tg`) preserve single-digit timezone offsets and reject malformed offset continuations (#170).
- Multiline patterns now keep a literal backslash and newline when a continuation is followed by a blank line, including in nested and pickled parsers.
- Integer fields with explicit zero fill and `=` alignment, such as `{x:0=4d}`, now read zero and `0x`/`0o`/`0b` prefixed values instead of raising `ValueError` (#187).
- `is_valid_url` now requires a non-empty hostname (port-only and user-only authorities are rejected) and raises `ValidationError` instead of leaking a plain `ValueError` for malformed bracketed hosts (#189).
- `_formatparse.extract_format` now returns the correct type for multibyte fill characters, including four-byte fills that could trigger a panic (#224).

### Contributors

Thanks to everyone who contributed to 0.8.9!

- [@DanShinde](https://github.com/DanShinde) fixed parsing of zero-filled integers and radix prefixes ([#211](https://github.com/eddiethedean/formatparse/pull/211)).
- [@eddiethedean](https://github.com/eddiethedean) improved wheel packaging ([#202](https://github.com/eddiethedean/formatparse/pull/202), [#203](https://github.com/eddiethedean/formatparse/pull/203)) and sped up trailing text captures and compiled parsing ([#231](https://github.com/eddiethedean/formatparse/pull/231), [#232](https://github.com/eddiethedean/formatparse/pull/232)).
- [@hunkyukang](https://github.com/hunkyukang) fixed single-digit timezone offsets in global datetimes ([#210](https://github.com/eddiethedean/formatparse/pull/210)).
- [@Pybsama](https://github.com/Pybsama) fixed type extraction for multibyte fill characters ([#228](https://github.com/eddiethedean/formatparse/pull/228)).
- [@Vuap12](https://github.com/Vuap12) fixed hostname validation and error handling for malformed URLs ([#227](https://github.com/eddiethedean/formatparse/pull/227)).

Dependabot updated Rust and documentation dependencies (#204–#209).

## [0.8.8] - 2026-12-19

### Added

- Expose `ParseResult.field_spans` as a read-only mapping of named fields to spans in Python character indices. [#199](https://github.com/eddiethedean/formatparse/pull/199)

### Changed

- Make the macOS CI matrix and release wheel builds opt-in. [#196](https://github.com/eddiethedean/formatparse/pull/196)
- Bump `fancy-regex` to 0.19.2, `rand` to 0.10.3, and `lru` to 0.19.0. [#154](https://github.com/eddiethedean/formatparse/pull/154), [#155](https://github.com/eddiethedean/formatparse/pull/155), [#160](https://github.com/eddiethedean/formatparse/pull/160)
- Use non-yanked versions of `serde` (1.0.228) and `chacha20` (0.10.2) in `Cargo.lock`.

### Fixed

- Aligned string fields now count Unicode characters in the value and padding when checking width and precision (#179).
- **Matching**: Python-facing full-match and field spans use Unicode character indices across parsing, searching, and `findall` APIs, including deferred `findall` results after `evaluate_result()`.
- **Matching performance**: `findall` and `findall_iter` convert streamed Unicode spans without rescanning the full input for each result.
- Preserve each caller's custom converters when compiled patterns reuse cached regexes. [#196](https://github.com/eddiethedean/formatparse/pull/196)

## [0.8.7] - 2026-07-27

### Changed

- **Dependencies**: ``regex`` 1.13.0 → 1.13.1 (see `#143 <https://github.com/eddiethedean/formatparse/pull/143>`_); ``serde`` 1.0.228 → 1.0.229 (see `#142 <https://github.com/eddiethedean/formatparse/pull/142>`_).
- **CI**: ``actions/setup-python`` v6 → v7 (see `#144 <https://github.com/eddiethedean/formatparse/pull/144>`_); rename ``cargo-deny.toml`` → ``deny.toml`` for cargo-deny 0.20 compatibility.

### Fixed

- **Dependencies**: Bump transitive ``anyhow`` 1.0.102 → 1.0.104 (RUSTSEC-2026-0190 / `#127 <https://github.com/eddiethedean/formatparse/issues/127>`_).
- **Docs**: Link and close PyO3 advisory trackers RUSTSEC-2026-0176 / `#120 <https://github.com/eddiethedean/formatparse/issues/120>`_ and RUSTSEC-2026-0177 / `#121 <https://github.com/eddiethedean/formatparse/issues/121>`_ (already addressed in 0.8.5; see `#145 <https://github.com/eddiethedean/formatparse/pull/145>`_).

## [0.8.6] - 2026-07-19

### Fixed

- **Validation**: Reject ``bool`` validator keys instead of treating them as positional indices (fixes `#132 <https://github.com/eddiethedean/formatparse/issues/132>`_).

## [0.8.5] - 2026-07-06

### Fixed

- **search**: ``pos`` / ``endpos`` are interpreted as Unicode character indices, fixing a panic when slicing UTF-8 on non-ASCII text (fixes `#129 <https://github.com/eddiethedean/formatparse/issues/129>`_).
- **Docs**: Document ``ValidatorMap`` manually in Sphinx (autodoc on Python 3.13.14 chokes on ``typing.Dict`` / ``typing.Mapping`` docstrings).

### Changed

- **Dependencies**: PyO3 0.28 → 0.29 (addresses RUSTSEC-2026-0176 / `#120 <https://github.com/eddiethedean/formatparse/issues/120>`_ and RUSTSEC-2026-0177 / `#121 <https://github.com/eddiethedean/formatparse/issues/121>`_).

## [0.8.4] - 2026-06-06

### Changed

- **Dependencies**: ``fancy-regex`` 0.17 → 0.18 (see `#116 <https://github.com/eddiethedean/formatparse/pull/116>`_).

## [0.8.3] - 2026-06-06

### Fixed

- **Core**: ``field_types_match`` compares ``Custom`` payloads on repeated names; escape-aware ``count_capturing_groups``; ``validate_field_name`` and ``MAX_FIELDS`` enforced in ``parse_pattern``; width/precision capped at 1000; custom type names preserve ``_``; integer ``:d`` no longer accepts leading newlines; UTF-8-safe lookaround error truncation.
- **Matching**: ``findall`` fast path validates alignment/precision like ``parse``; ``search`` ``Match`` spans respect ``pos``; ``Match.evaluate_result`` validates captures; ``__eq__`` errors propagate; ``Results`` slices convert only requested indices.
- **Python API**: ``BidirectionalPattern`` mixed named+positional ``format``/``validate``; ``ValidationPipeline.apply`` returns result and rejects unknown modes; ``parse_batch`` rejects a bare ``str``; ``in_range`` rejects ``bool``; validator keys must be ``str`` or ``int``; bidirectional patterns with attribute/item access in field names are rejected.

### Changed

- **Test suite**: replaced tautological error-path assertions with pinned behavior; strengthened bidirectional validation, ``findall_iter`` / ``max_matches``, composition, validation pipeline, and pattern-cache coverage; trimmed duplicate smoke tests and adopted shared ``conftest`` fixtures.
- **Stricter compile-time validation** (may reject patterns previously accepted): repeated field names with mismatched **custom** types; field names longer than 200 characters; more than 100 fields; width or precision above 1000.
- **Security**: document bidirectional ``str.format`` trust boundary in ``SECURITY.md`` and ``docs/security.rst``; reject unsafe attribute/item-access field names in ``BidirectionalPattern`` at construction.

## [0.8.2] - 2026-05-22

### Added

- **`ty` type checking**: ``_formatparse.pyi`` stubs, stricter typing in ``formatparse/``, and ``[tool.ty]`` configuration (tests use targeted overrides).
- ``findall`` and ``findall_iter`` (including :meth:`FormatParser.findall_iter`) accept optional ``max_matches`` to cap how many non-overlapping matches are returned on untrusted input.

### Changed

- **Dependencies**: PyO3 0.28 (with API migration), ``fancy-regex`` 0.17, ``lru`` 0.18, ``rayon`` 1.12; Sphinx / myst-parser / RTD theme bumps for docs; GitHub Actions artifact actions v7/v8.
- **MSRV**: Rust **1.83** (required by PyO3 0.28).
- Pattern LRU cache emits a :mod:`warnings` message when a hash hit fails full verification (e.g. in-place mutation of ``converter.pattern`` on a reused ``extra_types`` dict).

### Fixed

- :class:`BidirectionalPattern` now passes ``extra_types`` to :func:`compile` so custom-type regexes are strict at compile time, not only on :meth:`~BidirectionalPattern.parse`.
- :meth:`FormatParser.parse` and :meth:`FormatParser.search` re-resolve the compiled parser through the pattern cache when call-time ``extra_types`` differ from compile-time fingerprints, so custom converters use their ``@with_pattern`` regex instead of the ``\S+`` fallback (and no longer raise ``ValueError`` on non-matching text that the loose regex would accept).
- :class:`BidirectionalPattern` validation constraints are derived from compiled field metadata (``field_constraints``), fixing incorrect constraint extraction for nested brace specs and custom type names.

## [0.8.1] - 2026-05-15

### Changed

- **Python package layout**: split the monolithic ``formatparse`` module into focused submodules (``api``, ``validation``, ``bidirectional``, etc.) with unchanged ``from formatparse import …`` surface.
- **Rust internals**: phased SOLID refactor—``CompiledFields`` on ``FormatParser``, split ``types/regex`` and ``parser/matching`` modules, pattern compilation in ``formatparse-core``, unified builtin conversion via ``builtin_convert``, and ``format_parser`` / ``findall_iter`` module splits. No intended public API or match-semantics changes.

### Maintenance

- **Quality**: ``ruff``, ``mypy`` (check target 3.9+), ``cargo clippy -D warnings``, and ``rustfmt`` clean across the workspace.

## [0.8.0] - 2026-05-15

### Added

- **Multiline fields (`:ml`)** for captures that may span newlines, with greedy/non-greedy boundaries like plain string fields (#8). **Width, precision, alignment, and fill** are supported for `:ml` the same way as for string fields (#70, #75).
- **Indent-block fields (`:blk`)**: same boundary rules as `:ml`, then **dedent** by removing the largest common prefix of spaces and tabs on each line (blank lines do not set the margin; tabs count as single characters) (#69).
- **Pattern line continuations**: a backslash immediately before end-of-line continues the **format pattern** on the next line (`\r\n` or `\n`); doubled backslashes keep a literal newline; leading spaces and tabs on the continued line are stripped (#68).
- **`findall_iter`** for incremental iteration over `findall`-style matches (#13).
- **`parse_batch`** to parse many strings with one compiled parser (#14).
- **`:brace` field type** for capturing a literal `{...}` payload in the input (#15).
- **Datetime strftime**: merge adjacent strftime fragments that share a field name into a single datetime conversion (#4).
- **Composition**: embed a compiled `FormatParser` as a custom type so a field is parsed by a child parser and returns a nested `ParseResult`, via `composed_type` / `extra_types` (#7).
- **Post-parse validators**: `ValidationError`, `MultipleValidationErrors`, `apply_validators`, `validator` decorator, `parse` / `compile` / `ValidatedParser` with `validators=`, and built-ins **`in_range`** / **`non_empty_str`** (#10).
- **Validation pipeline** (`ValidationPipeline`): ordered per-field validators, `validation_mode` **`strict`** / **`collect`** / **`lenient`**, `parse(..., pipeline=...)`, whole-result **hooks** for cross-field checks, **`parse_with_validation`**, and built-ins **`is_valid_email`** / **`is_valid_url`** (heuristic checks, not full RFC compliance or security audits) (#11, #74–#78).
- **Regex lookaround assertions** after the type token for **integer** (``:d`` and related) and **float** (``:f`` / ``:F``) fields: append ``(?=…)``, ``(?!…)``, ``(?<=…)``, or ``(?<!…)`` groups so the numeric capture stays zero-width outside the field span (issues `#9 <https://github.com/eddiethedean/formatparse/issues/9>`_, upstream `parse#209 <https://github.com/r1chardj0n3s/parse/issues/209>`_). Compiled format patterns use the **`fancy-regex`** engine; **simple literal** positive lookarounds may be rewritten as non-capturing groups for correct anchoring. Lookarounds are rejected inside strftime ``%…`` type tails for this release.
- **Nested format patterns** in a field's format specification (e.g. ``{outer:{inner:d}}``): the inner ``{…}`` is compiled as its own pattern, the outer capture is parsed again, and nested values appear as ``ParseResult`` objects under ``named`` (issue `#12 <https://github.com/eddiethedean/formatparse/issues/12>`_; upstream `parse#206 <https://github.com/r1chardj0n3s/parse/issues/206>`_). Brace-balanced scanning applies in the spec after ``:``; nesting depth is capped at 10; ``findall`` and ``FindallIter`` use the Python match path when nested fields are present (same rule as nested dict field names).
- **Input line continuations** for ``:ml`` and ``:blk`` captures: a backslash before end-of-line in the matched text joins lines (same odd/even backslash rules as pattern continuations in #68); leading spaces and tabs on the continued line are stripped (#80).

### Fixed

- **Empty string input** can match patterns whose fields use the default string conversion (`#`) (#16).
- **Post-parse validation**: `_validator_field_value` no longer returned `None` for valid `fixed` indices (incorrect `return` indentation under the bounds check).
- **`ValidationPipeline` `collect` mode**: all hooks still run when field validators fail; field and hook failures are merged into a single **`MultipleValidationErrors`** (field errors first in validator key order, then hook errors in registration order) (#11).
- **Float `f` / `F` with `.0` precision** (e.g. ``{:02.0f}``): accept integer-shaped captures such as ``20``, matching ``str.format`` output for those specs (#84; upstream `parse#159 <https://github.com/r1chardj0n3s/parse/issues/159>`_).
- **CI:** Skip pympler-based memory tests on **PyPy** (`SummaryTracker` / `asizeof` raises `KeyError` on PyPy 3.11).
- **CI / ReDoS guard:** Raise the post-regex-compile wall-clock cap from **200ms to 500ms** so slow shared runners (e.g. macOS Intel) do not spuriously reject valid patterns; documentation updated accordingly.
- **Pattern LRU cache:** after a hash hit, the entry is checked against the full normalized pattern and ``extra_types`` fingerprint so a colliding key cannot return the wrong compiled parser.
- **Fixed-width string fields with literals beside the field** (e.g. ``"{s:<5.5} "`` vs ``"abc   "``): when width and precision are equal, the compiled fragment is exactly ``prec`` characters so trailing (or leading) pattern space is not pulled into the capture (#97). **Right-aligned** fields with that same equal width and precision also accept an opaque fixed-width capture (including trailing spaces) so post-capture validation matches **parse** for those cells (#97).
- **String width/precision with literal newline after the field** (e.g. ``" {s:<4.4}\n"`` vs ``"     \n"``): bounded string fragments no longer use DOTALL ``.`` for content, so a trailing ``\n`` in the input is not consumed as part of the field (#95). The same bounded runs also exclude VT, FF, NEL (U+0085), U+2028 LINE SEPARATOR, and U+2029 PARAGRAPH SEPARATOR so those line boundaries cannot be absorbed under ``(?s)`` when they appear as literals after the field.
- **Integer and radix fields with both width and precision** (e.g. ``"{:2.2d}{:2.2d}"``, ``"#{:2.2x}{:2.2x}"``): digit runs use inclusive min/max bounds (parse semantics: width = minimum digits, precision = maximum) so adjacent fields no longer steal digits with a greedy ``+`` (#82; upstream `parse#107 <https://github.com/r1chardj0n3s/parse/issues/107>`_). Patterns that previously matched too loosely on short inputs may now return no match.
- **String fields with alignment + precision before a fixed-width integer** (e.g. ``"{n:>10.10}{x:02d}"``): leading fill in the regex is non-greedy so the slice for the width/precision content is left for the following digit field (#88; related `parse#218 <https://github.com/r1chardj0n3s/parse/issues/218>`_).
- **Default string fields next to literals** (e.g. ``"/{name}"``): an empty capture is allowed when it matches ``str.format`` output such as ``"/"`` for ``name=""`` (#83; upstream `parse#136 <https://github.com/r1chardj0n3s/parse/issues/136>`_). Applies to full-string **parse** / **compile().parse**; **search** / **findall** still use ``.+?`` for those segments so unanchored matching does not stop early.
- **Integer `d`**: leading spaces and tabs before decimal digits are accepted (e.g. ``parse("{a:d}", "    0")``) for parity with padded ``str.format`` output (#81; upstream `parse#133 <https://github.com/r1chardj0n3s/parse/issues/133>`_).

### Changed

- **`compile()`** uses the same pattern LRU cache as `parse` / `search` / `findall` when cache keys match (#29).
- **PyO3**: **`extension-module`** is an explicit Cargo feature enabled by Maturin for wheels and `maturin develop`; plain **`cargo test`** / **`cargo clippy`** on `formatparse-pyo3` link libPython without extra linker configuration.

### Documentation

- Expanded the **custom types / `extra_types`** user guide (#17).

### Maintenance

- **CI, Makefile, and publish workflow**: pass **`--features extension-module`** when Maturin is run from **`formatparse-pyo3/`** so builds match root **`pip install`** / **`maturin develop --manifest-path`** (Maturin does not read the repo-root `pyproject` from that working directory).
- **Pytest**: skip **`tests/test_indent_block.py`** when the installed **`_formatparse`** lacks **`:blk`** / multiline validation (skip message points to **`maturin develop`** / editable install).
- **Rust**: migrate off deprecated **`ToPyObject::to_object`** (#45); remove several crate-level Clippy allows (**`manual_strip`**, **`dead_code`**, **`wrong_self_convention`**, **`if_same_then_else`**, **`too_many_arguments`**, **`type_complexity`**) (#44, #46–#50).
- **CI**: Codecov Action **`files`** input (replaces deprecated **`file`**); Dependabot bumps for Rust crates and GitHub Actions.
- **Formatting**: Ruff-format touched Python tests and package sources.
- **CI:** Standalone **Rust · formatparse-core (Linux)** job (separate row in Actions) plus matrix **Summary** table; matrix splits **Rust compile** / **Rust test** / **Python build** (`maturin build` + `pip install` wheel, no pytest until after `cargo test`) / **Python test** (`pytest`).
- **CI:** Ubuntu **PyPy 3.11** job; **``python-tests``** for ``formatparse-pyo3`` is a blocking step on Ubuntu CPython 3.11 (no ``continue-on-error``).
- **Rust:** clearer ``expect`` messages for UTF-8 invariants in line-continuation helpers and ``ResultsIterator``.

## [0.7.0] - 2026-05-14

### PyPI publish (post-tag workflow fix)

- Publish workflow: build sdist from repo root with `--manifest-path` (fixes “pyproject.toml not found” when run from `formatparse-pyo3/` only).
- Remove `[tool.maturin] python-source = "."` so `maturin sdist` does not require a repo-root `_formatparse` Python package (that check failed for this PyO3 cdylib layout on 1.12.x and 1.13.x). Publish and `[build-system].requires` use **`maturin>=1.12.6,<2.0`**.
- Linux wheel for CPython 3.8: use `manylinux2014` + `--manylinux 2014` when `manylinux_2_28` no longer ships that interpreter (avoids exit 127); pin `manylinux2014_x86_64:2026.05.01-2` because `latest` removed `/opt/python/cp38-cp38` after [manylinux#1882](https://github.com/pypa/manylinux/issues/1882).

### Added

- `formatparse_core::count_capturing_groups` for validating custom `with_pattern` regexes, including correct handling of `(?P<name>...)` named capture groups.
- Richer `ParseResult.__repr__` for REPL debugging.

### Fixed

- Pattern cache keys for `extra_types` now incorporate converter `pattern` and `regex_group_count` so cached parsers are not incorrectly reused.
- `Results` negative indexing aligned with Python list semantics.
- Zero-fill and right-align `width.precision` parsing parity with the reference `parse` library (#40).
- Trailing fill preserved for left-aligned string fields with width (#39).
- `formatparse.__version__` stable when installed from sdist/wheel (PEP 440) and fallback from `Cargo.toml` in source checkouts (#38).
- `FormatParser` pickling behavior documented and clarified for `extra_types`.

### Changed

- `findall` return type documentation: fast path returns `Results`; with `extra_types`, `evaluate_result=False`, or nested dict fields, a plain `list` is returned (matches runtime).
- Security documentation: clarify post-compile timing check vs match-time behavior; document uncapped `findall` match count within input limits.

### Maintenance

- CI: load `pytest-cov` when `PYTEST_DISABLE_PLUGIN_AUTOLOAD=1`; bump `cargo-audit` in the main CI Ubuntu step for advisory DB compatibility.
- Dependency updates (e.g. `lru` for RustSec advisories), formatting, and Clippy cleanups.

[0.9.0]: https://github.com/eddiethedean/formatparse/releases/tag/v0.9.0
[0.8.9]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.9
[0.8.8]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.8
[0.8.7]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.7
[0.8.6]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.6
[0.8.5]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.5
[0.8.4]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.4
[0.8.3]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.3
[0.8.2]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.2
[0.8.1]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.1
[0.8.0]: https://github.com/eddiethedean/formatparse/releases/tag/v0.8.0
[0.7.0]: https://github.com/eddiethedean/formatparse/releases/tag/v0.7.0
