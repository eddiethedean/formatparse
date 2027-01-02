Bidirectional Patterns
======================

`BidirectionalPattern` enables round-trip parsing: parse a string, modify the extracted
values, and format them back while maintaining the original format constraints.

Basic Usage
-----------

Create a `BidirectionalPattern` and parse a string:

.. doctest::

   >>> from formatparse import BidirectionalPattern
   >>> formatter = BidirectionalPattern("{name:>10}: {value:05d}")
   >>> result = formatter.parse("      John: 00042")
   >>> result.named['name']
   'John'
   >>> result.named['value']
   42

Formatting Back
---------------

The `BidirectionalResult` object can format itself back using the original pattern:

.. doctest::

   >>> result.format()
   '      John: 00042'

With ``:F``, formatting preserves trailing fractional zeros. Integral decimals
get a decimal point so the same pattern can parse them again. Use ``:.0F``
to request an integer spelling.

Decimal fields accept padding before or after the value, or between the
sign and digits with ``=`` alignment. A valid decimal keeps all its digits
and its sign, even if one of them is also the fill character. Formatting an
``int``, ``float`` or ``Decimal`` raises ``ValueError`` if padding would change
the rounded value or sign when parsed again. For example, ``{:1>8F}`` would turn ``2.0`` into
``111112.0``. This check also applies with the alternate form flag (``#``) or
comma grouping. Use a space or another nonnumeric fill to avoid ambiguity.
Alphabetic fill follows the pattern's case sensitivity. For ``{:08F}``,
infinity and NaN use spaces so their spellings remain parseable.

.. doctest::

   >>> amount = BidirectionalPattern("{:=8F}")
   >>> amount.parse("-1.2").format()
   '-    1.2'
   >>> amount.parse("-    1.2").fixed[0]
   Decimal('-1.2')
   >>> BidirectionalPattern("{:->8F}").parse("-12345678.9").fixed[0]
   Decimal('-12345678.9')

Date and time fields such as ``:ti`` are written in the format they parse, with
a 24-hour clock. ``format()`` raises ``ValueError`` if that format has no place
for part of the value, and ``validate()`` reports it. For example, ``:te`` needs
a UTC offset, and only ``:ti`` has fractional seconds. ``:ts`` has no year, so the
year is left out.

.. doctest::

   >>> BidirectionalPattern("{:tg}").parse("15/1/2024 10:30 PM +1:00").format()
   '15/01/2024 22:30:00 +0100'

Modifying Values
----------------

You can modify the extracted values and format them back:

.. doctest::

   >>> result.named['value'] = 100
   >>> result.format()
   '      John: 00100'
   
   >>> result.named['name'] = "Alice"
   >>> result.format()
   '     Alice: 00100'

Validation
----------

Validate values against the pattern's constraints:

.. doctest::

   >>> result.named['value'] = 42
   >>> is_valid, errors = result.validate()
   >>> is_valid
   True
   >>> errors
   []
   
   >>> result.named['value'] = "not a number"
   >>> is_valid, errors = result.validate()
   >>> is_valid
   False
   >>> len(errors) > 0
   True

Using format() Method Directly
-------------------------------

You can also use the pattern's `format()` method directly:

.. doctest::

   >>> formatted = formatter.format({"name": "Alice", "value": 42})
   >>> formatted.startswith("     Alice")
   True
   >>> "00042" in formatted
   True

For positional fields, pass a tuple or a list to both methods. To format
a list as a single value, wrap it in a one-element tuple.

.. doctest::

   >>> pair = BidirectionalPattern("{}: {:05d}")
   >>> pair.format(["Alice", 42])
   'Alice: 00042'
   >>> pair.validate(["Alice", 42])
   (True, [])

Numbered fields
~~~~~~~~~~~~~~~

Parsing stores positional values in ``fixed`` from left to right. Each
occurrence has its own value, even when a number repeats. You can edit
those values without filling gaps in the numbering. When you pass a tuple
or list directly to ``format()`` or ``validate()``, the numbers instead
select indices in that sequence.

.. doctest::

   >>> numbered = BidirectionalPattern("{2:d}/{0:d}/{2:d}")
   >>> parsed = numbered.parse("11/22/33")
   >>> parsed.fixed
   [11, 22, 33]
   >>> parsed.fixed[0] = 44
   >>> parsed.format()
   '44/22/33'
   >>> numbered.format([11, 22, 33])
   '33/11/33'

Real-World Use Cases
--------------------

Configuration File Updates
~~~~~~~~~~~~~~~~~~~~~~~~~~

Parse configuration files, modify values, and write them back:

.. testcode::

   formatter = BidirectionalPattern("PORT={port:05d}")
   result = formatter.parse("PORT=00080")
   result.named['port'] = 8080
   new_config = result.format()
   print(new_config)

.. testoutput::

   PORT=08080

Data Transformation Pipelines
~~~~~~~~~~~~~~~~~~~~~~~~~~~~~~

Transform data while maintaining format constraints:

.. doctest::

   >>> formatter = BidirectionalPattern("ID:{id:05d} Name:{name:>10}")
   >>> result = formatter.parse("ID:00042 Name:      John")
   >>> result.named['id']
   42
   >>> result.named['id'] = 100
   >>> result.named['name'] = "Alice"
   >>> formatted = result.format()
   >>> formatted.startswith("ID:00100 Name:")
   True
   >>> formatted.endswith("Alice")
   True

Form Validation
~~~~~~~~~~~~~~~

Validate user input against expected formats:

.. testcode::

   formatter = BidirectionalPattern("{username:>10}: {score:05d}")
   user_input = "     alice: 00100"
   result = formatter.parse(user_input)
   
   if result:
       is_valid, errors = result.validate()
       if is_valid:
           print(f"Valid input: {result.format()}")
       else:
           print(f"Validation errors: {errors}")
   else:
       print("Input does not match pattern")

.. testoutput::

   Valid input:      alice: 00100

