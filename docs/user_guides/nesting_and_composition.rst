Nesting and composition
=======================

Both nested patterns and ``composed_type`` embed the complete child layout.
If the child uses :ref:`optional named fields <optional-named-fields>`, the
parent still requires the separators around those fields. An empty optional
capture is omitted when evaluating the child. To allow shorter child layouts,
parse the captured text separately with the child parser.

Nested field patterns
---------------------

When the substring after ``:`` in a field is a **balanced** nested brace pattern (for
example ``{outer:{inner:d}}``), the inner pattern is compiled and matched as part of the
outer capture, then parsed again. Nested groups appear as :class:`~formatparse.ParseResult`
objects under ``ParseResult.named``. Maximum nesting depth when compiling is **10**.
Nested patterns inherit the outer call's ``case_sensitive`` setting at every
depth, including when you defer evaluation.

.. code-block:: python

   from formatparse import parse

   r = parse("{outer:{inner:d}}", "42")
   assert r.named["outer"].named["inner"] == 42

Brace-balanced scanning applies in the spec after ``:``. Literal braces in the **pattern**
string still use ``{{`` and ``}}`` for a single literal brace in pattern text.

.. _capture-paths:

Finding a capture in the original input
---------------------------------------

Use ``result.path_spans`` to look up a tuple path or iterate over all
captures. Each ``(start, end)`` pair uses Python character indices, so
``text[start:end]`` gives the captured text before conversion. A search
with ``pos`` still counts from the beginning of ``text``.

.. doctest::

   >>> from formatparse import parse
   >>> text = "👤 Ada|32"
   >>> nested = parse("👤 {person:{name}|{age:d}}", text)
   >>> bracketed = parse("👤 {person[name]}|{person[age]:d}", text)
   >>> path = ("person", "age")
   >>> nested.path_spans[path] == bracketed.path_spans[path] == (6, 8)
   True
   >>> start, end = nested.path_spans[path]
   >>> text[start:end]
   '32'
   >>> nested.named["person"].path_spans[("age",)]
   (4, 6)

Nested patterns and ``composed_type`` capture the parent too. In this
example ``nested.path_spans[("person",)]`` is ``(2, 8)``. The bracketed
pattern captures only the two fields inside ``person``. Its
``field_spans`` and ``spans`` use the original names such as ``"person[age]"``.
Child results keep their own offsets relative to the captured substring.

Brackets add string segments, including numeric keys like ``"0"``.
Dots stay literal, so ``{person.age}`` has the path ``("person.age",)``.
Positional fields use zero-based integers. Omitted fields have no entry.
An empty capture has equal start and end indices, including inside a child parser.
Repeated bracketed fields must agree after conversion. When comparing child
results, the parser checks their values and ignores their offsets. A conflict
rejects the match, so a deferred ``evaluate_result()`` returns ``None``.

If two captures have the same tuple path, the last one in the input
wins, even when the bracket spellings differ. A merged datetime spans all
its fragments. Its final fragment determines which capture comes last.

Names can repeat at different nesting levels. A nested or composed result
occupies its entire path. To store it alongside another value, use sibling
keys such as ``person[details]`` and ``person[name]``.

.. doctest::

   >>> result = parse("{id:d}|{person[details]:{id:d}}|{person[name]}", "12|345|Ada")
   >>> result.path_spans[("id",)]
   (0, 2)
   >>> result.path_spans[("person", "details", "id")]
   (3, 6)
   >>> result.path_spans[("person", "name")]
   (7, 10)

Each lookup of ``path_spans`` returns a fresh dictionary from saved
captures without rerunning the parser or converters. A custom converter
that returns an unrelated ``ParseResult`` contributes only the span of
the field itself. Use ``composed_type`` to expose a child parser's captures.

Deferred matches retain composed parsers, including those supplied for
built-in types such as ``d`` or given a narrower regex with ``with_pattern``.
You can also supply a different converter to
``evaluate_result``. A composed parser receives the original capture, so
child spans still refer to the input before ``:ml`` or ``:blk`` folds line
continuations.

Subclasses of ``ComposedType``
also expose child spans when they inherit its ``__call__`` method.
If they override that method, only the field's own span is recorded.

Composition with ``composed_type``
----------------------------------

Use :func:`~formatparse.composed_type` to wrap a compiled :class:`~formatparse.FormatParser`
and pass it in ``extra_types`` so one field is parsed by the child parser and returns a
nested :class:`~formatparse.ParseResult`. The child parser inherits the parent's
``case_sensitive`` setting and uses its own converters.

.. code-block:: python

   from formatparse import compile, composed_type

   ts = compile("{year:d}-{month:02d}-{day:02d}")
   log = compile(
       "{ts:Timestamp} [{level}] {msg}",
       extra_types={"Timestamp": composed_type(ts)},
   )
   r = log.parse("2024-01-15 [ERROR] oops")
   inner = r.named["ts"]
   assert inner.named["year"] == 2024

**Pickling:** a pickled :class:`~formatparse.FormatParser` stores only the pattern string.
After ``pickle.loads``, pass ``extra_types`` again when calling ``parse`` / ``search`` /
``findall`` if your pattern uses custom types—including any composed child parsers.

See also :doc:`patterns` (nested patterns section) and issues
`#7 <https://github.com/eddiethedean/formatparse/issues/7>`_,
`#12 <https://github.com/eddiethedean/formatparse/issues/12>`_.
