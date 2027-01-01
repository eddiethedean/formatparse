"""Exercise the benchmark comparator as CI invokes it."""

import json
import subprocess
import sys
from pathlib import Path

import pytest

SCRIPT = Path(__file__).resolve().parents[1] / "scripts" / "compare_benchmarks.py"


def _write_results(path, *entries):
    benchmarks = [{"name": name, "stats": {"mean": mean}} for name, mean in entries]
    path.write_text(json.dumps({"benchmarks": benchmarks}), encoding="utf-8")


def _compare(directory, *args):
    return subprocess.run(
        [sys.executable, str(SCRIPT), *args],
        cwd=directory,
        check=False,
        capture_output=True,
        text=True,
    )


def test_reports_regression_and_respects_threshold(tmp_path):
    _write_results(tmp_path / "baseline_benchmarks.json", ("same", 10), ("slow", 10))
    _write_results(tmp_path / "benchmark_results.json", ("slow", 12), ("same", 11))
    result = _compare(tmp_path)
    assert result.returncode == 1
    assert "Compared 2 benchmarks" in result.stdout
    assert "`slow` +20.0%" in result.stdout
    assert "`same`" not in result.stdout
    report = _compare(tmp_path, "--report-only")
    assert report.returncode == 0
    assert report.stdout == result.stdout


def test_missing_baseline_is_never_created_from_current_results(tmp_path):
    _write_results(tmp_path / "benchmark_results.json", ("hit", 1))
    result = _compare(tmp_path, "--report-only")
    assert result.returncode != 0
    assert "baseline_benchmarks.json" in result.stderr
    assert not (tmp_path / "baseline_benchmarks.json").exists()


@pytest.mark.parametrize(
    "entries",
    [(), (("other", 1),), (("hit", 0),), (("hit", 1), ("hit", 2))],
)
def test_invalid_comparisons_fail_even_in_report_only_mode(tmp_path, entries):
    _write_results(tmp_path / "baseline_benchmarks.json", ("hit", 1))
    _write_results(tmp_path / "benchmark_results.json", *entries)
    assert _compare(tmp_path, "--report-only").returncode != 0
