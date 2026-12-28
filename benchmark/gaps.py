"""Score reader policies in memory and check the shipped exporter in a disposable home."""

import json
import subprocess
import tempfile
import urllib.request
from pathlib import Path
from statistics import mean

from evaluate import base, grade_all
from published import base as published
from published import grade
from reader import server, upload


def controlled_score(path, plans):
    return json.loads(
        subprocess.check_output(
            ["bun", "benchmark/replay.ts", path], input=json.dumps(plans), text=True
        )
    )


def probe(row):
    controlled = row["suite"] == "v2"
    path = (base if controlled else published) / "study.json"
    study = json.loads(path.read_text())
    pages = [
        {"page": n, "md": t, "truncated": False, "ms": 0}
        for n, t in enumerate(row["text"], 1)
    ]
    samples = study["samples"]
    assert len(pages) == len(samples)
    plans = [
        ["surya", "chandra", i, [n for trial, n in row["accepted"] if trial == i]]
        for i in (1, 2, 3)
    ]
    for engine, attempts in row["chandraRetries"].items():
        plans.extend(
            ["chandra", engine, i, [n for trial, n, keep in attempts if trial == i and keep]]
            for i in (1, 2, 3)
        )
    runs = (
        {(t["engine"], t["trial"]): t["pages"] for t in study["trials"]}
        if controlled
        else {
            (r["engine"], t["trial"]): t["pages"]
            for r in study["rows"]
            for t in r["trials"]
        }
    )
    auto = [
        [runs[model, trial][idx] for idx, model in enumerate(row["models"])]
        for trial in (1, 2, 3)
    ]
    native = [
        dict(p, md=md) if md is not None else None
        for md, p in zip(row["native"], pages, strict=True)
    ]
    if controlled:
        for idx, candidate in enumerate(native):
            if candidate:
                candidate.update(grade_all([(samples[idx], candidate)])[0])
    optional = [[native[idx] or p for idx, p in enumerate(trial)] for trial in auto]
    if controlled:
        for page, result in zip(
            pages, grade_all(list(zip(samples, pages, strict=True))), strict=True
        ):
            page.update(result)
        with tempfile.TemporaryDirectory() as tmp:
            copy = Path(tmp) / "text.json"
            variants = [pages, *auto, *optional]
            copy.write_text(
                json.dumps(
                    {
                        "trials": [
                            {"engine": "text", "trial": i, "pages": trial}
                            for i, trial in enumerate(variants)
                        ]
                    }
                )
            )
            raw, *scores = controlled_score(
                copy, [["text", "text", i, []] for i in range(len(variants))]
            )
        rerouted = controlled_score(path, plans)
    else:

        def score(readings):
            return grade(
                {"pages": readings, "trial": 1, "elapsed": 0, "warmup": 0}, samples
            )["score"]

        raw = score(pages)
        scores = [score(t) for t in auto + optional]
        rerouted = [
            score(
                [runs[b if n + 1 in selected else a, i][n] for n in range(len(pages))]
            )
            for a, b, i, selected in plans
        ]
    return {
        "suite": row["suite"],
        "pages": len(pages),
        "nonempty": sum(bool(p["md"].strip()) for p in pages),
        "rawTextScore": round(100 * raw, 4),
        "autoScore": round(100 * mean(scores[:3]), 4),
        "optionalTextPages": sum(p is not None for p in native),
        "optionalTextAutoScore": round(100 * mean(scores[3:]), 4),
        "accepted": len(row["accepted"]),
        "secondPassReads": len(row["secondPass"]),
        "secondPassScore": round(100 * mean(rerouted[:3]), 4),
        "chandraFirst": {
            engine: {
                "attempted": len(attempts),
                "accepted": sum(keep for _, _, keep in attempts),
                "score": round(100 * mean(rerouted[i*3:i*3+3]), 4),
            }
            for i, (engine, attempts) in enumerate(row["chandraRetries"].items(), 1)
        },
    }


def export_probe():
    with tempfile.TemporaryDirectory() as tmp, server(Path(tmp)) as url:
        doc = upload(url, "Probe.pdf", Path("cloud/fixtures/maths-3p.pdf").read_bytes())

        def api(path, body=None, method="POST"):
            req = urllib.request.Request(
                url + "/api/docs/" + doc["id"] + path,
                None if body is None else json.dumps(body).encode(),
                {"Content-Type": "application/json"},
                method=method,
            )
            with urllib.request.urlopen(req, timeout=30) as resp:
                return json.loads(resp.read() or "null")

        for n in (1, 2, 3):
            api("/alternative", {"page": n, "engine": "chandra"})
            api("/choices", {"page": n, "engine": "chandra", "base": "lightOn"}, "PUT")
            api(
                f"/pages/{n}",
                {"md": f"Running header\n\nBody {n}\n\nRunning footer"},
                "PUT",
            )
        saved = api("/save", {"onlyDone": False, "pages": [1, 3], "mode": "new"})
        content = Path(saved["path"]).read_text()
        assert all(f"Body {n}" in content for n in (1, 2, 3))
        enhanced = api(
            "/save",
            {
                "onlyDone": False,
                "mode": "new",
                "pages": [1, 3],
                "cleanup": True,
                "sourceLinks": True,
            },
        )
        clean = Path(enhanced["path"]).read_text()
        assert all(f"Body {n}" in clean for n in (1, 2, 3))
        assert "Running" not in clean and clean.count("#page=") == 3
        return {
            "cleanedPageAnchors": clean.count("#page="),
            "cleanedHeadersAndFooters": clean.count("Running"),
            "pages": 3,
            "headers": content.count("Running header"),
            "footers": content.count("Running footer"),
            "pdfPageAnchors": content.count("#page="),
            "originalsInCache": len(api("/readings/1", method="GET")),
        }


if __name__ == "__main__":
    output = subprocess.check_output(
        ["node", "web/scripts/review.mjs", "--probe"], text=True
    )
    print(
        json.dumps(
            {
                "experiments": [
                    probe(json.loads(line)) for line in output.splitlines()
                ],
                "export": export_probe(),
            },
            indent=2,
        )
    )
