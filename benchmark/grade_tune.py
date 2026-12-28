"""Score finished tuning trials and compare their Markdown to the baseline."""

import json
import subprocess

from chandra_scaling import binary, out, source
from evaluate import grade_all


def score_pages(pages, refs):
    items = [(s, pages[s["page"] - 1]) for s in refs]
    for (_, page), grade in zip(items, grade_all(items), strict=True):
        page.update(grade)
    score = subprocess.check_output(
        [
            "bun",
            "-e",
            'import {scores,defaults} from "./web/src/lib/benchmark.ts"; console.log(JSON.stringify(scores(await Bun.stdin.json(),defaults)))',
        ],
        cwd=binary.parents[2],
        input=json.dumps(pages[: len(refs)]),
        text=True,
    )
    return score.strip()


def compare():
    refs = json.loads((source / "source.json").read_text())
    baseline = None
    for file in sorted(out.glob("tune-*.json")):
        r = json.loads(file.read_text())
        if not r["finished"]:
            print(file.stem, r["progress"][-1], r["failed"])
            continue
        pages = r["pages"]
        if [p["page"] for p in pages] != list(range(1, 161)):
            print(file.stem, "incomplete", len(pages))
            continue
        if file.stem == "tune-16-2048-matched":
            baseline = r
        score = score_pages(pages, refs)
        print(
            file.stem,
            "load",
            round(r["load"], 2),
            "first",
            r["progress"][1][0],
            "total",
            r["elapsed"],
            "ppm",
            round(9600 / r["elapsed"], 2),
            "failed",
            r["failed"],
            "retries",
            r["retries"],
            "truncated",
            sum(p["truncated"] for p in pages),
            score.strip(),
        )
        if baseline:
            assert r["id"] == baseline["id"]
            print(
                "Changed",
                [
                    a["page"]
                    for a, b in zip(baseline["pages"], pages, strict=True)
                    if a["md"] != b["md"]
                ],
            )
            print(
                "Non-whitespace",
                [
                    a["page"]
                    for a, b in zip(baseline["pages"], pages, strict=True)
                    if a["md"].split() != b["md"].split()
                ],
            )


if __name__ == "__main__":
    compare()
