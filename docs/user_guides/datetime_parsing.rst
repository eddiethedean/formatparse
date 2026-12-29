DateTime Parsing
================

formatparse supports parsing various datetime formats through type specifiers.

Supported DateTime Formats
---------------------------

ISO 8601 Format (``:ti``)
~~~~~~~~~~~~~~~~~~~~~~~~~~

Parse ISO 8601 datetime strings:

.. doctest::

   >>> from formatparse import parse
   >>> result = parse("{date:ti}", "2024-01-15T10:30:00")
   >>> isinstance(result.named['date'], type(parse("{date:ti}", "2024-01-15T10:30:00").named['date']))
   True
   >>> result.named['date'].year
   2024
   >>> result.named['date'].month
   1
   >>> result.named['date'].day
   15

In ``:ti``, ``:tt``, ``:ta`` and ``:tg``, omitted seconds default to zero.
Use ASCII digits for seconds and for the fractional part of ``:ti``.
Conversion raises ``ValueError`` for non-ASCII decimal digits in these
components. ISO fractions are padded on the right or truncated to six
digits after validation.

.. doctest::

   >>> parse("{t:ti}", "2024-01-15T10:30")["t"].second
   0
   >>> parse("{t:ti}", "2024-01-15T10:30:45.123")["t"].microsecond
   123000

12-hour and 24-hour Times
~~~~~~~~~~~~~~~~~~~~~~~~~

In ``:tt``, ``:ta`` and ``:tg``, an hour followed by ``AM`` or ``PM`` must be
between 1 and 12. Conversion raises ``ValueError`` for times such as
``13:00 AM`` and ``00:30 PM``. Without a suffix, hours range from 0 to 23.

.. doctest::

   >>> parse("{t:tt}", "12:30 AM")["t"].hour
   0
   >>> parse("{t:tt}", "12:30 PM")["t"].hour
   12
   >>> parse("{t:tt}", "13:00")["t"].hour
   13

HTTP Date Format (``:th``)
~~~~~~~~~~~~~~~~~~~~~~~~~~~

Parse HTTP-style date/time strings (common in access logs), for example
``21/Nov/2023:00:07:11 +0000``. Prefer ``:ti`` (ISO 8601) for new code; use
``:th`` when matching legacy log lines.

.. doctest::

   >>> result = parse("{date:th}", "21/Nov/2023:00:07:11 +0000")
   >>> result.named['date'].year
   2023
   >>> result.named['date'].month
   11
   >>> result.named['date'].day
   21

If your input does not match this shape, test with a sample line or use a
custom ``@with_pattern`` converter (see :doc:`custom_types`).

RFC 2822 Format (``:te``)
~~~~~~~~~~~~~~~~~~~~~~~~~~

The weekday is optional. If supplied, it must match the local calendar date
in the email header, even when the UTC date differs
(`RFC 2822 section 3.3 <https://www.rfc-editor.org/rfc/rfc2822.html#section-3.3>`_).
A mismatch raises ``ValueError`` when the field is converted.

The RFC 2822 zone ``-0000`` indicates UTC with no local timezone information
and returns a naive datetime, matching Python's ``email.utils.parsedate_to_datetime``.
The zone ``+0000`` returns an aware datetime with a zero offset.

.. doctest::

   >>> result = parse("{date:te}", "Mon, 15 Jan 2024 10:30:00 +0000")
   >>> isinstance(result.named['date'], type(parse("{date:ti}", "2024-01-15T10:30:00").named['date']))
   True
   >>> result.named['date'].year
   2024
   >>> parse("{date:te}", "15 Jan 2024 10:30:00 +0000")["date"] == result["date"]
   True

Global Date Format (``:tg``)
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Parse global date format (day/month):

.. doctest::

   >>> result = parse("{date:tg}", "15/01/2024")
   >>> isinstance(result.named['date'], type(parse("{date:ti}", "2024-01-15T10:30:00").named['date']))
   True
   >>> result.named['date'].day
   15

US Date Format (``:ta``)
~~~~~~~~~~~~~~~~~~~~~~~~~

Parse US date format (month/day):

.. doctest::

   >>> result = parse("{date:ta}", "01/15/2024")
   >>> isinstance(result.named['date'], type(parse("{date:ti}", "2024-01-15T10:30:00").named['date']))
   True
   >>> result.named['date'].month
   1

Ctime Format (``:tc``)
~~~~~~~~~~~~~~~~~~~~~~~

Parse ctime() format:

.. doctest::

   >>> result = parse("{date:tc}", "Mon Jan 15 10:30:00 2024")
   >>> isinstance(result.named['date'], type(parse("{date:ti}", "2024-01-15T10:30:00").named['date']))
   True
   >>> result.named['date'].year
   2024

System Log Format (``:ts``)
~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Parse Linux system log format:

.. doctest::

   >>> result = parse("{date:ts}", "Jan 15 10:30:00")
   >>> isinstance(result.named['date'], type(parse("{date:ti}", "2024-01-15T10:30:00").named['date']))
   True
   >>> result.named['date'].month
   1

Custom DateTime Formats (``:strftime``)
----------------------------------------

You can use custom datetime formats with strftime-style patterns:

.. doctest::

   >>> result = parse("{date:%Y-%m-%d}", "2024-01-15")
   >>> result.named['date'].year
   2024
   >>> result.named['date'].month
   1
   >>> result.named['date'].day
   15

Timezone Handling
-----------------

Time-only formats with ``%z`` return a timezone-aware ``datetime.time``.
Omitting the offset produces a naive time.

When a date omits the year, parsing uses the current local year to resolve
week numbers and day-of-year values. If a directive occurs more than once,
its last occurrence supplies the value. Each ``%z`` offset must be valid,
even when a later offset replaces it. Locale formats such as ``%x`` supply
their components in pattern order. In ``%Y %x``, the year from ``%x`` wins.

Compact times such as ``930`` with ``%H%M`` follow Python's ``strptime``
rules even with repeated directives. Searches for ``%c``, ``%x`` and ``%X``
use the locale active when the pattern is compiled. The shared pattern
cache distinguishes different ``LC_TIME`` settings.

.. doctest::

   >>> parse("{:%G%V%u %z %z}", "2024153 +0100 +0200")[0].isoformat()
   '2024-04-10T00:00:00+02:00'
   >>> parse("{:%H:%M%z}", "12:30+0530")[0].isoformat()
   '12:30:00+05:30'

With ``:tt``, ``:ta``, ``:te`` and ``:th``, a numeric offset ends after two minute
digits. A numeric field can follow it without a separator.

.. doctest::

   >>> record = parse("{t:tt}{id:02d}", "12:34 +010042")
   >>> record["t"].isoformat(), record["id"]
   ('12:34:00+01:00', 42)

Numeric offsets require hours from 0 through 23 and minutes from 0 through 59.
An invalid component raises ``ValueError`` during conversion. Some patterns,
including ``:tg``, can reject malformed offsets during matching.

Parsed datetimes may include timezone information. The `FixedTzOffset` class
represents fixed timezone offsets:

.. doctest::

   >>> from formatparse import FixedTzOffset
   >>> from datetime import datetime
   >>> tz = FixedTzOffset(300, "EST")  # UTC-5 (300 minutes)
   >>> dt = datetime(2024, 1, 15, 12, 0, tzinfo=tz)
   >>> tz.utcoffset(dt)
   datetime.timedelta(seconds=18000)
   >>> tz.tzname(dt)
   'EST'

A fixed offset keeps its name and offset when you copy a parsed datetime
with ``copy.deepcopy`` or round-trip it through ``pickle``.

.. doctest::

   >>> import pickle
   >>> restored = pickle.loads(pickle.dumps(dt))
   >>> restored.utcoffset() == dt.utcoffset() and restored.tzname() == dt.tzname()
   True

Example: Parsing Log Entries
-----------------------------

Parse datetime from log entries:

.. doctest::

   >>> result = parse("{timestamp:ts} {level} {message}", "Jan 15 10:30:00 INFO Application started")
   >>> result.named['timestamp'].month
   1
   >>> result.named['level']
   'INFO'
   >>> result.named['message']
   'Application started'

