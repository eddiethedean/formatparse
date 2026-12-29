"""Run with python -m scripts.benchmark_parse_batch on a Unix release build.

Each case gets a fresh process so the peak RSS includes Python, Rust, worker
threads and the output without inheriting an earlier case's high-water mark.
"""

import resource
import subprocess
import sys
from statistics import median
from time import perf_counter

import formatparse as fp


def measure(size, width, stream, workers):
    pattern = "ID {id:d} | {message} | END"
    message = "x" * width
    fp.compile(pattern)

    def records():
        for i in range(size):
            yield f"ID {i} | {message} | END" if i % 4 else "miss"

    def run():
        batch = fp.parse_batch(pattern, records(), stream=stream, workers=workers)
        hits = sum(item is not None for item in batch)
        assert hits == size - (size + 3) // 4

    # Include worker setup and teardown for every batch, even the small ones.
    samples = []
    for _ in range(51 if size < 100 else 5):
        start = perf_counter()
        run()
        samples.append(perf_counter() - start)
    peak = resource.getrusage(resource.RUSAGE_SELF).ru_maxrss
    mib = peak / (1024**2 if sys.platform == "darwin" else 1024)
    mode = "stream" if stream else "list"
    print(
        f"{size:>7} {width:>7} {mode:>7} {workers:>7} "
        f"{size / median(samples):>12,.0f} {mib:>12.1f}",
        flush=True,
    )


if __name__ == "__main__":
    if len(sys.argv) > 1:
        measure(*map(int, sys.argv[1:]))
    else:
        print("   rows   chars    mode workers       rows/s     peak MiB", flush=True)
        for n, width in ((8, 32), (100_000, 32), (10_000, 8192)):
            for stream in (0, 1):
                for workers in (1, 4):
                    subprocess.run(
                        [
                            sys.executable,
                            "-m",
                            "scripts.benchmark_parse_batch",
                            str(n),
                            str(width),
                            str(stream),
                            str(workers),
                        ],
                        check=True,
                    )
