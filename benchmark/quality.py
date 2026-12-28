"""Compare page-level detections with frozen misses after browser replay."""

import csv
import json
import sys
from collections import Counter
from pathlib import Path

baseline = Path(__file__).resolve().parents[1] / "docs/notes/2026-12-17-quality"
out = Path(sys.argv[1])
controlled, published = map(json.loads, (out / "review.jsonl").read_text().splitlines())
assert controlled["suite"] == "v2" and published["suite"] == "published"
assert not controlled["clean"], controlled["clean"]
detections = {(e, t, n): flags for e, t, n, flags in controlled["detected"]}
previous = list(
    csv.DictReader((baseline / "previous-misses.csv").read_text().splitlines())
)
assert len({(r["engine"], r["trial"], r["page"]) for r in previous}) == 816
recovered = Counter()
totals = Counter()
with (out / "recovered.csv").open("w", newline="") as file:
    writer = csv.DictWriter(file, fieldnames=[*previous[0], "warnings"])
    writer.writeheader()
    for row in previous:
        key = row["engine"], int(row["trial"]), int(row["page"])
        warnings = detections.get(key, [])
        writer.writerow({**row, "warnings": " | ".join(warnings)})
        totals[row["category"]] += 1
        recovered[row["category"]] += int(bool(warnings))

stats = controlled["stats"].values()
caught = sum(r["caught"] for r in stats)
labeled = sum(r["referenceFlags"] for r in stats)
result = {
    "cleanReferenceWarnings": len(controlled["clean"]),
    "caught": caught,
    "missed": labeled - caught,
    "falsePositives": len(detections) - caught,
    "trueNegatives": sum(r["reads"] for r in stats)
    - labeled
    - len(detections)
    + caught,
    "previousMisses": totals,
    "recovered": recovered,
    "publishedUnverifiedFlags": sum(r["flagged"] for r in published["stats"].values()),
}
(out / "quality.json").write_text(json.dumps(result, indent=2) + "\n")
assert recovered == totals and labeled == caught == len(detections) == 2861, result
