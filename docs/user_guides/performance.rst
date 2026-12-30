Performance
===========

formatparse is designed to be **fast** on hot paths: pattern compilation is cached, type
conversion is optimized in Rust, and batch APIs reduce repeated work.

Benchmarks depend on pattern complexity, field types, and input size. For reproducible
numbers on your machine, use the scripts in the repository:

- ``scripts/benchmark.py`` — general comparisons.
- ``scripts/benchmark_optimizations.py`` and ``scripts/compare_benchmarks.py`` — optimization-focused runs.

Treat headline speedup figures in marketing material as **order-of-magnitude** guides, not
guarantees for every workload.

When profiling your own app:

- Prefer :func:`~formatparse.compile` (or :func:`~formatparse.parse` which shares the same
  cache) when the same pattern is used many times.
- Use :func:`~formatparse.parse_batch` to parse many strings with one pattern.
- Use :func:`~formatparse.findall_iter` when you want incremental matches without building a
  full list up front.

Literal prefixes and suffixes
-----------------------------

When many rows have the wrong prefix or suffix, include the fixed text
in the format you pass to :func:`~formatparse.compile`. For example,
``parser.parse`` can reject ``"other=ff"`` for ``"code={n:HexNumber}"``
before running the regex. The same check works at the end of a row.
The parser still validates the input and checks live converter metadata.

The check uses up to 32 ASCII bytes at each end and leaves optional
layouts, flexible whitespace and uncertain Unicode case folds to the matcher.

A single custom field with a repeated character class can also fail early,
with or without surrounding literals. For example, ``[0-9a-f]{2,4}``
rules out both ``"code=abcde"`` and ``"code=éé"`` for the format above.
Repetition bounds count characters. For example, ``\d{2,4}`` can match
``"١٢٣٤"`` and reject ``"١٢٣٤٥"`` early.

For a bounded class, the parser also computes the largest possible
UTF-8 byte length, including case folds. For example, ``[a-z]{1,64}``
can match 64 Kelvin signs (``K``), each three bytes wide. It can reject
65 of them from the byte length alone. If the byte count is inconclusive,
the parser checks the character count when needed.

The parser samples the first 32 and last six bytes of the field. If either
sample contains Unicode, it checks up to 32 leading and six trailing
characters. This lets it reject ``"α雪" * 32 + "!a"`` under ``\w+``
without scanning every valid character. Broad classes such as ``\w``
and ``\d`` use a bitmap of at most 8 KiB per compiled filter to check
characters in the Basic Multilingual Plane. The full regex confirms
possible matches, including fields with an unchecked middle.

CPython wheels use the Python 3.11 stable ABI, so PyO3 can borrow the
input's UTF-8 representation without creating a temporary bytes object
for every row. You can benchmark wrong prefixes and invalid values with
the original or replacement regex, or test both ends after deleting it.

.. code-block:: console

   $ python -m pytest tests/test_performance.py -k compiled_custom_converter --benchmark-only

Comparing revisions in CI
-------------------------

The benchmark workflow builds release wheels for both revisions on one
runner and runs the current benchmark suite against each installed wheel.
Pull requests use the base commit as the baseline. Pushes use the previous
branch tip. Manual runs and new branches use the current commit's first
parent.

The job summary lists increases in mean time above 10%. Timing changes
are advisory because runner load varies. A failed benchmark, missing data
or mismatched benchmark names fails the job. The ``benchmark-results``
artifact contains both JSON files and the commit IDs. To repeat the
comparison, extract the artifact at the repository root and run
``python scripts/compare_benchmarks.py``. This command exits with status
1 for regressions unless you pass ``--report-only``.

Small batches
-------------

Even with a warm cache, each call to :func:`~formatparse.parse_batch` looks up
the parser and allocates a result list. A mismatch can be cheap enough that
these fixed costs dominate. For one or a few rows that rarely match, a loop
over a precompiled parser can be faster. Larger batches spread the lookup
cost over more rows.

If the rows already form a list or tuple, pass it directly. The binding reads
all rows before running converters, and the result still contains one
entry per input, including ``None`` for each mismatch.

The crossover depends on the interpreter and the pattern. Benchmark your
usual batch sizes with both hits and misses. The repository includes an
all-miss benchmark for 1, 8, 64 and 1,024 rows:

.. code-block:: console

   $ python -m pytest tests/test_performance.py -k parse_batch_all_misses --benchmark-only

Measuring streaming and worker overhead
---------------------------------------

Use a release build and run the following command from the repository root
on macOS or Linux:

.. code-block:: console

   $ python -m scripts.benchmark_parse_batch

The script consumes a generator with 75% matches. It times the entire batch
including worker startup and result consumption, with a warm pattern cache.
Each configuration runs in a fresh process. Peak resident memory (RSS)
includes the interpreter, native allocations, worker threads and results.

In one run on macOS arm64 with CPython 3.13, four workers increased throughput
for long messages but slowed short batches. Streaming kept peak memory low
when the consumer discarded each result. Each entry below shows median rows
per second and peak RSS in MiB. Message lengths are in ASCII characters.

.. list-table::
   :header-rows: 1

   * - Rows
     - Length
     - List, 1 worker
     - List, 4 workers
     - Stream, 1 worker
     - Stream, 4 workers
   * - 8
     - 32
     - 1,289k / 26.3
     - 135k / 26.8
     - 1,085k / 26.1
     - 146k / 26.8
   * - 100,000
     - 32
     - 1,243k / 97.9
     - 999k / 99.3
     - 1,077k / 26.3
     - 940k / 26.7
   * - 10,000
     - 8,192
     - 26.5k / 267.1
     - 77.6k / 268.3
     - 27.3k / 26.4
     - 91.2k / 28.1

Only the initial regex match runs in parallel. For workloads dominated by
conversion or by waiting for records, start with the default single worker.
