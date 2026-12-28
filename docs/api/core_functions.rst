Core Functions
==============

parse
-----

.. autofunction:: formatparse.parse

When a captured value fails to convert, inspect the exception's
``formatparse_context`` attribute. See :ref:`conversion-context` for an example.

.. note::

   For some malformed patterns (for example a missing ``}`` after a field), :func:`parse`
   returns ``None`` while :func:`compile` raises :exc:`formatparse.PatternParseMismatch`
   (a subclass of :exc:`ValueError`). Other invalid patterns may still raise plain
   :exc:`ValueError` from both APIs. This mirrors the original ``parse`` library.

search
------

.. autofunction:: formatparse.search

findall
-------

.. autofunction:: formatparse.findall

findall_iter
------------

.. autofunction:: formatparse.findall_iter

parse_batch
-----------

.. autofunction:: formatparse.parse_batch

.. autoclass:: formatparse.BatchConversionError
   :members:
   :inherited-members:

To try another pattern only for mismatches, check for ``None``. A row with
an invalid calendar date already matched the pattern.

.. doctest::

   >>> import formatparse as fp
   >>> rows = ["2024-01-01", "oops", "2024-02-31", "2024-01-03"]
   >>> results = fp.parse_batch("{day:ti}", rows, collect_errors=True)
   >>> [rows[i] for i, result in enumerate(results) if result is None]
   ['oops']
   >>> error = results[2]
   >>> isinstance(error, fp.BatchConversionError)
   True
   >>> error.index, error.field, error.specifier, error.span
   (2, 'day', 'ti', (0, 10))
   >>> isinstance(error.cause, ValueError)
   True
   >>> results[3]["day"].day
   3

parse_with_validation
----------------------

.. autofunction:: formatparse.parse_with_validation

compile
-------

.. autofunction:: formatparse.compile

with_pattern
------------

.. autofunction:: formatparse.with_pattern

