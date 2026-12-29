Native types reference
======================

``ParseResult``, ``FormatParser``, ``MultiFormatParser``, ``FindallIter``, and ``Results`` are implemented in
Rust (``_formatparse``). When the extension is built, :doc:`classes` and
:doc:`types_and_iterators` autoclass pages include live members. This page documents
the public surface for readers and for stubbed doc builds.

See also :repo:`_formatparse.pyi` for type-checker stubs.

ParseResult
-----------

- **pattern_name** — The winning key for :func:`~formatparse.compile_many`,
  or ``None`` for ordinary results. A captured field named ``pattern_name``
  remains accessible through ``result["pattern_name"]``.
- **named** — ``dict[str, Any]``: named field values (read-only mapping).
- **fixed** — ``tuple[Any, ...]``: positional field values (read-only).
- **span** — ``tuple[int, int]``: ``(start, end)`` character indices of the full match.
- **start** / **end** — ``int``: match bounds (same as ``span[0]`` / ``span[1]``).
- **spans** — ``dict[Hashable, tuple[int, int]]``: per-field spans keyed by name or
  positional index.
- **field_spans** — ``dict[str, tuple[int, int]]``: spans for named fields only.
- **spans_for(name)** — ``list[tuple[int, int]]`` of half-open character spans for
  every capture of the original field name, in input order. Missing or omitted
  fields return an empty list. Each call returns a fresh list from saved offsets.
- **path_spans** — ``dict[tuple[str | int, ...], tuple[int, int]]`` maps
  :ref:`capture paths <capture-paths>` to half-open character spans in the
  input of this result.
- **\_\_getitem\_\_** — access by field name (``str``), positional index or slice.
  Positional indices can be integers or objects that implement ``__index__``.
  Integer indices follow ``fixed`` tuple indexing. For example, ``result[-1]`` returns the last
  positional field, and out-of-range indices raise ``IndexError``.
- **\_\_contains\_\_** — test whether a field name or positional index is valid,
  including negative indices.

For example, the same integer can have different spellings in the input:

.. doctest::

   >>> import formatparse
   >>> text = "雪[042|42|0042]"
   >>> result = formatparse.search("[{x:d}|{x:d}|{x:d}]", text)
   >>> result.named
   {'x': 42}
   >>> result.spans["x"]
   (2, 5)
   >>> result.spans_for("x")
   [(2, 5), (6, 8), (9, 13)]
   >>> [text[start:end] for start, end in result.spans_for("x")]
   ['042', '42', '0042']

For a repeated name, ``spans`` and ``field_spans`` report the first occurrence.
For a date assembled from several directives, that span covers the whole
date and ``spans_for`` returns the individual fragments. The separate
``path_spans`` mapping keeps the last capture for a shared tuple path.

FormatParser
------------

Compiled pattern object returned by :func:`~formatparse.compile`.

- **parse(string, case_sensitive=False, extra_types=None, evaluate_result=True)** —
  match the full string; returns :class:`~formatparse.ParseResult` or ``None``.
- **search(string, case_sensitive=True, extra_types=None, evaluate_result=True)** —
  find first match anywhere in ``string``.
- **findall_iter(string, case_sensitive=False, extra_types=None, evaluate_result=True, max_matches=None)** —
  iterator over matches.
- **is_match(string, case_sensitive=False, extra_types=None)** — return a
  ``bool`` indicating whether the entire string matches.
- **count_matches(string, case_sensitive=False, extra_types=None)** — return the
  number of non-overlapping occurrences as an ``int``. Uses the search pattern
  and the same rules for zero-width matches as ``findall_iter``.
- **match_mask(strings, case_sensitive=False, extra_types=None)** — return a
  ``list[bool]`` with one full-string result per input, in order. Accepts an
  iterable of strings. An empty iterable returns ``[]``. Passing a single
  ``str``, ``bytes`` or any non-string element raises ``TypeError``.
- **named_fields** — list of named field names in the pattern.
- **capture_metadata** — ordered capture descriptors (see below).
- **field_constraints** — list of field constraint dicts from the pattern.
- **regex_subpattern** — regex subpattern string used internally.
- **regex_capturing_group_count** — number of capturing groups.
- **format** — object with **format(\*args)** for bidirectional formatting when the
  pattern supports it.

These three :ref:`match-only methods <match-only>` check structure without
calling converters. A match can still fail during conversion. The usual
input length and null byte checks apply to each string.

Pickling stores only the pattern string; pass ``extra_types`` again after
``pickle.loads`` when the pattern uses custom types.

Inspecting captures before a match
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Read ``parser.capture_metadata`` to check which keys a pattern can produce.
Each read returns a fresh list of ``formatparse.CaptureMetadata`` dictionaries
in pattern order, without matching input or running converters.

.. doctest::

   >>> import formatparse
   >>> p = formatparse.compile("{user-id} {person[age]:d} {person.name} {user-id}")
   >>> [(f["path"], f["occurrence"]) for f in p.capture_metadata]
   [(('user-id',), 0), (('person', 'age'), 0), (('person.name',), 0), (('user-id',), 1)]
   >>> person, = formatparse.compile("{person:{name}|{age:03d}}").capture_metadata
   >>> [(f["key"], f["path"], f["format_spec"]) for f in person["children"]]
   [('name', ('person', 'name'), ''), ('age', ('person', 'age'), '03d')]

- ``key`` is the original field name or the zero-based index in the local
  result's ``fixed`` tuple. ``path`` includes any parent captures and uses the
  same segments as ``ParseResult.path_spans``. Brackets split keys, dots stay literal.
- ``occurrence`` counts earlier uses of this key at the same level.
  ``optional`` marks fields such as ``{prefix?}`` that can be absent.
- ``format_spec`` preserves the specification in the compiled pattern, including
  padding, precision and nested syntax. It excludes the colon and is empty
  for an unspecified format.
- ``children`` lists inline nested captures. A built-in leaf has an empty list.
  Custom types and fields handled by compile-time converters (including
  composed types) have ``None`` because the output depends on the callable.
  Inline children inherit those converters. Merged date fragments such as
  ``{day:%Y}-{day:%m}-{day:%d}`` stay built-in even with a ``strftime`` converter.
  Per-call overrides do not change this compiled description.

FindallIter
-----------

Iterator returned by :func:`~formatparse.findall_iter` and
:meth:`~formatparse.FormatParser.findall_iter`. Implements ``__iter__`` and
``__next__`` yielding :class:`~formatparse.ParseResult` instances (or ``None`` at end).

Results
-------

List-like container returned by :func:`~formatparse.findall` on the default fast path.

- **\_\_len\_\_** — number of matches.
- **\_\_getitem\_\_** — index or slice of :class:`~formatparse.ParseResult` items.
- **\_\_iter\_\_** — iterate matches.

With ``extra_types``, ``evaluate_result=False``, or nested dict field names,
:func:`~formatparse.findall` returns a plain Python ``list`` instead.
