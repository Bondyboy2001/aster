"""Time one 500-page synthetic book from zero workers on the active deployment."""

import json
import os
import subprocess
import sys
import time
from contextlib import ExitStack

from chandra_four import client
from chandra_scaling import (
    app,
    billing,
    blake3,
    build,
    modal,
    now,
    out,
    pymupdf,
    save,
    source,
)
from grade_tune import score_pages


def run(label):
    name = "book-" + label
    assert not (out / (name + ".json")).exists()
    pdf = out / "book.pdf"
    if not pdf.exists():
        with pymupdf.open(build()) as src, pymupdf.open() as book:
            book.insert_pdf(src)
            for i in range(160, 500):
                n = i % 150
                book.insert_pdf(src, from_page=n, to_page=n)
                book[-1].insert_text((36, 32), f"Supplement {i + 1}")
            book.save(pdf)
    key = blake3(pdf.read_bytes()).hexdigest()[:16]
    assert (
        int(next(r for r in modal("app", "list") if r["description"] == app)["tasks"])
        == 0
    )
    save(name + "-before", billing())
    with ExitStack() as stack:
        api, log = client(stack, key, pdf=pdf, count=500)
        path = "docs/" + key
        result = {"id": key, "started": now(), "progress": []}
        start = time.monotonic()
        api(path + "/run", {"pages": list(range(1, 501))})
        last = -1
        while True:
            d = api("docs")[0]
            t = round(time.monotonic() - start, 3)
            done = d["done"]
            if done != last or not d["running"]:
                if done and "page1" not in result and api(path + "/pages/1"):
                    result["page1"] = round(time.monotonic() - start, 3)
                    print("Page 1", result["page1"], flush=True)
                trace = os.pread(log.fileno(), 10000000, 0)
                result["progress"].append([t, done])
                result.update(
                    retries=trace.count(b"benchmark retry"),
                    http408=trace.count(b"benchmark 408 "),
                    missing_input=trace.count(b"benchmark 408 missing_input=true"),
                    failed=d["failed"],
                )
                if done // 25 != last // 25 or not d["running"]:
                    print(now(), t, done, result["retries"], flush=True)
                last = done
                if not d["running"]:
                    result.update(ended=now(), pages=api(path + "/pages"))
                save(name, result)
            if not d["running"]:
                break
            if t > 1200:
                raise TimeoutError
            time.sleep(0.35)
    deadline = time.monotonic() + 210
    while time.monotonic() < deadline:
        try:
            status = next(r for r in modal("app", "list") if r["description"] == app)
            if not int(status["tasks"]):
                time.sleep(30)
                save(name + "-after", billing())
                return
        except subprocess.SubprocessError as e:
            print("Retrying metering", e, flush=True)
        time.sleep(8)
    raise TimeoutError("Meter unavailable after OCR. Results are saved.")


def compare(labels):
    refs = json.loads((source / "source.json").read_text())
    base = None
    for label in labels:
        name = "book-" + label
        r = json.loads((out / (name + ".json")).read_text())
        pages = r["pages"]
        assert [p["page"] for p in pages] == list(range(1, 501))
        if base is None:
            base = r
        assert r["id"] == base["id"]
        print(
            label,
            r["started"],
            r["ended"],
            r["retries"],
            "retries",
            r["failed"],
            "failed",
            sum(p["truncated"] for p in pages),
            "truncated",
        )
        print(
            [
                next(t for t, n in r["progress"] if n >= target)
                for target in [1, 50, 100, 250, 400, 500]
            ]
        )
        if "page1" in r:
            print("Page 1", r["page1"])
        if "http408" in r:
            print(r["http408"], "HTTP 408s,", r["missing_input"], "missing inputs")
        print(score_pages(pages, refs))
        print(
            "Non-whitespace differences",
            [
                a["page"]
                for a, b in zip(base["pages"], pages, strict=True)
                if a["md"].split() != b["md"].split()
            ],
        )
        if (out / (name + "-after.json")).exists():
            before, after = [
                sum(
                    float(i["cost"])
                    for i in json.loads(
                        (out / (name + "-" + suffix + ".json")).read_text()
                    )
                )
                for suffix in ["before", "after"]
            ]
            print(before, after, after - before)


if __name__ == "__main__":
    if sys.argv[1] == "compare":
        compare(sys.argv[2:])
    else:
        run(sys.argv[1])
