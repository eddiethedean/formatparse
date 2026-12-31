Pattern Syntax
==============

formatparse uses Python's format() syntax for patterns. This guide explains the
various pattern elements and how to use them.

Field Syntax
------------

Basic Fields
~~~~~~~~~~~~

The simplest pattern is a named field:

.. doctest::

   >>> from formatparse import parse
   >>> result = parse("{name}", "Alice")
   >>> result.named['name']
   'Alice'

Use one pair of brackets per dictionary key. The root may also be
bracketed, so ``{a[b][c]:d}`` and ``{[a][b][c]:d}`` produce the same path.

.. doctest::

   >>> parse("{a[b][c]:d}", "42").named
   {'a': {'b': {'c': 42}}}

A required field cannot also be a dictionary parent. Both ``{a} {a[b]}``
and ``{a[b]} {a}`` raise ``ValueError`` at compile time. The same rule applies
at any depth, including ``{a[b]} {a[b][c]}``, even when the parent is a nested
pattern or uses a converter that returns a dictionary. Give each value its
own key to keep both captures.

.. doctest::

   >>> parse("{a[b]} {a[c]}", "first second").named["a"] == {"b": "first", "c": "second"}
   True

Each key must be nonempty and unquoted. Malformed paths such as ``{a[]}``,
``{a[b}`` and ``{a[b]c}`` raise ``ValueError`` when the pattern is compiled.
Quoted keys remain unsupported and raise ``NotImplementedError``.
A conversion ends the field name. For example, ``{a[b]!r:d}`` is valid,
but ``{a[b]!rc:d}`` raises ``ValueError`` instead of adding a key named ``c``.

Positional fields use empty braces:

.. doctest::

   >>> result = parse("{}, {}", "Hello, World")
   >>> result.fixed
   ('Hello', 'World')

.. _optional-named-fields:

Optional named fields
~~~~~~~~~~~~~~~~~~~~~

For whole-string matches with ``parse``, ``parse_batch`` or a compiled parser's
``parse`` method, add ``?`` immediately after a plain field name. An omitted or
empty optional field has no entry in ``named`` or ``spans``. Required fields keep
their empty captures.

.. doctest::

   >>> import formatparse
   >>> person = formatparse.compile("{name}, {city?}")
   >>> person.parse("Ada, London").named["city"]
   'London'
   >>> person.parse("Ada").named
   {'name': 'Ada'}
   >>> person.parse("Ada, ").named
   {'name': 'Ada'}

The complete layout wins whenever it matches. Otherwise, the parser tries
layouts with the most fields first. The first retained field follows the
literal prefix directly. Each later field keeps the separator immediately
before it in the original pattern. The literal suffix always stays.

Among equally long alternatives, prefer fewer blank required captures, then
earlier optional fields. For example, ``{title?}, {name}, {suffix?}`` assigns
``Ada`` to ``name`` in ``"Ada, "`` and to ``title`` in ``Ada, Lovelace``.

Each optional name must be unique and cannot also be required. Only plain
named strings use this syntax. Required neighbors may have types. In 0.8.9
``{city?}`` behaved like ``{city}``. Use ``{city}`` to keep that behavior.
Literal question marks, escaped braces and format specs such as ``{city:?}``
are unchanged.

Layout ranking uses the captured text before conversion, so a blank required
field has the same effect with immediate and deferred evaluation. The parser
checks alignment and precision on all fields before calling a converter.
A converter on a lower-ranked layout does not run when a better match succeeds.
Repeated built-in scalar fields are checked for equality before calling custom
converters. For example, two ``:d`` fields can agree even when one captures
``01`` and the other captures ``1``. Fields with a custom converter still
need that converter to determine equality.

With optional fields and repeated names, ``evaluate_result=False`` keeps the
input and defers conversion. Pass custom converters at compile or parse time
so the parser knows which comparisons depend on conversion. Calling
``match.evaluate_result()`` retries the layouts in the same order with the
original case sensitivity and compiled patterns. Passing ``extra_types`` to
``match.evaluate_result()`` changes how captured values are converted. Each
layout keeps its original capture boundaries, even if a replacement converter
declares a different regex. Converted values can still determine which layout
satisfies the repeated names. If none does, evaluation returns ``None``.
Converter exceptions still propagate.

.. doctest::

   >>> parser = formatparse.compile("{prefix?}:{x}|{x}", {"s": str.lower})
   >>> match = parser.parse("a:b|A:B", evaluate_result=False)
   >>> match.evaluate_result().named
   {'x': 'a:b'}

Empty optional fields are skipped before building the result, so parsing
``/123`` with ``{person?}/{person[id]:d}`` preserves ``person[id]``. A populated
field cannot share its key with a dictionary. For example, ``John/123``
raises ``ValueError`` because ``person`` would have to hold both ``John`` and
the dictionary. This rule applies in either field order.

Scans always use the complete layout. With an optional dictionary parent
such as ``{person?}/{person[id]:d}``, ``search``, ``findall``, ``findall_iter`` and
``count_matches`` raise ``ValueError`` even if the input omits the parent.
To scan for bare IDs such as ``123``, use ``{person[id]:d}``. To require a
leading slash as in ``/123``, use ``/{person[id]:d}``.

Optional layouts apply at the top level. A :doc:`nested or composed parser
<nesting_and_composition>` embeds the child's complete layout in the parent
regex. For example, ``{person:{name}, {city?}}`` matches ``"Ada, "`` but requires
the comma and space. To accept ``Ada`` as well, capture the entire person
as text and call ``person.parse`` on that text separately.

A mismatch returns ``None``. Conversion errors propagate. If deciding the
result would require more than 64 layouts for one input (including the full
layout), the parser raises ``formatparse.OptionalFieldLimitError``, a subclass
of ``RuntimeError``. Up to six optional fields fit within this budget even
when every layout must be tried. Shorter layouts are compiled on demand
and share a separate cache of 256 entries across all parsers. Evicting a
layout only means it must be compiled again when needed.

Type Specifiers
---------------

Type specifiers control how the matched text is converted. Common types include:

- ``:d`` - Integer (decimal)
- ``:f`` - Float
- ``:F`` - Decimal
- ``:s`` - String (default)
- ``:b`` - Boolean

Regex lookarounds after ``:d`` / ``:f`` (issue ``#9``)
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

For **integer** and **float** fields only, you may append one or more parenthesis
groups right after the type letter, using only non-capturing lookarounds:

- **Lookahead:** ``(?=…)``, ``(?!…)``
- **Lookbehind:** ``(?<=…)``, ``(?<!…)``

They are compiled **inside** the field’s named capture, so **spans and values**
refer only to the digits (or float text), not to the surrounding asserted text.
Order is preserved: lookbehind tokens are applied before the numeric fragment,
then lookahead tokens. Nested **capturing** parentheses inside a lookaround are
rejected at compile time. Assertions are **not** supported on strftime ``%…``
format types in this release.

For compatibility with the bundled regex engine, **positive** lookarounds whose
body is a simple literal (letters, digits, underscores, and ``\\`` escapes only)
may be lowered to equivalent non-capturing groups in the compiled pattern; spans
for the field are unchanged. Other lookaround bodies are kept as written (some
combinations with full-string anchors may not match until the engine supports them).

Examples (see also `parse#209 <https://github.com/r1chardj0n3s/parse/issues/209>`_):

.. code-block:: python

   from formatparse import parse

   parse("{v:d(?=px)}", "100px").named["v"]  # 100
   parse(r"{v:d(?<=\$)}", "$100").named["v"]  # 100

.. doctest::

   >>> from formatparse import parse
   >>> parse("{v:d(?=px)}", "100px").named["v"]
   100
   >>> parse("{v:d(?=px)}", "100px").spans["v"]
   (0, 3)
   >>> r = parse(r"{v:d(?<=\$)}", "$42")
   >>> r.named["v"]
   42
   >>> r.spans["v"]
   (1, 3)

.. doctest::

   >>> result = parse("{age:d}", "30")
   >>> result.named['age']
   30
   >>> type(result.named['age'])
   <class 'int'>
   
   >>> result = parse("{price:f}", "3.14")
   >>> result.named['price']
   3.14
   >>> type(result.named['price'])
   <class 'float'>
   
   >>> result = parse("{active:b}", "1")
   >>> result.named['active']
   1
   >>> result = parse("{active:b}", "0")
   >>> result.named['active']
   0

Brace-delimited text in the input (``:brace``)
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Use ``{name:brace}`` when the **source text** contains a literal ``{`` … ``}``
pair and you want the **inner** text as a string—including when it is empty
(``{}``). The inner match is **non-greedy**; if literal text in the pattern
follows the closing ``}``, the regex engine may match a **later** ``}`` so
the remainder of the string still matches (same rules as a normal regular
expression). Deeply nested ``{`` … ``}`` inside the payload is not supported
as a separate MVP (see `#15`).

.. doctest::

   >>> from formatparse import parse
   >>> line = "v:1 t:CON c:PUT i:cdcb {} [ Observe:0 ]"
   >>> pat = "v:1 t:CON c:PUT i:cdcb {payload:brace} [ Observe:0 ]"
   >>> r = parse(pat, line)
   >>> r.named["payload"]
   ''
   >>> line2 = "v:1 t:CON c:PUT i:cdcb {telemetry} [ Observe:0 ]"
   >>> pat2 = "v:1 t:CON c:PUT i:cdcb {payload:brace} [ Observe:0 ]"
   >>> parse(pat2, line2).named["payload"]
   'telemetry'

Pattern literals still use doubled braces ``{{`` and ``}}`` for a single
literal brace in the *pattern* string; ``:brace`` is only for matching
brace-wrapped **payload** in the **input**.

Nested format patterns in a field spec (``#12``)
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

When the text after ``:`` is itself a balanced brace pattern that looks like a
mini format field (for example ``{inner:d}``), formatparse compiles it as an
inner pattern, matches it as part of the outer field, then parses the captured
substring again. Nested values show up as :class:`ParseResult` instances under
the outer field name (``result.named["outer"].named["inner"]``). Nesting depth
when compiling is capped at 10; ``{{`` / ``}}`` in the **pattern** string still
denote literal braces in pattern text—inside the nested spec substring, a ``}``
that closes an inner field is **not** merged with the following ``}`` that
closes the outer field.

.. doctest::

   >>> from formatparse import parse
   >>> r = parse("{outer:{inner:d}}", "42")
   >>> r.named["outer"].named["inner"]
   42

When the outer name repeats, the inner positional and named values must
match after conversion. Their source spans may differ.

.. doctest::

   >>> pattern = "{a:{v:d}} / {a:{v:d}}"
   >>> parse(pattern, "042 / 42")["a"]["v"]
   42
   >>> parse(pattern, "42 / 43") is None
   True

Format Specifiers
-----------------

Alignment
~~~~~~~~~

You can specify alignment using ``<`` (left), ``>`` (right), or ``^`` (center):

.. doctest::

   >>> result = parse("{name:>10}", "     Alice")
   >>> result.named['name']
   'Alice'
   
   >>> result = parse("{name:<10}", "Alice     ")
   >>> result.named['name']
   'Alice     '
   
   >>> result = parse("{name:^10}", "  Alice   ")
   >>> result.named['name']
   'Alice'

Numeric signs
~~~~~~~~~~~~~

The ``+`` flag accepts a plus sign, a minus sign, or no sign. Searches
include the sign in the match.

.. doctest::

   >>> from formatparse import search
   >>> result = search("{amount:+d}", "Total -10")
   >>> result["amount"], result.span
   (-10, (6, 9))
   >>> parse("{amount:+d}", "10")["amount"]
   10

Width
~~~~~

Specify minimum width with a number:

.. doctest::

   >>> result = parse("{value:05d}", "00042")
   >>> result.named['value']
   42

Precision
~~~~~~~~~

For floats, specify precision with ``.N``:

.. doctest::

   >>> result = parse("{value:.2f}", "3.14")
   >>> result.named['value']
   3.14

Use uppercase ``F`` for exact decimal values. A positive formatting
precision such as ``.2F`` leaves all captured digits intact, including
trailing zeros. Both ``f`` and ``F`` also accept ``nan`` and ``inf``.

.. doctest::

   >>> parse("{amount:.2F}", "9007199254740993.1200")["amount"]
   Decimal('9007199254740993.1200')

Combining Width and Precision
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

You can combine alignment, width, and precision:

.. doctest::

   >>> result = parse("{value:>10.5s}", "     Hello")
   >>> result.named['value']
   'Hello'

For aligned string fields, width and precision count Unicode code points,
just like Python's ``len()``. Each fill character counts toward the width.

.. doctest::

   >>> pattern = "{name:界>4.4s}"
   >>> parse(pattern, pattern.format(name="é")).named["name"]
   'é'

Integer width and precision (``#82`` / ``parse#107``)
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Python’s ``str.format`` does not allow a ``.precision`` on integer ``d`` presentation types.
formatparse still accepts ``width.precision`` in patterns: **width** is treated as a **minimum**
number of significant digits and **precision** as a **maximum** (inclusive), matching the
`parse <https://github.com/r1chardj0n3s/parse>`_ library documentation. That yields bounded
digit runs so several adjacent integer fields do not consume the string greedily.

.. code-block:: python

   from formatparse import parse

   assert parse("#{:2.2x}{:2.2x}{:2.2x}", "#FFFFFF").fixed == (255, 255, 255)
   assert parse("{:2.2d}{:2.2d}{:2.2d}", "123456").fixed == (12, 34, 56)
   assert parse("{:2.2d}{:2.2d}{:2.2d}", "9999") is None

Positional vs Named Fields
--------------------------

Named fields extract values into the ``named`` dictionary:

.. doctest::

   >>> result = parse("{greeting}, {name}", "Hello, World")
   >>> result.named['greeting']
   'Hello'
   >>> result.named['name']
   'World'

Positional fields extract values into the ``fixed`` tuple:

.. doctest::

   >>> result = parse("{}, {}", "Hello, World")
   >>> result.fixed[0]
   'Hello'
   >>> result.fixed[1]
   'World'

You can mix named and positional fields:

.. doctest::

   >>> result = parse("{name}, {} years old", "Alice, 30 years old")
   >>> result.named['name']
   'Alice'
   >>> result.fixed[0]
   '30'

Escaping Braces
---------------

Escaping braces in formatparse patterns requires special handling. In most cases,
you can include literal braces in the text you're parsing without special escaping
in the pattern itself. For complex cases involving literal braces, consider using
custom patterns or regex-based matching.

Advanced Examples
-----------------

Complex Format Specifiers
~~~~~~~~~~~~~~~~~~~~~~~~~

.. doctest::

   >>> result = parse("{name:>10}: {value:05d}", "     Alice: 00042")
   >>> result.named['name']
   'Alice'
   >>> result.named['value']
   42

Zero-Padding
~~~~~~~~~~~~

Zero-padding is useful for numeric IDs:

.. doctest::

   >>> result = parse("ID:{id:05d}", "ID:00042")
   >>> result.named['id']
   42

Scientific Notation
~~~~~~~~~~~~~~~~~~~

Use ``:e`` for scientific notation:

.. doctest::

   >>> result = parse("{value:e}", "1.5e10")
   >>> result.named['value'] == 15000000000.0
   True

See also
--------

- :doc:`multiline_and_blocks` — ``:ml`` and ``:blk`` fields, line continuations in matched text.
- :doc:`nesting_and_composition` — nested ``{outer:{inner:d}}`` patterns and ``composed_type``.
- :doc:`post_parse_validation` — validators and :class:`~formatparse.ValidationPipeline`.
- :doc:`migration_from_parse` — differences from the original ``parse`` package and caching.
- :doc:`performance` — benchmarking notes.
