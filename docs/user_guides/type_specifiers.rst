Type specifiers cheat sheet
============================

Quick reference for common field type codes (token after ``:`` in ``{name:spec}``).
See :doc:`patterns` for full syntax.

- ``d`` — integer (decimal)
- ``b`` — binary integer
- ``o`` — octal integer
- ``x`` / ``X`` — hex integer
- ``f`` — Python ``float``
- ``F`` — exact ``decimal.Decimal`` from the captured text
- ``e`` / ``E`` — scientific notation
- ``g`` / ``G`` — ``int`` for plain integers, ``float`` for decimal points, exponents, infinity and NaN
- ``s`` — string (default for unnamed fields)
- ``ti`` — ISO 8601 datetime
- ``th`` — HTTP / log-style datetime
- ``te`` — RFC 2822 email date
- ``tg`` — global date (day/month)
- ``ta`` — US date (month/day)
- ``tc`` — ``ctime`` format
- ``ts`` — system log (``Jan 15 10:30:00``)
- ``%...`` — ``strftime``-style custom datetime
- ``ml`` — multiline string field
- ``blk`` — indented block (dedented after capture)
- ``brace`` — literal ``{`` / ``}`` in captures
- **Custom name** — key in ``extra_types`` (``@with_pattern``)

General numeric fields (``g`` and ``G``) preserve large integers up to Python's
configured limit on decimal digits for string-to-integer conversion.

.. doctest::

   >>> from formatparse import parse
   >>> parse("{n:g}", "9223372036854775809")["n"]
   9223372036854775809
   >>> parse("{n:G}", "42e0")["n"]
   42.0

Explicit integer fields (``d``, ``i``, ``b``, ``o``, ``x``, ``X``) accept values from ``-9223372036854775808`` to
``9223372036854775807`` inclusive. For example, ``{n:x}`` reads
``-0x8000000000000000`` as the lower limit.

Width, alignment (``<``, ``>``, ``^``), fill, and precision follow Python
``format()``-style rules where supported. See :doc:`patterns` and
:doc:`datetime_parsing`.
