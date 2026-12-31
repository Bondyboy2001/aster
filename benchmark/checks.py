"""Pass/fail checks on 40 pages of real books.

    benchmark/.venv/bin/python benchmark/checks.py [engine ...]

The suite is `books`: the pages (`source.pdf`), what each must contain (`checks.json`) and the readings, which
`ASTER_SUITE=books benchmark/run.py` writes. They quote the books, so they stay in Aster's data folder. A check is
`{"page", "type", ...}`, with `"minor": true` when a miss doesn't change what the page says:

    text    `text` is on the page                      absent  `text` isn't (page headers, footers)
    order   `first` comes before `then`                heading `text` is a heading
    math    `tex` is in one of the formulas            figure  at least `count` pictures
    code    `code` is in one code block, line by line and indented alike
    table   the cell `cell`, with `row` and `column` as its first cell and its heading
"""

import html
import json
import os
import re
import subprocess
import sys
import unicodedata
import xml.etree.ElementTree as ET
from collections import Counter
from html.parser import HTMLParser
from pathlib import Path

from evaluate import DISPLAY, FENCE, HEADING, IMG, INLINE

base = (
    Path(
        os.environ.get("ASTER_HOME", Path.home() / "Library/Application Support/aster")
    )
    / "benchmark/books"
)

# Ways of writing one symbol. Bold, italic and upright are not told apart; blackboard, script and fraktur are.
SAME = {
    "∣": "|", "‖": "||", "∥": "||", "−": "-", "–": "-", "∗": "*", "⋆": "*", "⋅": "·", "∙": "·", "•": "·", "…": "...",
    "⋯": "...", "⟶": "→", "⟵": "←", "⟹": "⇒", "⟺": "⇔", "⟼": "↦", "⩾": "≥", "⩽": "≤", "≧": "≥", "≦": "≤",
    "ϕ": "φ", "ϵ": "ε", "ϑ": "θ", "⊤": "T", "≔": ":=", "∅": "⌀", "∖": "\\", "△": "Δ", "≜": "≡",
    "⟨": "<", "⟩": ">", "∶": ":",
}  # fmt: skip
LETTERS = {"double-struck": "bb", "script": "cal", "bold-script": "cal", "fraktur": "frak"}


def symbols(node):
    """A MathML element as a flat list: symbols, with `_{ }`, `^{ }`, `frac{ }{ }` around what is set apart."""
    tag = node.tag.rsplit("}", 1)[-1]
    kids = list(node)

    def group(mark, child):
        return [mark + "{", *symbols(child), "}"]

    if tag in ("mi", "mo", "mn", "mtext") and not kids:
        kind = LETTERS.get(node.get("mathvariant", ""))
        text = unicodedata.normalize("NFKD", node.text or "")
        out = []
        for c in text:
            if c.isspace() or unicodedata.category(c) == "Cf":
                continue
            out += [f"{kind}:{c}"] if kind else list(SAME.get(c, c))
        return out
    if tag in ("annotation", "mspace", "mphantom"):
        return []
    if tag == "mtable" and node.get("width") == "100%":
        # A numbered equation: only the equation.
        return [s for row in kids for s in symbols(list(row)[1])]
    if tag == "mfrac":
        return [*group("frac", kids[0]), *group("", kids[1])]
    if tag == "msqrt":
        return ["sqrt{", *(s for k in kids for s in symbols(k)), "}"]
    if tag == "mroot":
        return [*group("root", kids[1]), *group("", kids[0])]
    if tag in ("mover", "munder") and (
        node.get("accent") or node.get("accentunder") or symbols(kids[1]) in (["‾"], ["_"], ["⏞"], ["⏟"], ["¯"], ["ˉ"])
    ):
        mark = "".join(symbols(kids[1]))
        mark = {"ˉ": "‾", "¯": "‾", "̄": "‾", "~": "˜", "^": "ˆ"}.get(mark, mark)
        return group("over" + mark if tag == "mover" else "under", kids[0])
    if tag in ("msub", "munder"):
        inner = symbols(kids[0])
        return [*inner, *group("_", kids[1])]
    if tag in ("msup", "mover"):
        inner, power = symbols(kids[0]), symbols(kids[1])
        # A transpose, prime or star looks alike on `x^k` and on its `k`.
        if power in (["T"], ["′"], ["*"]) and inner[-1:] == ["}"] and opener(inner) == "^{":
            return [*inner[:-1], *power, "}"]
        if power[-3:] in (["^{", c, "}"] for c in "T′*"):
            power = [*power[:-3], power[-2]]
        return [*inner, "^{", *power, "}"]
    if tag in ("msubsup", "munderover"):
        return [*symbols(kids[0]), *group("_", kids[1]), *group("^", kids[2])]
    return [s for k in kids for s in symbols(k)]


def opener(marks):
    """What the closing bracket at the end of `marks` closes."""
    depth = 0
    for mark in reversed(marks):
        depth += (mark == "}") - (mark.endswith("{"))
        if depth == 0:
            return mark


_rendered = {}


def render(formulas):
    new = sorted(set(formulas) - _rendered.keys())
    if new:
        done = subprocess.run(
            ["node", str(Path(__file__).with_name("mathml.cjs"))],
            input=json.dumps(new), capture_output=True, text=True, check=True,
        )  # fmt: skip
        for tex, mathml in zip(new, json.loads(done.stdout), strict=True):
            if mathml is None:
                _rendered[tex] = None
                continue
            # An empty exponent or index says nothing.
            row = "\x1f".join(symbols(ET.fromstring(mathml)))
            row = re.sub(r"[_^]\{\x1f\}(?:\x1f|$)", "", row)
            _rendered[tex] = [s for s in row.split("\x1f") if s]
    return [_rendered[tex] for tex in formulas]


def formulas(md):
    """The page's formulas in order. One that doesn't render counts as missing, as it shows as red source text."""
    md = FENCE.sub("", md)
    found = [(m.start(), m[1] or m[2]) for m in DISPLAY.finditer(md)]
    rest = DISPLAY.sub(lambda m: " " * len(m[0]), md)
    found += [(m.start(), m[1] or m[2]) for m in INLINE.finditer(rest)]
    return [tex for _, tex in sorted(found)]


def loose(marks):
    """Without the commas, stops and spacing around symbols, which books and models set differently."""
    return [m for m in marks if m not in (",", ".", ";")]


def holds(part, whole):
    """Whether the symbols of `part` stand together in `whole`, the last without an index or power `part` lacks."""
    part, whole = loose(part), loose(whole)
    n = len(part)
    return any(
        whole[i : i + n] == part and whole[i + n : i + n + 1] not in (["_{"], ["^{"])
        for i in range(len(whole) - n + 1)
    )


def words(text):
    """Letters and signs alone: no spaces or capitals, and one kind of quote and dash."""
    text = unicodedata.normalize("NFKC", text).translate(str.maketrans("‘’“”−–—‐‑", "''\"\"-----"))
    return re.sub(r"[\s*`$\\]", "", text).lower()


def plain(md):
    """The words the page shows, without the marks around them."""
    # Code shows its signs as they are.
    md = re.sub(r"(?s)(```.*?```|`[^`\n]+`)", lambda m: m[0].replace("<", "&lt;").replace("_", "&#95;").replace("[", "&#91;"), md)
    md = IMG.sub(" ", md)
    md = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", md)
    md = re.sub(r"</?(?!https?:)[a-zA-Z][^>]*>", " ", md)
    md = re.sub(r"<(https?:[^>]*)>", r"\1", md)
    md = re.sub(r"(?m)^\s*(?:#{1,6}|>|```.*|~~~.*)", " ", md)
    md = re.sub(r"(?<![\w\\])_|(?<!\\)_(?!\w)", "", md)
    return words(html.unescape(md))


def line(s):
    """A line of code: its indentation, then its text. Spaces around signs count only inside quotes."""
    s = s.expandtabs(4).rstrip().translate(str.maketrans("‘’“”", "''\"\""))
    body = s.lstrip()
    parts = re.split(r"""("[^"]*"|'[^']*')""", re.sub(r"\s+", " ", body))
    parts[::2] = [re.sub(r" ?([^\w ]) ?", r"\1", p) for p in parts[::2]]
    return len(s) - len(body), "".join(parts)


def steps(lines):
    """Which lines are deeper than which. How far, and where a closing bracket sits, changes nothing."""
    deep = [d for d, text in lines if re.search(r"[^\])},;]", text)]
    return [(a > b) - (a < b) for i, a in enumerate(deep) for b in deep[:i]]


def has_code(code, md):
    want = [line(s) for s in code.splitlines() if s.strip()]
    for fence in FENCE.finditer(md):
        got = [line(s) for s in fence[3].splitlines() if s.strip()]
        for i in range(len(got) - len(want) + 1):
            part = got[i : i + len(want)]
            if [t for _, t in part] == [t for _, t in want] and steps(part) == steps(want):
                return True
    return False


class Cells(HTMLParser):
    def __init__(self):
        super().__init__()
        self.tables, self.cell = [], None

    def handle_starttag(self, tag, attrs):
        attrs = dict(attrs)
        if tag == "table":
            self.tables.append([])
        elif tag == "tr" and self.tables:
            self.tables[-1].append([])
        elif tag in ("td", "th") and self.tables and self.tables[-1]:
            self.cell = ["", int(attrs.get("colspan") or 1), int(attrs.get("rowspan") or 1)]
            self.tables[-1][-1].append(self.cell)
        elif self.cell is not None:
            self.cell[0] += " "

    def handle_endtag(self, tag):
        if tag in ("td", "th"):
            self.cell = None

    def handle_data(self, data):
        if self.cell is not None:
            self.cell[0] += data


def tables(md):
    """Every table as rows of cells, a merged cell standing in each place it covers."""
    md = FENCE.sub("", md)
    reader = Cells()
    reader.feed(md)
    out = []
    for rows in reader.tables:
        grid = {}
        for y, row in enumerate(rows):
            x = 0
            for text, wide, tall in row:
                while (y, x) in grid:
                    x += 1
                for dy in range(tall):
                    for dx in range(wide):
                        grid[y + dy, x + dx] = words(text)
                x += wide
        out.append([[grid.get((y, x), "") for x in range(1 + max((c for r, c in grid if r == y), default=-1))]
                    for y in range(len(rows))])  # fmt: skip
    for block in re.findall(r"(?m)(?:^[ \t]*\|.*\|[ \t]*(?:\n|\Z))+", md):
        rows = [re.split(r"(?<!\\)\|", r.strip().strip("|")) for r in block.strip().splitlines()]
        out.append([[plain(c) for c in r] for r in rows if not all(re.fullmatch(r"\s*:?-+:?\s*", c) for c in r)])
    return [t for t in out if t]


def has_cell(check, md):
    cell, row, column = (words(check.get(k, "")) for k in ("cell", "row", "column"))
    for table in tables(md):
        for y, cells in enumerate(table):
            for x, text in enumerate(cells):
                above = [r[x] for r in table[:y] if x < len(r)]
                if text == cell and (not row or cells[0] == row) and (not column or column in above):
                    return True
    return False


def passes(check, md):
    kind = check["type"]
    if kind == "text":
        return words(check["text"]) in plain(md)
    if kind == "absent":
        return bool(md.strip()) and words(check["text"]) not in plain(md)
    if kind == "order":
        text = plain(md)
        first, then = text.find(words(check["first"])), text.rfind(words(check["then"]))
        return 0 <= first < then
    if kind == "heading":
        return words(check["text"]) in [plain(m[2]) for m in HEADING.finditer(FENCE.sub("", md))]
    if kind == "figure":
        return len(IMG.findall(md)) >= check.get("count", 1)
    if kind == "code":
        return has_code(check["code"], md)
    if kind == "table":
        return has_cell(check, md)
    if kind == "math":
        want = render([check["tex"]])[0]
        whole = [m for m in render(formulas(md)) if m]
        # Some models end a formula at each line or relation.
        return any(holds(want, m) for m in whole) or holds(want, [s for m in whole for s in m])
    raise ValueError(kind)


def readings(engine):
    """Its finished passes over these pages, each as {page: Markdown}."""
    key = None
    for file in sorted(base.glob(f"{engine}-[0-9].json")):
        trial = json.loads(file.read_text())
        key = key or _key()
        if trial["finished"] and trial["id"] == key:
            yield {p["page"]: p["md"] for p in trial["pages"]}


def _key():
    from blake3 import blake3

    return blake3((base / "source.pdf").read_bytes()).hexdigest()[:16]


def main():
    checks = json.loads((base / "checks.json").read_text())
    pages = {p["page"]: p for p in json.loads((base / "source.json").read_text())}
    engines = sys.argv[1:] or sorted({f.name[:-7] for f in base.glob("*-[0-9].json")})
    results, table = {}, []
    for engine in engines:
        passed = [[passes(c, md.get(c["page"], "")) for c in checks] for md in readings(engine)]
        if not passed:
            continue
        results[engine] = passed
        table.append((sum(map(sum, passed)) / len(passed), engine, passed))
    kinds = Counter(c["type"] for c in checks)
    print(f"{len(checks)} checks on {len({c['page'] for c in checks})} pages")
    print(f"{'':10}{'passed':>8}{'each pass':>16}{'serious':>9}" + "".join(f"{k:>9}" for k in kinds))
    print(f"{'out of':10}{len(checks):>8}{'':16}{'missed':>9}" + "".join(f"{n:>9}" for n in kinds.values()))
    for mean, engine, passed in sorted(table, reverse=True):
        serious = sum(not ok and not c.get("minor") for p in passed for c, ok in zip(checks, p, strict=True))
        by = [sum(p[i] for p in passed for i, c in enumerate(checks) if c["type"] == k) / len(passed) for k in kinds]
        each = "/".join(str(sum(p)) for p in passed)
        print(f"{engine:10}{mean:8.1f}{each:>16}{serious / len(passed):9.1f}" + "".join(f"{v:9.1f}" for v in by))
    out = [
        {**c, "book": pages[c["page"]]["book"], "source": pages[c["page"]]["source"],
         "failed": {e: sum(not p[i] for p in r) for e, r in results.items() if not all(p[i] for p in r)}}
        for i, c in enumerate(checks)
    ]  # fmt: skip
    temp = base / "results.tmp"
    temp.write_text(json.dumps(out, indent=1, ensure_ascii=False))
    temp.replace(base / "results.json")


if __name__ == "__main__":
    main()
