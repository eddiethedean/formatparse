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

compile_many
------------

.. autofunction:: formatparse.compile_many

Put specific formats before a catch-all. For example, this log parser keeps
the error code as an integer and treats unrecognized lines as text.

.. doctest::

   >>> import formatparse as fp
   >>> events = fp.compile_many({
   ...     "login": "User {user} logged in from {ip}",
   ...     "error": "ERROR {code:d}: {message}",
   ...     "other": "{text}",
   ... })
   >>> event = events.parse("ERROR 404: Not found")
   >>> event.pattern_name, event["code"], event["message"]
   ('error', 404, 'Not found')
   >>> events.parse("error 404: Not found", case_sensitive=True).pattern_name
   'other'
   >>> pairs = fp.compile_many({"equal": "{x:d}/{x:d}", "pair": "{:d}/{:d}"})
   >>> pairs.parse("1/2").pattern_name
   'pair'
   >>> pairs.parse("unknown") is None
   True

The result keeps the original mapping key, including string-valued enum members.
For keys that subclass ``str``, the parser returns a subclass of
:class:`~formatparse.ParseResult` so Python can collect cycles between the key
and its result. Use ``isinstance`` to check the result type.

.. doctest::

   >>> from enum import Enum
   >>> class Event(str, Enum):
   ...     LOGIN = "login"
   >>> patterns = {Event.LOGIN: "Login {user}"}
   >>> login = fp.compile_many(patterns).parse("Login Lee")
   >>> isinstance(login, fp.ParseResult) and login.pattern_name is Event.LOGIN
   True

Reuse the compiled parser across records. Building the regex sets takes
extra time up front and can save work when late matches or misses are common.
The parser tries the first format directly, so a first hit avoids scanning
the record for later matches. After a miss, Rust's ``RegexSet`` selects
candidates from the remaining formats in one pass. Each candidate still
has to satisfy the usual field checks, such as equality for repeated names.
Unsupported regexes such as negative lookaheads, optional layouts and
locale-dependent formats keep their place in the order and run directly.
With custom converters the parser shares the converter mapping across formats
and checks each format directly. Changes to a converter's pattern take effect
even if an earlier candidate changed it during the same call.

For many records sharing one format, see :func:`formatparse.parse_batch`.

with_pattern
------------

.. autofunction:: formatparse.with_pattern

