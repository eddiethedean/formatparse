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
