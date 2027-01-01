Matching behavior
=================

This guide covers flags and defaults that affect how patterns match text.

Choosing an API
---------------

- :func:`~formatparse.parse` — the entire string must match the pattern (anchored).
- :func:`~formatparse.search` — find the first match anywhere in a longer string.
- :func:`~formatparse.findall` — collect all non-overlapping matches.
- :func:`~formatparse.compile` — reuse one pattern many times (best performance).
- :func:`~formatparse.findall_iter` — stream matches without building a full list.
- :func:`~formatparse.parse_batch` — parse many strings with the same pattern.

.. _match-only:

Filtering and counting without conversion
------------------------------------------

Use a compiled parser when you only need a boolean, a count or a filter
for a batch. These methods skip building a Python match or result per hit.

.. doctest::

   >>> import formatparse
   >>> parser = formatparse.compile("ID: {id:d}")
   >>> parser.is_match("ID: 123")
   True
   >>> parser.is_match("prefix ID: 123")
   False
   >>> parser.match_mask(["ID: 1", "invalid", "ID: 2"])
   [True, False, True]
   >>> parser.count_matches("ID: 1, id: 2")
   2
   >>> parser.count_matches("ID: 1, id: 2", case_sensitive=True)
   1

``is_match`` and ``match_mask`` require a full match and support omitted
optional fields. ``count_matches`` searches for non-overlapping occurrences
like ``findall_iter``. All three default to case-insensitive matching and
accept ``extra_types`` overrides. They use the converters' regex patterns
without calling the converters.

A structural match says that the text fits the pattern. For example,
``formatparse.compile("{date:ti}").is_match("2024-02-31")`` returns ``True``,
although parsing that date raises ``ValueError``.

A deferred ``Match`` can postpone checking repeated fields until evaluation.
These methods check them immediately. Built-in scalar fields use their
normal equality rules where possible, so ``01|1`` matches ``{x:d}|{x:d}``.
Bracket aliases such as ``row[item]`` and ``[row][item]`` refer to the same
dictionary key. Decimal aliases compare against the exact value of an
integer or float. Empty optional fields are omitted from nested comparisons,
while required empty strings count as values.

Split dates compare the captured components without validating the calendar
date. When directives such as ``%Y`` and ``%y`` specify the same component,
the last one takes precedence. This also applies to weekday names and numbers
and to week numbers. The last of ``%U`` and ``%W`` determines both the number
and whether weeks start on Sunday or Monday. Matching recognizes Unicode
decimal digits, treats ``PM`` and ``pm`` alike, and recognizes equivalent UTC
offsets such as ``Z``, ``+0000``, and ``+00:00``.

Patterns with both ``{a}`` and ``{a[b]}`` raise ``ValueError`` at compile time
in either order. A whole-string match can omit an optional parent such as
``{a?}``. Scans require the complete layout, so ``search``, ``findall``,
``findall_iter`` and ``count_matches`` raise ``ValueError`` for ``{a?}/{a[b]}``
before looking for matches.

Repeated nested fields compare their child values, whether the field is
written as ``{r:{n:d}}`` or ``{[r]:{n:d}}``. Both spellings can appear in the
same pattern, in either order. Two nested NaN values compare unequal.
Nested literals follow the caller's ``case_sensitive`` setting.

.. doctest::

   >>> parser = formatparse.compile("{a:{v:d}} / {a:{v:d}}")
   >>> parser.is_match("042 / 42")
   True
   >>> parser.match_mask(["042 / 42", "042 / 43"])
   [True, False]
   >>> parser.count_matches("042 / 42, 042 / 43")
   1

Fields that require Python conversion, including custom types, compare
the captured text exactly. If a custom converter would make different
strings equal, use ``parse`` or ``findall_iter`` with evaluation enabled.

``case_sensitive``
------------------

Defaults:

- :func:`~formatparse.parse` — ``False``
- :func:`~formatparse.search` — ``True``
- :func:`~formatparse.findall` — ``False``
- :meth:`~formatparse.FormatParser.parse` — ``False``
- :meth:`~formatparse.FormatParser.search` — ``True``
- :meth:`~formatparse.FormatParser.findall_iter` — ``False``

When migrating from the original ``parse`` package, verify case sensitivity if
matches differ unexpectedly.

``evaluate_result``
-------------------

When ``True`` (default), captured text is converted to typed values (integers,
datetimes, etc.). When ``False``, :func:`~formatparse.findall` / :func:`~formatparse.findall_iter`
may yield raw :class:`Match` objects instead of :class:`~formatparse.ParseResult`.

``findall`` return type
-----------------------

- **Default fast path** — :class:`~formatparse.Results` (list-like)
- **`extra_types` provided** — plain ``list``
- **`evaluate_result=False`** — ``list`` of :class:`Match` / results
- **Nested dict field names** — plain ``list``

``search`` slice: ``pos`` and ``endpos``
----------------------------------------

:func:`~formatparse.search` searches only within ``string[pos:endpos]``. Both arguments
are **Unicode character indices** (like Python slicing), not UTF-8 byte offsets.

.. doctest::

   >>> from formatparse import search
   >>> search("x:{v:d}", "aaa x:1 bbb", pos=4).named['v']
   1
   >>> search("🚀{v:d}", "a🚀42", pos=1).named['v']
   42

``max_matches``
---------------

:func:`~formatparse.findall` and :func:`~formatparse.findall_iter` accept ``max_matches``
to cap how many non-overlapping matches are returned. Use this for untrusted input;
see :doc:`../security`.

Match spans
-----------

:class:`~formatparse.ParseResult` exposes:

- **span** — ``(start, end)`` of the full match
- **spans** — per-field spans keyed by name or index
- **field_spans** — named fields only
- **spans_for(name)** — every occurrence of a named field in input order
- **path_spans** — :ref:`capture paths <capture-paths>` including nested fields

See :doc:`../api/native_reference`.
