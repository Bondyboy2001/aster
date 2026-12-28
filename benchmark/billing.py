"""Snapshot app-level charges before or after a trial. No secrets or unrelated apps are stored."""

import argparse
import json
import os
import subprocess
from datetime import UTC, datetime
from decimal import Decimal
from pathlib import Path

base = (
    Path(
        os.environ.get("ASTER_HOME", Path.home() / "Library/Application Support/aster")
    )
    / "benchmark/v2"
)


def report(day):
    span = (
        ["--for", "today"]
        if day == datetime.now(UTC).date().isoformat()
        else ["--start", day]
    )
    raw = subprocess.check_output(
        ["modal", "billing", "report", *span, "-r", "h", "--json"]
    )
    return [x for x in json.loads(raw) if x["description"].startswith("orchid-ocr")]


def totals(records, name):
    return sum(Decimal(x["cost"]) for x in records if x["description"] == name)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--before", action="store_true")
    parser.add_argument("--exclude", action="append", default=[])
    args = parser.parse_args()
    base.mkdir(exist_ok=True, parents=True)
    now = datetime.now(UTC)
    baseline = base / "before.json"
    if args.before:
        with baseline.open("x") as f:
            json.dump(report(now.date().isoformat()), f)
    else:
        file = base / "study.json"
        data = json.loads(file.read_text())
        before = json.loads(baseline.read_text())
        start = min(t["started"] for t in data["trials"])[:10]
        after = report(start)
        (base / "after.json").write_text(json.dumps(after))
        costs = {}
        for engine in {t["engine"] for t in data["trials"]} - set(args.exclude):
            app = "orchid-ocr" if engine == "lightOn" else "orchid-ocr-" + engine
            reads = sum(
                len(t["pages"]) for t in data["trials"] if t["engine"] == engine
            )
            delta = totals(after, app) - totals(before, app)
            if delta > 0:
                costs[engine] = float(delta * 1000 / reads)
        data["cost"] = costs
        data["costNote"] = (
            "Modal app charges since the pre-run snapshot through "
            + now.strftime("%d %b %Y, %H:%M UTC")
            + ", scaled to 1,000 attempted reads. Provisional, including billed startup and idle time. Delayed charges or shared traffic can affect totals."
        )
        if args.exclude:
            data["costNote"] += (
                " Excluded for overlapping use: " + ", ".join(args.exclude) + "."
            )
        tmp = file.with_suffix(".billing")
        tmp.write_text(json.dumps(data, separators=(",", ":")))
        tmp.replace(file)
        print(costs)
