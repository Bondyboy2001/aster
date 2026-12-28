"""Summarize the original reader protocol and the new local workflows."""

import csv
import json
import statistics
import sys
from pathlib import Path

out = Path(sys.argv[1])
notes = Path(__file__).resolve().parents[1] / "docs/notes"


def rows(path):
    return [json.loads(line) for line in path.read_text().splitlines()]


def values(runs, size, metric):
    for row in runs:
        if row["n"] != size:
            continue
        if metric == "jump":
            yield from row["jumps"][:3]
        elif metric == "next":
            yield from row["jumps"][3:]
        else:
            yield row[metric]


base = rows(notes / "2026-12-16-reader.jsonl")
first = rows(out / "original-protocol.jsonl")
repeat = rows(out / "original-repeat.jsonl")
extra = rows(out / "reader.jsonl")
assert len(base) == len(first) == len(repeat) == len(extra) == 9
assert (out / "original-rules.csv").read_bytes() == (
    notes / "2026-12-16-replay.csv"
).read_bytes()
assert (out / "joins.csv").read_bytes() == (notes / "2026-12-17-joins.csv").read_bytes()
with (out / "comparison.csv").open("w", newline="") as file:
    writer = csv.writer(file)
    writer.writerow(
        [
            "pages",
            "metric",
            "baseline",
            "current",
            "delta",
            "percent",
            "first_three",
            "repeat_three",
            "extended_protocol",
            "baseline_min",
            "baseline_max",
            "current_min",
            "current_max",
        ]
    )
    for size in (100, 500, 1000):
        for metric in ["open", "jump", "next", "chapter", "book", "bytes", "memory"]:
            samples = [
                list(values(batch, size, metric))
                for batch in (base, first + repeat, first, repeat, extra)
            ]
            old, new, a, b, extended = map(statistics.median, samples)
            writer.writerow(
                [
                    size,
                    metric,
                    old,
                    new,
                    new - old,
                    round(100 * (new / old - 1), 2),
                    a,
                    b,
                    extended,
                    min(samples[0]),
                    max(samples[0]),
                    min(samples[1]),
                    max(samples[1]),
                ]
            )

with (out / "workflows.csv").open("w", newline="") as file:
    writer = csv.writer(file)
    writer.writerow(
        ["suite", "metric", "introduction_ms", "current_ms", "minimum", "maximum"]
    )
    for suite, original in (
        ("tools", "tools"),
        ("library", "p2-library"),
        ("remaining", None),
    ):
        current = rows(out / f"{suite}.jsonl")
        previous = rows(notes / f"2026-12-17-{original}.jsonl") if original else []
        assert len(current) == 3
        for key in current[0]:
            if suite == "library" and not key.endswith("Ms"):
                continue
            data = [r[key] for r in current]
            old = statistics.median(r[key] for r in previous) if previous and key in previous[0] else ""
            writer.writerow(
                [suite, key, old, statistics.median(data), min(data), max(data)]
            )
