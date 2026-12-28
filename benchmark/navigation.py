"""Summarize built-reader JSONL runs without combining distinct timing methods."""

import json
import math
import statistics
import sys
from pathlib import Path


def summarize(path):
    books = [json.loads(line) for line in Path(path).read_text().splitlines()]
    print(path)
    print("pages  jumps  DOM_p50  DOM_p95  sequential_p50  locator_p50  original_three_p50")
    for n in [*sorted({book["n"] for book in books}), None]:
        rows = [book for book in books if n is None or book["n"] == n]
        jumps, sequential, locator, original = [], [], [], []
        for row in rows:
            elapsed = row["jumps"] + row["extraJumps"]
            original.extend(elapsed[:3])
            previous = 1
            for sample, ms in zip(row["navigation"], elapsed, strict=True):
                if abs(sample["target"] - previous) == 1:
                    sequential.append(sample["domMs"])
                else:
                    jumps.append(sample["domMs"])
                    locator.append(ms)
                previous = sample["target"]
        p95 = sorted(jumps)[math.ceil(0.95 * len(jumps)) - 1]
        print(
            f"{n or 'all':>5} {len(jumps):>6} {statistics.median(jumps):>8.2f}"
            f" {p95:>8.2f} {statistics.median(sequential):>15.2f}"
            f" {statistics.median(locator):>12.2f} {statistics.median(original):>19.2f}"
        )


if __name__ == "__main__":
    for filename in sys.argv[1:]:
        summarize(filename)
