"""Replay two-pass routing locally. Print aggregate CSV without page content."""

import csv
import json
import re
import subprocess
import sys
from pathlib import Path
from statistics import mean

import pymupdf
from evaluate import FENCE, base, valid_code
from published import base as published
from published import fragments, summarize_pages, transitions


def signals(pages):
    formulas = {
        md: list(fragments(FENCE.sub("", md))) for md in {p["md"] for p in pages}
    }
    unique = sorted(
        {f for formulas_on_page in formulas.values() for f in formulas_on_page}
    )
    result = subprocess.run(
        ["node", str(Path(__file__).with_name("render.cjs")), "--validate"],
        input=json.dumps(unique),
        text=True,
        capture_output=True,
        check=True,
    )
    invalid = {
        f
        for f, r in zip(unique, json.loads(result.stdout), strict=True)
        if not r["valid"]
    }
    for p in pages:
        md = p["md"]
        fences = list(FENCE.finditer(md))
        code = bool(
            fences
            or re.search(r"(?m)^\s*(?:>>>|def |class |#include |fn |function )", md)
        )
        broken = (
            not md.strip()
            or p["truncated"]
            or len(re.findall(r"(?m)^[ \t]*(?:```|~~~)", md)) % 2 != 0
            or any(f in invalid for f in formulas[md])
            or any(valid_code(m[2].strip().lower(), m[3]) is False for m in fences)
        )
        p["checks"] = broken
        p["checks+code"] = broken or code


def code_pages(pdf):
    with pymupdf.open(pdf) as doc:
        return {
            page.number + 1
            for page in doc
            if sum(
                len(span["text"].strip())
                for block in page.get_text("dict", flags=0)["blocks"]
                for line in block["lines"]
                for span in line["spans"]
                if span["flags"] & pymupdf.TEXT_FONT_MONOSPACED
                or re.search(r"Mono|Courier|CMTT|SFTT", span["font"], re.IGNORECASE)
            )
            >= 40
        }


def replay(folder, size, routes=None):
    path = folder / "study.json"
    study = json.loads(path.read_text())
    controlled = folder == base
    if controlled:
        runs = {(t["engine"], t["trial"]): t for t in study["trials"]}
    else:
        runs = {
            (r["engine"], t["trial"]): t for r in study["rows"] for t in r["trials"]
        }
    engines = sorted({e for e, _ in runs})
    for t in runs.values():
        assert [p["page"] for p in t["pages"]] == list(range(1, size + 1))
    signals([p for t in runs.values() for p in t["pages"]])
    mono = code_pages(folder / "source.pdf") if routes is None else routes[folder.name]
    plans = {}
    for first in engines:
        for second in engines:
            for rule in (
                ["single"] if first == second else ["checks", "checks+code", "pdf-font"]
            ):
                for i in (1, 2, 3):
                    pages = runs[first, i]["pages"]
                    plans[first, second, rule, i] = (
                        sorted(mono)
                        if rule == "pdf-font"
                        else [p["page"] for p in pages if p.get(rule)]
                    )
    if controlled:
        result = subprocess.run(
            ["bun", str(Path(__file__).with_suffix(".ts")), str(path)],
            input=json.dumps([[a, b, i, ns] for (a, b, _, i), ns in plans.items()]),
            text=True,
            capture_output=True,
            check=True,
        )
        scores = dict(zip(plans, json.loads(result.stdout), strict=True))
    else:
        scores = {}
        for key, ns in plans.items():
            a, b, _, i = key
            pages = [
                runs[b if n in ns else a, i]["pages"][n - 1].copy()
                for n in range(1, size + 1)
            ]
            for n in range(1, size):
                if (n in ns) != (n + 1 in ns):
                    left = pages[n - 1]
                    left["join"], left["tree"], left["boundary"] = transitions(
                        study["samples"], n, left["md"], pages[n]["md"]
                    )
            t = runs[a, i]
            score = summarize_pages(
                {"trial": i, "elapsed": t["seconds"], "warmup": 0}, pages
            )["score"]
            if a == b:
                assert abs(t["score"] - score) < 1e-10
            scores[key] = score
    for a, b, rule, i in plans:
        if i != 1:
            continue
        keys = [(a, b, rule, j) for j in (1, 2, 3)]
        selected = sum(len(plans[k]) for k in keys)
        yield (
            folder.name,
            a,
            b,
            "reader-auto" if rule == "pdf-font" and routes is not None else rule,
            selected,
            3 * size,
            round(100 * mean(scores[k] for k in keys), 4),
            round(
                100 * mean(scores[k] - scores[a, a, "single", k[-1]] for k in keys), 4
            ),
        )


if __name__ == "__main__":
    out = csv.writer(sys.stdout, lineterminator="\n")
    out.writerow(
        [
            "study",
            "primary",
            "secondary",
            "rule",
            "rerouted",
            "attempts",
            "score",
            "delta",
        ]
    )
    routes = None
    if len(sys.argv) == 2:
        rows = [json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines()]
        routes = {r["suite"]: r["route"] for r in rows}
    for folder, size in [(base, 150), (published, 36)]:
        out.writerows(sorted(replay(folder, size, routes), key=lambda r: -r[6]))
