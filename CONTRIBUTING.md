# Contributing to formatparse

For a first change, pick a small example from the [issue tracker](https://github.com/eddiethedean/formatparse/issues) and reproduce it on `main`. Check the latest comments and linked pull requests. An older report may describe behavior that has already changed.

## Report a problem or propose a feature

Search the tracker first. If you can set the GitHub issue type, choose **Bug** for incorrect behavior, **Feature** for a new capability, or **Task** for a specific maintenance job.

- **Bug reports** should include a runnable example, expected and actual output, Python and formatparse versions, and the operating system. For a checkout, include `git rev-parse HEAD`.
- **Feature proposals** should show the input, proposed call and expected result. Mention existing behavior that callers depend on.
- **Performance reports** should identify the baseline, build mode and workload. Include how you timed it and how you checked that both versions produced equivalent results.

Report suspected vulnerabilities privately using the [security policy](https://github.com/eddiethedean/formatparse/blob/main/SECURITY.md).

## Build a working checkout

Install Git, Python 3.11 or newer and [rustup](https://rustup.rs/). CPython 3.13 is a good starting point for both development and documentation. The repository selects Rust 1.101.0 with rustfmt and Clippy through `rust-toolchain.toml`. Both Rust libraries support Rust 1.83 and later.

Fork the repository on GitHub. Replace `YOUR-USERNAME` with your account and choose a branch name that describes your change.

```bash
git clone https://github.com/YOUR-USERNAME/formatparse.git
cd formatparse
git remote add upstream https://github.com/eddiethedean/formatparse.git
git fetch upstream main
git switch --no-track -c fix/short-description upstream/main
```

Run the remaining commands from the repository root. Use the Python version installed on your machine when creating the environment.

**macOS or Linux**

```bash
python3.13 -m venv .venv
source .venv/bin/activate
export PYTEST_DISABLE_PLUGIN_AUTOLOAD=1
```

**Windows PowerShell**

```powershell
py -3.13 -m venv .venv
.\.venv\Scripts\Activate.ps1
$env:PYTEST_DISABLE_PLUGIN_AUTOLOAD = "1"
```

**All platforms**

```bash
python --version
rustc --version
python -m pip install "maturin>=1.13.3,<2.0" pytest
maturin develop --release --locked --extras test
python -c "import formatparse, _formatparse; print(formatparse.__version__, _formatparse.__file__)"
python -m pytest -q tests/test_basic.py
```

Maturin reads `pyproject.toml`, installs the test dependencies and builds the native `_formatparse` extension. The import check should print the package version and a path inside the active environment. Pytest loads the plugins listed in `pyproject.toml` even with automatic plugin discovery disabled.

In a new terminal, repeat the activation and environment variable steps. **After changing Rust code**, rebuild with `maturin develop --release --locked` before running Python tests. Edits to `formatparse/` are picked up by `python -m pytest` from the repository root.

## Find the right layer

| Change | Start here | First check |
| --- | --- | --- |
| Format syntax, regex generation or limits | `formatparse-core/src/parser/` and `formatparse-core/src/types/` | `cargo test --locked -p formatparse-core` |
| Matching, scans, conversions or spans | `parser/`, `types/` and `datetime/` under `formatparse-pyo3/src/` | Rebuild and run the affected Python tests |
| Public Python calls and exports | `formatparse/api.py` and `formatparse/__init__.py` | Check signatures, return types and examples |
| Validation or round trips | `formatparse/validation.py` and `formatparse/bidirectional.py` | Run validation or bidirectional tests |
| Guides and API reference | `docs/user_guides/` and `docs/api/` | Build HTML and run doctests |

If you change the native interface, update `_formatparse.pyi` alongside the bindings. The [architecture guide](https://formatparse.readthedocs.io/en/latest/architecture.html) explains the path from a Python call to a Rust match.

## Test a change

Start with a regression test that fails on the original code. For a parser fix, check the value and its type, then check the source span when offsets matter. The [test guide](https://github.com/eddiethedean/formatparse/blob/main/tests/README.md) maps behaviors to files and shows how to compare matching paths.

```bash
python -m pytest -q tests/test_basic.py::test_named_fields
python -m pytest -q tests/test_search.py tests/test_findall_iter.py
python -m pytest tests/ -m "not slow and not stress and not benchmark"
```

On macOS and Linux, `make test-fast` runs the filtered suite and `make test` runs all Python tests. Both prefer `.venv/bin/python`. With another environment, use `python -m pytest` directly or pass `PYTHON=python` to Make.

For the full suite and a coverage report, run the following command. The Ubuntu CPython 3.11 job enforces the Python coverage threshold in `pyproject.toml`, currently 86%.

```bash
python -m pytest tests/ --cov=formatparse --cov-report=term-missing
```

### Rust and PyO3

The core tests can run without a Python environment. For the workspace and interpreter tests, activate the environment first. Set `PYO3_PYTHON` to the active interpreter if PyO3 finds a different installation.

```bash
cargo test --locked -p formatparse-core
cargo test --locked --workspace
cargo test --locked -p formatparse-pyo3 --features python-tests
```

On macOS or Linux, use `export PYO3_PYTHON="$(command -v python)"`. In PowerShell, use `$env:PYO3_PYTHON = (Get-Command python).Source`. The `python-tests` feature links against Python. Use the default Cargo features for workspace tests and let Maturin select `extension-module` for Python builds.

### Performance

Build in release mode. Start with one workload, then run the benchmark file when a change affects several paths.

```bash
python -m pytest tests/test_performance.py --benchmark-only -k test_parse_simple_named_fields
python -m pytest tests/test_performance.py --benchmark-only
```

Keep input generation and correctness checks outside the timed call. For a compiled parser, measure compilation separately from repeated calls. Include matching and failing inputs.

The [benchmark workflow](https://github.com/eddiethedean/formatparse/blob/main/.github/workflows/benchmarks.yml) compares the same tests against release wheels built from the baseline and current revisions. Timing differences are advisory. Missing or invalid benchmark data can fail the job.

### Optional mutation testing

The [mutation workflow](https://github.com/eddiethedean/formatparse/blob/main/.github/workflows/mutation.yml) checks whether the tests catch small changes to the Python package. It runs weekly, on selected pushes and on request. To investigate locally in a POSIX shell, install the extra tool in your active environment.

```bash
python -m pip install "mutmut>=2.0"
export MUTMUT_CONFIG=mutmut_config.py
mutmut run
mutmut results
```

## Build the documentation

With the extension installed, run the following from the repository root. Open `docs/_build/html/index.html` to preview the site.

```bash
python -m pip install -r docs/requirements.txt
python -m sphinx -W -b html docs docs/_build/html
python -m sphinx -b doctest docs docs/_build/doctest
python -m sphinx -b linkcheck docs docs/_build/linkcheck
```

The documentation job runs the HTML build with warnings treated as errors and checks links. Run doctests locally when editing examples. Write executable examples with `.. doctest::` or paired `.. testcode::` and `.. testoutput::` blocks in reStructuredText. Edit this guide in `CONTRIBUTING.md`. The Sphinx site includes the same file.

## Send a pull request

- Keep the diff focused. Review `git diff` and `git diff --check` before committing.
- Run the tests for the layers you changed. For Rust, check `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets`. For Python, install Ruff with `python -m pip install ruff` and run `ruff check` and `ruff format --check` on the files you touched.
- Update public docstrings, examples and the **Unreleased** section of `CHANGELOG.md` for user-visible changes.
- Push your branch with `git push -u origin HEAD` and open a pull request against `main`. Include the original example, what changed, the checks you ran and any remaining limitations. Use `Closes #123` only when the entire issue is resolved. For partial work, use `Refs #123` and list the remaining cases.

The [CI workflow](https://github.com/eddiethedean/formatparse/blob/main/.github/workflows/ci.yml) tests installed wheels on Ubuntu and Windows, including Windows ARM and PyPy 3.11 on Ubuntu. The macOS matrix runs on request. Ubuntu CPython 3.11 also runs the full Rust workspace and interpreter tests. For dependency changes, check the minimum compiler with `cargo +1.83.0 build --workspace --lib --locked --features abi3`.

Maintainers can find release steps in [RELEASING.md](https://github.com/eddiethedean/formatparse/blob/main/RELEASING.md).
