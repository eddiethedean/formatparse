# Testing formatparse

Follow the [contributor guide](../CONTRIBUTING.md) to build the extension and install the test dependencies. Run commands from the repository root with your virtual environment active and `PYTEST_DISABLE_PLUGIN_AUTOLOAD=1` set. Rebuild after Rust changes with `maturin develop --release --locked`.

## Choose a test file

Add the smallest case that demonstrates the behavior to the closest existing module. Use `tests/conftest.py` for fixtures shared across modules.

| Behavior | Test files under `tests/` |
| --- | --- |
| Parsing and compatibility with `parse` | `test_basic.py`, `test_parse.py`, `parse_compat/test_parse_numbers.py`, `parse_compat/test_value_parity.py` |
| Search, scanning and iteration | `test_search.py`, `test_findall.py`, `test_findall_iter.py`, `test_results.py` |
| Captures and source offsets | `test_capture_metadata.py`, `test_field_spans.py`, `test_path_spans.py`, `test_repeated_spans.py`, `test_unicode_spans.py` |
| Compilation, caching and multiple formats | `test_formatparser.py`, `test_compile_cache.py`, `test_compile_many.py`, `test_pattern.py` |
| Numbers, alignment and dates | `test_types.py`, `test_integer_*.py`, `test_alignment_precision.py`, `test_fill_character.py`, `test_datetime.py` |
| Nested, optional and multiline patterns | `test_nested_format.py`, `test_composition.py`, `test_optional_fields.py`, `test_multiline.py`, `test_indent_block.py` |
| Batch, streaming and match-only calls | `test_parse_batch.py`, `test_batch_stream.py`, `test_match_only.py` |
| Validation and round trips | `test_validation.py`, `test_validation_pipeline.py`, `test_builtin_validators.py`, `test_bidirectional.py` |
| Errors and conversion context | `test_errors.py`, `test_conversion_context.py` |
| Generated inputs and larger workloads | `test_property.py`, `test_fuzz.py`, `test_stress.py`, `test_memory.py`, `test_performance.py` |

## Write a regression test

For a scan bug, assert the result you expect from each API. Comparing two scanners only to each other can hide a shared failure. This example checks that a rejected candidate leaves a later overlapping match available, even after a multibyte character.

```python
import pytest
import formatparse as fp


@pytest.mark.parametrize("scan", [fp.findall, fp.findall_iter])
def test_scan_retries_after_unequal_fields(scan):
    text = "雪1,2,2"
    matches = list(scan("{n:d},{n:d}", text))
    assert len(matches) == 1
    result = matches[0]
    assert result["n"] == 2
    assert result.span == (3, 6)
    assert text[slice(*result.span)] == "2,2"
```

Choose additional cases that exercise the changed code.

- For offsets, check Python character indices with non-ASCII text before the capture. Distinguish `result.span` for the whole match from `result.spans` for individual fields.
- For conversion, check the value and its type. If the API supports deferred results, call `evaluate_result()` on the raw match and check when errors surface.
- For caching, reuse a compiled parser and try another caller with a different converter. Verify that each gets its own values.
- For a Rust grammar change, put a focused test next to the Rust implementation and cover the public behavior in Python.

## Run focused checks

```bash
python -m pytest -q tests/test_basic.py::test_named_fields
python -m pytest -q tests/test_unicode_spans.py -k search
python -m pytest -q tests/parse_compat/ -x
python -m pytest -q tests/test_property.py
```

Use `-x` to stop at the first failure and `--lf` to rerun failures. If Hypothesis finds a counterexample, keep the minimized input as a regression test when it illustrates a specific bug.

## Run broader checks

```bash
python -m pytest tests/ -m "not slow and not stress and not benchmark"
python -m pytest tests/ -m stress
python -m pytest tests/test_performance.py --benchmark-only
python -m pytest tests/
```

Mark expensive tests with `@pytest.mark.slow`, load tests with `@pytest.mark.stress` and benchmarks with `@pytest.mark.benchmark` so contributors can select them consistently. See the [contributor guide](../CONTRIBUTING.md) for coverage, Rust tests and CI.
