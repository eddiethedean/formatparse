Exceptions
==========

.. _conversion-context:

Conversion failures
-------------------

A mismatch returns ``None``. When a capture matches but its conversion
fails, the parser raises the original exception with a
``formatparse_context`` attribute. Existing exception handlers still work.

.. doctest::

   >>> import formatparse as fp
   >>> parser = fp.compile("{event} {day:ti}")
   >>> parser.parse("deploy tomorrow") is None
   True
   >>> try:
   ...     parser.parse("deploy 2024-02-31")
   ... except ValueError as exc:
   ...     context = exc.formatparse_context
   >>> context.field, context.specifier, context.span
   ('day', 'ti', (7, 17))
   >>> context.path
   ('day',)

.. autoclass:: formatparse.ConversionContext
   :members:
   :inherited-members:

The offsets count Unicode characters from the start of the original string,
even for a search with a nonzero ``pos``. Nested and composed fields include
the parent keys in ``path``. For a datetime assembled from separate captures,
``span`` is ``None``. The context stores no copy of the input.

The same details are available when a converter raises during iteration or
``Match.evaluate_result()``. With ``parse_batch(..., collect_errors=True)``,
read the fields directly from :class:`formatparse.BatchConversionError`.
Use ``getattr(exc, "formatparse_context", None)`` when a handler also catches
other errors, such as invalid patterns or input validation failures.

PatternParseMismatch
--------------------

.. autoexception:: formatparse.PatternParseMismatch

OptionalFieldLimitError
-----------------------

.. autoexception:: formatparse.OptionalFieldLimitError

ValidationError
---------------

.. autoexception:: formatparse.ValidationError

ValidationWarning
-----------------

.. autoexception:: formatparse.ValidationWarning

MultipleValidationErrors
------------------------

.. autoexception:: formatparse.MultipleValidationErrors

RepeatedNameError
-----------------

.. autoexception:: formatparse.RepeatedNameError
