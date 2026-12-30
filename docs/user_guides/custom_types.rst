Custom Types
============

formatparse allows you to define custom type converters using the `with_pattern()`
decorator. This enables parsing of custom formats and types.

Basic Custom Types
------------------

Use the `with_pattern()` decorator to create a custom type converter:

.. doctest::

   >>> from formatparse import parse, with_pattern
   >>> @with_pattern(r'\d+')
   ... def parse_number(text):
   ...     return int(text)
   >>> result = parse("Answer: {:Number}", "Answer: 42", {"Number": parse_number})
   >>> result.fixed[0]
   42
   >>> type(result.fixed[0])
   <class 'int'>

The decorator adds a ``pattern`` attribute to your function, which formatparse
uses to match the text before calling your converter function.

Compile-time ``extra_types``
----------------------------

Custom-type regex fragments are fixed when the pattern is **compiled**. Pass
``extra_types`` to :func:`compile` (or use :func:`parse` / :func:`search` / :func:`findall`,
which compile through the shared cache with your mapping) so fields like ``{:Number}``
use your ``@with_pattern`` regex. If you :func:`compile` without ``extra_types`` and only
supply them on :meth:`FormatParser.parse`, formatparse still merges converters at call
time and re-resolves the cached parser so matching stays consistent with top-level
:func:`parse` (strict regex, ``None`` on mismatch—not a loose ``\S+`` capture followed by
a converter error).

When parsing many rows with the same converters, pass the mapping to
:func:`compile` once and reuse the parser. Each call to
:meth:`FormatParser.parse` checks the current ``pattern`` and
``regex_group_count`` before matching. When these match the original
settings and the format is independent of the time locale, the parser
can reuse its regex without consulting the shared cache.

With a single Python converter function, you can add, change or delete
its ``pattern`` after compilation. The parser remembers the original regex
and one replacement. Deleting ``pattern`` selects the default ``\S+`` regex,
which requires at least one non-whitespace character. The parser keeps
that default layout after its first use, even if you restore the original
pattern and then delete it again. Assigning ``pattern = ""`` instead
matches an empty string.

This optimization applies to ordinary strings without a composed parser
or a time locale dependency. Per-call overrides leave the saved replacement
alone. Two parsers can share a compiled regex while calling different
converter functions.

Deferred conversion
-------------------

With ``evaluate_result=False``, the match keeps the converters supplied at
compile time and at the call site. An override applies only to the
specified keys for that call.

For repeated names in a deferred scan, the converter can change which
captures compare equal. The match span is provisional. Evaluation may
select an overlapping candidate or return ``None`` if none qualifies. Use
the evaluated result's span for the final position. A single long candidate
can contain several shorter matches. Keep each non-None result to recover
all of them.

For a repeated built-in ``:F`` field, unequal decimals return ``None`` even
when their values would round to the same binary float. This also applies
to deferred calls to ``parse`` and ``parse_batch``.

To keep evaluated results disjoint, use the same converters throughout
a scan. Asking for a later item first can evaluate earlier items in the
same overlapping sequence. Their results are saved until requested or until
the caller releases those matches. Evaluating an item again reruns its
converters. Repeated access to a bound method on the same instance shares
scan progress.

.. doctest::

   >>> raw = parse("{:Number}", "007", {"Number": parse_number}, evaluate_result=False)
   >>> raw.evaluate_result()[0]
   7
   >>> raw.evaluate_result(extra_types={"Number": str})[0]
   '007'
   >>> raw.evaluate_result()[0]
   7
   >>> from formatparse import search
   >>> pair = search("{x:w}|{x:w}", "a|A", evaluate_result=False)
   >>> pair.evaluate_result() is None
   True
   >>> pair.evaluate_result(extra_types={"w": str.lower})["x"]
   'a'
   >>> from formatparse import findall
   >>> pairs = findall("{x:w}|{x:w}", "a|A|A|a", evaluate_result=False)
   >>> [m.evaluate_result(extra_types={"w": str.lower}).span for m in pairs]
   [(0, 3), (4, 7)]
   >>> pairs = findall("{x:d}{x:d}", "0x11a11b12", evaluate_result=False)
   >>> [r.span for r in map(lambda m: m.evaluate_result(), pairs) if r is not None]
   [(2, 4), (5, 7)]

Regex Patterns
--------------

The pattern parameter is a regular expression that defines what text should match:

.. doctest::

   >>> @with_pattern(r'[A-Z]{2,3}')
   ... def parse_code(text):
   ...     return text.upper()
   >>> result = parse("Code: {:Code}", "Code: abc", {"Code": parse_code})
   >>> result.fixed[0]
   'ABC'

Regex Groups
------------

If your regex pattern contains capturing groups (parentheses), specify the number
of groups using the ``regex_group_count`` parameter:

.. doctest::

   >>> @with_pattern(r'(\d+)-(\d+)', regex_group_count=2)
   ... def parse_range(text):
   ...     # text will contain the full match, groups are available separately
   ...     return tuple(map(int, text.split('-')))
   >>> result = parse("Range: {:Range}", "Range: 10-20", {"Range": parse_range})
   >>> result.fixed[0]
   (10, 20)

Integration with parse/search/findall
--------------------------------------

Custom types work with all parsing functions:

.. doctest::

   >>> @with_pattern(r'\d+\.\d+')
   ... def parse_version(text):
   ...     return tuple(map(int, text.split('.')))
   >>> result = parse("Version: {:Version}", "Version: 1.2", extra_types={"Version": parse_version})
   >>> result.fixed[0]
   (1, 2)
   
   >>> from formatparse import search
   >>> result = search("v{:Version}", "Current version v2.5 installed", extra_types={"Version": parse_version})
   >>> result.fixed[0]
   (2, 5)
   
   Note: search() finds the first match in the string.
   
   >>> from formatparse import findall
   >>> results = findall("v{:Version}", "v1.0 v2.0 v3.0", {"Version": parse_version})
   >>> len(results)
   3
   >>> results[0].fixed[0]
   (1, 0)

Advanced Examples
-----------------

Parsing IP Addresses
~~~~~~~~~~~~~~~~~~~~

.. doctest::

   >>> @with_pattern(r'\d+\.\d+\.\d+\.\d+')
   ... def parse_ip(text):
   ...     return tuple(map(int, text.split('.')))
   >>> result = parse("IP: {:IP}", "IP: 192.168.1.1", {"IP": parse_ip})
   >>> result.fixed[0]
   (192, 168, 1, 1)

Parsing Enumerations
~~~~~~~~~~~~~~~~~~~~

.. doctest::

   >>> STATUS_MAP = {'active': True, 'inactive': False, 'pending': None}
   >>> @with_pattern(r'active|inactive|pending')
   ... def parse_status(text):
   ...     return STATUS_MAP.get(text.lower())
   >>> result = parse("Status: {:Status}", "Status: active", {"Status": parse_status})
   >>> result.fixed[0]
   True

Complex Parsing
~~~~~~~~~~~~~~~

You can combine multiple custom types in a single pattern:

.. doctest::

   >>> @with_pattern(r'\d+')
   ... def parse_id(text):
   ...     return int(text)
   >>> @with_pattern(r'[A-Z]+')
   ... def parse_category(text):
   ...     return text
   >>> result = parse("Item {:ID} in category {:Cat}", "Item 42 in category TOOLS", 
   ...                extra_types={"ID": parse_id, "Cat": parse_category})
   >>> result.fixed[0]
   42
   >>> result.fixed[1]
   'TOOLS'
   
   Note: Positional fields (without names) are stored in ``fixed``, not ``named``.

