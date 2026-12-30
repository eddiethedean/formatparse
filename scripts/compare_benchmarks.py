#!/usr/bin/env python3
"""Compare pytest-benchmark means for the same suite on two revisions."""

import argparse
import json
import math
from pathlib import Path


def load_means(path: Path) -> dict[str, float]:
    with path.open(encoding="utf-8") as stream:
        benchmarks = json.load(stream)["benchmarks"]
    if not benchmarks:
        raise ValueError(f"{path} contains no benchmarks")
    means = {}
    for benchmark in benchmarks:
        name = benchmark["name"]
        mean = benchmark["stats"]["mean"]
        if name in means:
            raise ValueError(f"Duplicate benchmark {name} in {path}")
        if not math.isfinite(mean) or mean <= 0:
            raise ValueError(f"Invalid mean for {name} in {path}")
        means[name] = mean
    return means


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--report-only",
        action="store_true",
        help="Report slowdowns without failing on timing differences",
    )
    args = parser.parse_args()
    try:
        baseline = load_means(Path("baseline_benchmarks.json"))
        current = load_means(Path("benchmark_results.json"))
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.error(str(error))
    different = baseline.keys() ^ current.keys()
    if different:
        parser.error(f"Benchmark sets differ for {sorted(different)}")

    regressions = []
    for name, mean in current.items():
        previous = baseline[name]
        if mean > previous * 1.1:
            regressions.append(((mean / previous - 1) * 100, name))

    print(
        f"\nCompared {len(current)} benchmarks. {len(regressions)} slowed by more than 10%."
    )
    for change, name in sorted(regressions, reverse=True):
        print(
            f"- `{name}` +{change:.1f}% ({baseline[name] * 1e9:.1f} to {current[name] * 1e9:.1f} ns)"
        )
    return int(bool(regressions) and not args.report_only)


if __name__ == "__main__":
    raise SystemExit(main())
