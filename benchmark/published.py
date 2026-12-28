"""Score the complete AEVB paper and Think Python 2e chapters 17–18."""

import ast
import json
import os
import re
import subprocess
import sys
import tarfile
import unicodedata
from pathlib import Path
from statistics import mean

import pymupdf
from blake3 import blake3
from evaluate import DISPLAY, FENCE, INLINE
from rapidfuzz.distance import LCSseq
from rapidfuzz.fuzz import partial_ratio_alignment

base = (
    Path(
        os.environ.get("ASTER_HOME", Path.home() / "Library/Application Support/aster")
    )
    / "benchmark/published"
)
pdf = base / "source.pdf"
splits = (21, 28, 33)


def prepare():
    if pdf.exists():
        raise SystemExit("Use a fresh published directory")
    with (
        pymupdf.open() as out,
        pymupdf.open(base / "paper.pdf") as paper,
        pymupdf.open(base / "book.pdf") as book,
    ):
        assert (
            len(paper) == 14
            and "Classes and methods" in book[182].get_text()
            and "PokerHand" in book[203].get_text()
        )
        out.insert_pdf(paper)
        out.insert_pdf(book, from_page=182, to_page=203)
        out.save(pdf)
    (base / "source.json").write_text(json.dumps([{"page": i} for i in range(1, 37)]))


def equations():
    with tarfile.open(base / "paper.src") as archive:

        def read(name):
            return archive.extractfile(name + ".tex").read().decode()

        src = read("iclr14_sva") + read("iclr14_sva_appendix")
        macros = dict(
            re.findall(
                r"^\\newcommand\{(\\\w+)\}\{(.*)\}\s*$",
                read("shared/commands"),
                re.MULTILINE,
            )
        )
    blocks = re.findall(r"\\begin{align\*?}(.*?)\\end{align", src, re.DOTALL)
    pages = (
        [3] * 6 + [4] * 2 + [5] * 2 + [10] + [11] * 4 + [12] * 5 + [13] * 8 + [14] * 2
    )
    result = {i: [] for i in range(1, 37)}
    for p, s in zip(pages, blocks, strict=True):
        s = re.sub(r"\\eqnr|\\label{[^}]*}", "", s)
        s = re.sub(
            r"\\LB(T?){(\w*)}{([^}]+)}",
            lambda m: (
                (r"\widetilde{\mathcal{L}}" if m[1] else r"\mathcal{L}")
                + ("^" + m[2] if m[2] else "")
                + r"(\theta,\phi;"
                + m[3]
                + ")"
            ),
            s,
        )
        s = re.sub(r"\\Exp{([^}]+)}{([^}]+)}", r"\\mathbb{E}_{\1}[\2]", s)
        for _ in range(5):
            s = re.sub(r"\\[a-zA-Z]+", lambda m: macros.get(m[0], m[0]), s)
        result[p].append(s.strip().replace(r"\bb{", r"\mathbf{"))
    return result


def clean(s):
    return unicodedata.normalize("NFKC", s).translate(str.maketrans("−’‘“”", "-''\"\""))


def fragments(s):
    pos = 0
    for m in DISPLAY.finditer(s):
        for i in INLINE.finditer(s, pos, m.start()):
            yield i[1] or i[2]
        yield m[1] or m[2]
        pos = m.end()
    for i in INLINE.finditer(s, pos):
        yield i[1] or i[2]


def math_key(s):
    s = re.sub(r"\\(?:begin|end|tag|label){[^}]*}", "", clean(s))
    s = re.sub(
        r"\\(?:left|right|bigg?|Bigg?|boldsymbol|mathbf|mathrm|mathcal|mathbb|mathit|operatorname|text|bb|quad|qquad|displaystyle|limits|,|!|;|:|\\)",
        "",
        s,
    )
    for a, b in [
        ("where", ""),
        ("and", ""),
        ("widetilde", "tilde"),
        ("varepsilon", "epsilon"),
        ("varphi", "phi"),
        ("dfrac", "frac"),
        ("tfrac", "frac"),
        ("Vert", "||"),
        ("mid", "|"),
        ("vert", "|"),
        (r"\|", "||"),
    ]:
        s = s.replace(a, b)
    s = re.sub(r"([a-zA-Z]+)\^\{?(\d)\}?_\{?([a-zA-Z])\}?(?![a-zA-Z,])", r"\1_\3^\2", s)
    return re.sub(r"[\s{}&\\]", "", s)


def match(ref, got):
    a = math_key(ref)
    m = partial_ratio_alignment(a, got)
    return (
        2
        * LCSseq.similarity(a, got[m.dest_start : m.dest_end])
        / (len(a) + m.dest_end - m.dest_start)
    )


def reference(page, n):
    prose = []
    code = []
    lines = []
    for block in page.get_text(
        "dict", flags=pymupdf.TEXTFLAGS_DICT & ~pymupdf.TEXT_PRESERVE_IMAGES
    )["blocks"]:
        for line in block.get("lines", []):
            x, y, _, _ = line["bbox"]
            if n > 14 and y < 80:
                continue
            spans = line["spans"]
            if n <= 14 and not any(a["font"].startswith("NimbusRom") for a in spans):
                continue
            s = clean("".join(a["text"] for a in spans)).rstrip()
            if not s.strip():
                continue
            mono = n > 14 and all(a["font"].startswith("SFTT") for a in spans)
            lines.append((mono, x, s))
    margin = min(x for _, x, _ in lines)
    active = False
    for mono, x, s in lines:
        if mono:
            if not active:
                code.append([])
            code[-1].append(" " * round((x - margin) / 5.23) + s)
        elif n > 14 or re.search("[a-zA-Z]{3}", s):
            prose.append(s)
        active = mono
    return (
        "\n".join(prose),
        code,
        "\n".join(s for _, _, s in lines if re.search("[a-zA-Z]{2}", s)),
    )


def words(s):
    return re.findall("[a-z]{2,}", re.sub("-\\s*\\n", "", clean(s).lower()))


def recall(a, b):
    return LCSseq.similarity(a, b) / len(a) if a else None


def fenced(s):
    return [
        clean(l).expandtabs(4).rstrip()
        for b in FENCE.finditer(s)
        for l in b[3].splitlines()
        if l.strip()
    ]


def edge(ref, md, end):
    a, b = words(ref), words(DISPLAY.sub("", md))
    return recall(a[-6:] if end else a[:6], b[-100:] if end else b[:100]) >= 5 / 6


def same_tree(expected, left, right):
    before = list(FENCE.finditer(left))
    after = FENCE.search(right)
    if not before or not after:
        return False
    prefix = (
        "class Example:\n" if any(l.startswith("    def ") for l in expected) else ""
    )
    source = prefix + "\n".join(expected)
    candidate = prefix + before[-1][3] + "\n" + after[3]
    tree = ast.dump(ast.parse(source))
    try:
        return tree == ast.dump(ast.parse(candidate))
    except (SyntaxError, ValueError, RecursionError):
        return False


def grade(t, samples):
    raw = {r["page"]: r for r in t["pages"]}
    pages = []
    latex = {}
    for n in range(1, 15):
        s = FENCE.sub("", raw.get(n, {}).get("md", ""))
        latex[n] = list(fragments(s))
    unique = list(dict.fromkeys(eq for group in latex.values() for eq in group))
    validation = subprocess.run(
        ["node", str(Path(__file__).with_name("render.cjs")), "--validate"],
        input=json.dumps(unique),
        text=True,
        capture_output=True,
        check=True,
    )
    valid = dict(
        zip(unique, [r["valid"] for r in json.loads(validation.stdout)], strict=True)
    )
    for sample in samples:
        n = sample["page"]
        r = raw.get(n, {})
        md = r.get("md", "")
        c = [line for group in sample["code"] for line in group]
        f = fenced(md)
        got = math_key(" ".join(eq for eq in latex.get(n, []) if valid[eq]))
        matches = [match(eq, got) for eq in sample["equations"]]
        join, tree, boundary = transitions(samples, n, md, raw.get(n + 1, {}).get("md", ""))
        pages.append(
            {
                "page": n,
                "md": md,
                "truncated": r.get("truncated", False),
                "prose": recall(words(sample["text"]), words(md)),
                "matches": matches,
                "lines": recall(c, f),
                "plain": recall(
                    [l.strip() for l in c], [l.strip() for l in clean(md).splitlines()]
                ),
                "tree": tree,
                "join": join,
                "boundary": boundary,
            }
        )

    return summarize_pages(t, pages)


def transitions(samples, n, md, following):
    sample = samples[n - 1]
    f = fenced(md) if n in splits else []
    join = tree = None
    if n in splits:
        left = sample["code"][-1]
        right = samples[n]["code"][0]
        tree = same_tree(left + right, md, following)
        join = (
            f[-len(left) :] == left
            and fenced(following)[: len(right)] == right
        )
    boundary = None
    if n not in (14, 36):
        boundary = edge(sample["body"], md, True) and edge(
            samples[n]["body"], following, False
        )
    return join, tree, boundary


def summarize_pages(t, pages):
    def avg(field, subset):
        return mean(p[field] for p in subset if p[field] is not None)

    a, b = pages[:14], pages[14:]
    math = mean(v for p in a for v in p["matches"])
    lines = avg("lines", b)
    joins = avg("join", b)
    paper = 0.6 * math + 0.3 * avg("prose", a) + 0.1 * avg("boundary", a)
    book = (
        0.3 * lines
        + 0.2 * avg("plain", b)
        + 0.3 * avg("prose", b)
        + 0.1 * avg("boundary", b)
        + 0.05 * joins
        + 0.05 * avg("tree", b)
    )
    return {
        "trial": t["trial"],
        "pages": pages,
        "score": (paper + book) / 2,
        "paper": paper,
        "book": book,
        "math": math,
        "lines": lines,
        "plain": avg("plain", b),
        "trees": avg("tree", b),
        "joins": joins,
        "boundary": avg("boundary", pages),
        "prose": avg("prose", pages),
        "seconds": t["elapsed"],
        "warm": t["elapsed"] - (t["warmup"] or 0),
        "missing": sum(not p["md"].strip() for p in pages),
        "truncated": sum(p["truncated"] for p in pages),
    }


def main():
    eq = equations()
    samples = []
    with pymupdf.open(pdf) as doc:
        assert len(doc) == 36
        for n, page in enumerate(doc, 1):
            prose, code, body = reference(page, n)
            samples.append(
                {
                    "page": n,
                    "text": prose,
                    "body": body,
                    "code": code,
                    "equations": eq[n],
                }
            )
    key = blake3(pdf.read_bytes()).hexdigest()[:16]
    rows = []
    for file in sorted(base.glob("*-1.json")):
        engine = file.name[:-7]
        trials = []
        for i in (1, 2, 3):
            path = base / f"{engine}-{i}.json"
            if not path.exists():
                break
            t = json.loads(path.read_text())
            if not t["finished"] or t["id"] != key:
                break
            trials.append(grade(t, samples))
        if len(trials) == 3:
            rows.append(
                dict(
                    engine=engine,
                    trials=trials,
                    **{
                        k: mean(t[k] for t in trials)
                        for k in trials[0]
                        if k not in ("trial", "pages")
                    },
                )
            )
    rows.sort(key=lambda r: -r["score"])
    for row in rows:
        print(
            row["engine"],
            " ".join(
                f"{k}={v:.3f}" for k, v in row.items() if k not in ("engine", "trials")
            ),
        )
    temp = base / "study.tmp"
    temp.write_text(json.dumps({"samples": samples, "rows": rows}))
    temp.replace(base / "study.json")


if __name__ == "__main__":
    if sys.argv[1:] == ["prepare"]:
        prepare()
    else:
        main()
