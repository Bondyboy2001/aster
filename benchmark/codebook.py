"""Score code-heavy pages of Build a Large Language Model (From Scratch)."""

import ast
import csv
import io
import json
import os
import re
import sys
import textwrap
from pathlib import Path
from statistics import mean

import pymupdf
from blake3 import blake3
from evaluate import FENCE
from published import clean, recall, words

base = (
    Path(
        os.environ.get("ASTER_HOME", Path.home() / "Library/Application Support/aster")
    )
    / "benchmark/code"
)
pdf = base / "source.pdf"
least = 8  # code lines a page needs to be included
weights = {"lines": 0.4, "plain": 0.2, "trees": 0.2, "prose": 0.2}


def tidy(line):
    """Keep the indentation. Ignore spaces around symbols and notes after the code."""
    line = clean(line).expandtabs(4).rstrip()
    body = re.sub(r"\s+#\s.*$", "", line.lstrip())
    body = re.sub(r" ?([^\w ]) ?", r"\1", re.sub(r"\s+", " ", body))
    return " " * (len(line) - len(line.lstrip())) + body


def reference(page):
    """Listings are 8pt Courier. Figure labels and margin notes use other fonts."""
    lines = []
    for block in page.get_text(
        "dict", flags=pymupdf.TEXTFLAGS_DICT & ~pymupdf.TEXT_PRESERVE_IMAGES
    )["blocks"]:
        for line in block.get("lines", []):
            spans = [s for s in line["spans"] if s["text"].strip()]
            x, y, _, _ = line["bbox"]
            if not spans or y < 45:
                continue
            code = all(
                s["font"] in ("CourierStd", "CourierStd-Bold", "Courier")
                and abs(s["size"] - 8) < 0.1
                for s in spans
            )
            body = any(
                s["font"].startswith(("NewBaskerville", "FranklinGothic"))
                for s in spans
            )
            if code or body:
                text = "".join(s["text"] for s in line["spans"])
                lines.append((round(y), x, code, text))
    lines.sort(key=lambda line: line[:2])
    margin = min((x for _, x, code, _ in lines if code), default=0)
    prose = []
    code = []
    active = False
    for _, x, mono, text in lines:
        if mono:
            if not active:
                code.append([])
            # Courier is 0.6 em wide.
            code[-1].append(" " * round((x - margin) / 4.8) + text.rstrip())
        else:
            prose.append(text)
        active = mono
    return "\n".join(prose), code


def statements(source):
    try:
        return [ast.dump(s) for s in ast.parse(textwrap.dedent(source)).body]
    except (SyntaxError, ValueError, RecursionError):
        return []


def program(lines):
    """The statements of a Python listing, or nothing for printed output."""
    source = "\n".join(lines)
    body = statements(source)
    code = any(not s.startswith("Expr(") for s in body) or re.search(
        r"(?m)^\s*(?:print|[a-z_]\w*\.\w+)\(", source
    )
    return body if code else []


def contains(body, part):
    return any(
        body[i : i + len(part)] == part for i in range(len(body) - len(part) + 1)
    )


def grade(sample, md):
    fences = [m[3] for m in FENCE.finditer(md)]
    code = [tidy(line) for group in sample["code"] for line in group]
    got = [tidy(line) for f in fences for line in f.splitlines() if line.strip()]
    # Leave out the fence markers so listings are compared line by line.
    plain = [tidy(line).strip() for line in md.splitlines() if line.strip()]
    listings = [p for p in map(program, sample["code"]) if p]
    bodies = [statements(clean(f)) for f in fences]
    return {
        "lines": recall(code, got),
        "plain": recall([line.strip() for line in code], plain),
        "trees": mean(any(contains(b, p) for b in bodies) for p in listings)
        if listings
        else None,
        "prose": recall(words(sample["text"]), words(md)),
    }


def average(pages):
    return {k: mean(p[k] for p in pages if p[k] is not None) for k in weights}


def prepare(book):
    if pdf.exists():
        raise SystemExit("Use a fresh code directory")
    base.mkdir(parents=True, exist_ok=True)
    samples = []
    with pymupdf.open(book) as src, pymupdf.open() as out:
        assert len(src) == 370 and "context_size = 4" in src[57].get_text(), (
            "Different edition"
        )
        for i, page in enumerate(src):
            prose, code = reference(page)
            if sum(map(len, code)) < least:
                continue
            out.insert_pdf(src, from_page=i, to_page=i)
            samples.append(
                {"page": len(out), "source": i + 1, "text": prose, "code": code}
            )
        out.save(pdf, garbage=3, deflate=True)
    (base / "source.json").write_text(json.dumps(samples))
    print(len(samples), "pages")


def main():
    samples = json.loads((base / "source.json").read_text())
    key = blake3(pdf.read_bytes()).hexdigest()[:16]
    rows = []
    for file in sorted(base.glob("*-[0-9].json")):
        trial = json.loads(file.read_text())
        if not trial["finished"] or trial["id"] != key:
            continue
        raw = {p["page"]: p for p in trial["pages"]}
        pages = [
            {"page": s["page"], "source": s["source"]}
            | grade(s, raw.get(s["page"], {}).get("md", ""))
            for s in samples
        ]
        result = average(pages)
        rows.append(
            {
                "engine": trial["engine"],
                "trial": trial["trial"],
                "score": sum(result[k] * w for k, w in weights.items()),
                **result,
                "missing": sum(
                    not raw.get(s["page"], {}).get("md", "").strip() for s in samples
                ),
                "truncated": sum(p["truncated"] for p in raw.values()),
                "ppm": 60 * len(raw) / (trial["elapsed"] - (trial["warmup"] or 0)),
                "pages": pages,
            }
        )
    rows.sort(key=lambda r: -r["score"])
    temp = base / "study.tmp"
    temp.write_text(json.dumps({"samples": samples, "rows": rows}))
    temp.replace(base / "study.json")
    table = [
        {
            k: round(100 * v, 2)
            if k in ("score", *weights)
            else round(v, 1)
            if k == "ppm"
            else v
            for k, v in r.items()
            if k != "pages"
        }
        for r in rows
    ]
    if table:
        out = io.StringIO()
        writer = csv.DictWriter(out, table[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(table)
        (base / "summary.csv").write_text(out.getvalue())
        print(out.getvalue(), end="")


if __name__ == "__main__":
    if sys.argv[1:2] == ["prepare"]:
        prepare(sys.argv[2])
    else:
        main()
