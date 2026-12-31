"""Evaluate raw Markdown against page references. All parsers are read-only."""

import ast
import base64
import collections
import concurrent.futures
import ctypes
import functools
import hashlib
import io
import json
import math
import os
import re
import sqlite3
import struct
import subprocess
import sys
import unicodedata
import zlib
from pathlib import Path
from statistics import mean

import tree_sitter_cpp
import tree_sitter_javascript
import tree_sitter_rust
from rapidfuzz.distance import Levenshtein
from tree_sitter import Language, Parser

base = (
    Path(
        os.environ.get("ASTER_HOME", Path.home() / "Library/Application Support/aster")
    )
    / "benchmark/v2"
)
parsers = {
    n: Parser(Language(m.language()))
    for n, m in [
        ("cpp", tree_sitter_cpp),
        ("rust", tree_sitter_rust),
        ("javascript", tree_sitter_javascript),
    ]
}
FENCE = re.compile(r"(?ms)^[ \t]*(```|~~~)([^\n]*)\n(.*?)^[ \t]*\1[ \t]*$")
DISPLAY = re.compile(r"(?s)\$\$(.*?)\$\$|\\\[(.*?)\\\]")
INLINE = re.compile(r"(?<![\\$])\$([^$\n]+?)\$|\\\((.+?)\\\)")
IMG = re.compile(r"!\[[^\]]*\]\([^)]+\)")
TABLE = re.compile(r"(?ims)<table\b.*?</table>|(?:^[ \t]*\|[^\n]+\|[ \t]*(?:\n|$))+")
HEADING = re.compile(r"(?m)^(#{1,6})\s+([^\n]+)")
TOKEN = re.compile(r"\w+|==|!=|<=|>=|:=|->|\S")
renderings = {}

_NATIVE_UNCHANGED = (1 << 64) - 1


def _load_native():
    if os.environ.get("ASTER_NO_NATIVE") == "1":
        return None
    if sys.platform == "darwin":
        name = "libaster_bench_native.dylib"
    elif sys.platform == "win32":
        name = "aster_bench_native.dll"
    else:
        name = "libaster_bench_native.so"
    path = Path(__file__).with_name("native") / "target" / "release" / name
    if not path.is_file():
        return None
    lib = ctypes.CDLL(str(path))
    c_u8_p = ctypes.c_void_p
    c_size = ctypes.c_size_t
    lib.ab_compact.argtypes = [ctypes.c_char_p, c_size, ctypes.POINTER(c_u8_p)]
    lib.ab_compact.restype = c_size
    lib.ab_normalize_eq.argtypes = [ctypes.c_char_p, c_size, ctypes.POINTER(c_u8_p)]
    lib.ab_normalize_eq.restype = c_size
    lib.ab_prose.argtypes = [ctypes.c_char_p, c_size, ctypes.POINTER(c_u8_p)]
    lib.ab_prose.restype = c_size
    lib.ab_has_repeated_passage.argtypes = [ctypes.c_char_p, c_size]
    lib.ab_has_repeated_passage.restype = ctypes.c_uint8
    lib.ab_order_score.argtypes = [ctypes.c_char_p, c_size, ctypes.c_char_p, c_size]
    lib.ab_order_score.restype = ctypes.c_double
    lib.ab_headings.argtypes = [ctypes.c_char_p, c_size, ctypes.POINTER(c_u8_p)]
    lib.ab_headings.restype = c_size
    lib.ab_code_region.argtypes = [
        ctypes.c_char_p,
        c_size,
        ctypes.c_char_p,
        c_size,
        ctypes.POINTER(c_u8_p),
        ctypes.POINTER(c_size),
    ]
    lib.ab_code_region.restype = c_size
    lib.ab_md_table_cells.argtypes = [ctypes.c_char_p, c_size, ctypes.POINTER(c_u8_p)]
    lib.ab_md_table_cells.restype = c_size
    return lib


_native = _load_native()
_out_ptr = ctypes.c_void_p()
_out_code_len = ctypes.c_size_t()


def _native_str(fn, s):
    b = s.encode("utf-8")
    n = fn(b, len(b), ctypes.byref(_out_ptr))
    if n == _NATIVE_UNCHANGED:
        return s
    return ctypes.string_at(_out_ptr.value, n).decode("utf-8")


def _has_repeated_passage(s):
    if _native is not None:
        b = s.encode("utf-8")
        return bool(_native.ab_has_repeated_passage(b, len(b)))
    return bool(re.search(r"(.{60,}?)\s*\1", s))


def _native_md_table_cells(block):
    b = block.encode("utf-8")
    n = _native.ab_md_table_cells(b, len(b), ctypes.byref(_out_ptr))
    if n == _NATIVE_UNCHANGED:
        return None
    buf = ctypes.string_at(_out_ptr.value, n)
    off = 0
    (nrows,) = struct.unpack_from("<I", buf, off)
    off += 4
    out = []
    for _ in range(nrows):
        (ncols,) = struct.unpack_from("<I", buf, off)
        off += 4
        row = []
        for _ in range(ncols):
            (clen,) = struct.unpack_from("<I", buf, off)
            off += 4
            row.append(buf[off : off + clen].decode("utf-8"))
            off += clen
        out.append(row)
    return out


def compact(s):
    if _native is not None:
        return _native_str(_native.ab_compact, s)
    return " ".join(
        unicodedata.normalize("NFKC", s)
        .translate(str.maketrans("−’‘“”", "-''\"\""))
        .split()
    )


def similarity(a, b):
    return Levenshtein.normalized_similarity(a, b)


def error(a, b):
    return Levenshtein.distance(a, b) / max(1, len(a))


def formulae(s):
    return [m[1] or m[2] or "" for m in DISPLAY.finditer(s)]


def inline(s):
    return [m[1] or m[2] or "" for m in INLINE.finditer(s)]


# Lines stacked in one column, or in a right-left pair, which some engines write in place of aligned.
STACKED = re.compile(
    r"\s*\\begin\s*\{array\}\s*\{\s*(?:[lcr]|r\s*l)\s*\}((?:(?!\\begin\s*\{array\}).)*)\\end\s*\{array\}\s*",
    re.DOTALL,
)


def split_formula(eq):
    if stacked := STACKED.fullmatch(eq):
        eq = r"\begin{aligned}" + stacked[1] + r"\end{aligned}"
    if (
        re.search(r"\\begin\{(?:aligned|align\*?|gathered)\}", eq)
        and "matrix" not in eq
        and "cases" not in eq
    ):
        body = re.sub(r"\\(?:begin|end)\{(?:aligned|align\*?|gathered)\}", "", eq)
        return [
            part.replace("&", "").strip() for part in body.split(r"\\") if part.strip()
        ]
    return [eq.strip()]


_INK_LUT = [255 if p < 190 else 0 for p in range(256)]
_RENDER_CACHE_SCHEMA = "v1"


def _render_cache_path():
    if os.environ.get("ASTER_NO_RENDER_CACHE") == "1":
        return None
    override = os.environ.get("ASTER_RENDER_CACHE")
    if override:
        return Path(override)
    if sys.platform == "darwin":
        return Path.home() / "Library/Caches/aster/render-cache.sqlite"
    xdg = Path(os.environ.get("XDG_CACHE_HOME", Path.home() / ".cache"))
    return xdg / "aster/render-cache.sqlite"


@functools.lru_cache(maxsize=1)
def _render_spec():
    here = Path(__file__).parent
    h = hashlib.sha256()
    h.update(_RENDER_CACHE_SCHEMA.encode("utf-8"))
    for name in ("render.cjs", "package.json", "bun.lock"):
        p = here / name
        if p.is_file():
            h.update(b"\0")
            h.update(name.encode("utf-8"))
            h.update(b"\0")
            h.update(p.read_bytes())
    return h.hexdigest()[:32]


def _open_render_cache(path):
    path.parent.mkdir(parents=True, exist_ok=True)
    con = sqlite3.connect(path)
    con.execute(
        "CREATE TABLE IF NOT EXISTS masks ("
        "spec TEXT NOT NULL, "
        "tex TEXT NOT NULL, "
        "valid INTEGER NOT NULL, "
        "w INTEGER NOT NULL, "
        "h INTEGER NOT NULL, "
        "data BLOB, "
        "PRIMARY KEY (spec, tex))"
    )
    return con


def _load_cached_renderings(path, spec, missing):
    if path is None or not path.is_file():
        return {}
    from PIL import Image

    hits = {}
    con = None
    try:
        con = sqlite3.connect(path)
        for i in range(0, len(missing), 500):
            chunk = missing[i : i + 500]
            marks = ",".join("?" for _ in chunk)
            query = (
                f"SELECT tex, valid, w, h, data FROM masks "
                f"WHERE spec = ? AND tex IN ({marks})"
            )
            for tex, valid, w, h, blob in con.execute(query, [spec, *chunk]):
                if blob is None:
                    hits[tex] = (bool(valid), None)
                    continue
                try:
                    hits[tex] = (
                        bool(valid),
                        Image.frombytes("L", (w, h), zlib.decompress(blob)),
                    )
                except (ValueError, zlib.error):
                    continue
    except (OSError, sqlite3.Error):
        return {}
    finally:
        if con is not None:
            con.close()
    return hits


def _save_cached_renderings(path, spec, entries):
    if path is None or not entries:
        return
    rows = [
        (
            spec,
            eq,
            int(valid),
            0 if mask is None else mask.width,
            0 if mask is None else mask.height,
            None if mask is None else zlib.compress(mask.tobytes(), 1),
        )
        for eq, valid, mask in entries
    ]
    con = None
    try:
        con = _open_render_cache(path)
        con.executemany(
            "INSERT OR REPLACE INTO masks VALUES (?, ?, ?, ?, ?, ?)", rows
        )
        con.commit()
    except (OSError, sqlite3.Error):
        pass
    finally:
        if con is not None:
            con.close()


def _render_chunk(part):
    data = subprocess.run(
        ["node", Path(__file__).with_name("render.cjs")],
        input=json.dumps(part),
        text=True,
        capture_output=True,
        timeout=60,
        check=True,
    )
    out = []
    parsed = json.loads(data.stdout)
    from PIL import Image

    for eq, result in zip(part, parsed, strict=True):
        mask = None
        if "png" in result:
            im = Image.open(io.BytesIO(base64.b64decode(result["png"]))).convert("L")
            ink = im.point(_INK_LUT)
            bbox = ink.getbbox()
            if bbox:
                mask = ink.crop(bbox)
        out.append((eq, bool(result["valid"]), mask))
    return out


def render_batch(formulas):
    missing = sorted(set(formulas) - renderings.keys())
    if not missing:
        return
    cache_path = _render_cache_path()
    spec = _render_spec() if cache_path is not None else ""
    if cache_path is not None:
        hits = _load_cached_renderings(cache_path, spec, missing)
        renderings.update(hits)
        missing = [eq for eq in missing if eq not in renderings]
        if not missing:
            return
    workers = (
        1
        if len(missing) < 256
        else min(8, os.cpu_count() or 1, math.ceil(len(missing) / 128))
    )
    if workers == 1:
        rendered = _render_chunk(missing)
    else:
        step = math.ceil(len(missing) / workers)
        parts = [missing[i : i + step] for i in range(0, len(missing), step)]
        rendered = []
        with concurrent.futures.ThreadPoolExecutor(max_workers=workers) as ex:
            for batch in ex.map(_render_chunk, parts):
                rendered.extend(batch)
    for eq, valid, mask in rendered:
        renderings[eq] = (valid, mask)
    if cache_path is not None:
        _save_cached_renderings(cache_path, spec, rendered)


def prepare(records):
    all_eq = set()
    seen = set()
    for sample, row in records:
        for s in (sample["reference"], row["md"]):
            if s in seen:
                continue
            seen.add(s)
            s = FENCE.sub("", s)
            for eq in formulae(s) + inline(DISPLAY.sub("", s)):
                all_eq.add(eq)
                all_eq.update(split_formula(eq))
    render_batch(all_eq)


def normalize_eq(eq):
    if _native is not None:
        return _native_str(_native.ab_normalize_eq, eq)
    s = re.sub(r"(?<!\\)\\(?:left|right|quad|qquad|displaystyle|[,;! ])", "", eq)
    s = re.sub(r"\s+", "", s).replace("−", "-").replace(r"\dfrac", r"\frac")
    s = (
        s.replace(r"^{\prime\prime}", "''")
        .replace(r"^{\prime}", "'")
        .replace(r"\prime", "'")
    )
    s = s.replace(r"\operatorname{atan}", r"\arctan")
    s = re.sub(r"([_^])\{([a-zA-Z0-9])\}", r"\1\2", s)
    return re.sub(r"\{(\([^{}]*\))\}", r"\1", s)


@functools.lru_cache(maxsize=50000)
def visual(a, b):
    if normalize_eq(a) == normalize_eq(b) and renderings[a][0] and renderings[b][0]:
        return 1.0
    x, y = renderings[a][1], renderings[b][1]
    if x is None or y is None:
        return 0.0
    scale = min(
        (x.width * y.height) / (y.width * x.height),
        (y.width * x.height) / (x.width * y.height),
    )
    width, height = min(750, x.width), min(190, x.height)
    import numpy as np
    from scipy.ndimage import maximum_filter

    f, g = [np.asarray(z.resize((width, height))) > 100 for z in (x, y)]
    match = sum(
        np.count_nonzero(u & maximum_filter(v, size=3)) for u, v in [(f, g), (g, f)]
    )
    return float(match / max(1, np.count_nonzero(f) + np.count_nonzero(g)) * scale**0.5)


def equations(ref, got, metrics, problems):
    a = [part for e in ref for part in split_formula(e)]
    b = [part for e in got for part in split_formula(e)]
    if not a:
        return
    valid = sum(renderings[e][0] for e in got) / max(1, len(got))
    metrics["katex"] = valid
    if len(b) < len(a):
        problems.append("Missing equation")
    if len(b) > len(a):
        problems.append("Extra equation")
    if got and valid < 1:
        problems.append("Invalid LaTeX")
    if not b:
        metrics.update(math=0, render=0, formula=0)
        return

    def pair(x, y):
        x, y = normalize_eq(x), normalize_eq(y)
        return similarity(x, y)

    import numpy as np
    from scipy.optimize import linear_sum_assignment

    pairs = np.array([[pair(x, y) for y in b] for x in a])
    left, right = linear_sum_assignment(-pairs)
    count = max(len(a), len(b))
    metrics["formula"] = pairs[left, right].sum() / count
    images = []
    for i, j in zip(left, right):
        x, y = a[i], b[j]
        px = visual(x, y)
        images.append(px)
        if normalize_eq(x) != normalize_eq(y) and px < 0.995:

            def symbols(t):
                return re.findall(
                    r"\d+|[-+=^]|\\(?:leq?|geq?|neq?|times|pm)\b", normalize_eq(t)
                )

            if symbols(x) != symbols(y):
                problems.append("Changed sign, exponent or number")
            elif re.findall(r"[a-zA-Z]", normalize_eq(x)) != re.findall(
                r"[a-zA-Z]", normalize_eq(y)
            ) and re.sub("[a-zA-Z]", "", normalize_eq(x)) == re.sub(
                "[a-zA-Z]", "", normalize_eq(y)
            ):
                problems.append("Changed mathematical identifier")
            elif px < 0.78 and pairs[i, j] < 0.96:
                problems.append("Formula differs")
    metrics["render"] = sum(images) / count
    metrics["math"] = 0.45 * metrics["formula"] + 0.45 * metrics["render"] + 0.1 * valid


def valid_code(lang, code):
    if not code.strip():
        return False
    if lang in ("python", "py"):
        try:
            ast.parse(code)
            return True
        except (SyntaxError, ValueError, RecursionError):
            return False
    lang = {"c++": "cpp", "js": "javascript", "rs": "rust"}.get(lang, lang)
    if lang in parsers:
        return not parsers[lang].parse(code.encode()).root_node.has_error
    return None


def indents(s):
    levels = []
    result = []
    for line in s.expandtabs(4).splitlines():
        if not line.strip():
            continue
        spaces = len(line) - len(line.lstrip())
        while levels and levels[-1] > spaces:
            levels.pop()
        if not levels or levels[-1] < spaces:
            levels.append(spaces)
        result.append(len(levels) - 1)
    return result


def code_score(ref, got, metrics, problems):
    if not ref:
        return
    if len(ref) != len(got):
        problems.append("Missing or extra code fence")
    tokens = []
    indent = []
    valid = []
    for i, (_, lang, src) in enumerate(ref):
        out = got[i][2] if i < len(got) else ""
        t, u = TOKEN.findall(src), TOKEN.findall(out)
        tokens.append(similarity(t, u))
        indent.append(similarity(indents(src), indents(out)))
        if out and indents(src) != indents(out):
            problems.append("Indentation or line breaks changed")
        if out and t != u:
            problems.append(
                "Identifier changed"
                if [v for v in t if v.isidentifier()]
                != [v for v in u if v.isidentifier()]
                else "Code token changed"
            )
        if valid_code(lang.strip(), src):
            valid.append(int(valid_code(lang.strip(), out)))
            if out and not valid[-1]:
                problems.append("Syntax error")
    metrics.update(tokens=mean(tokens), indent=mean(indent))
    if valid:
        metrics["syntax"] = mean(valid)
    metrics["code"] = (
        (
            0.65 * mean(tokens)
            + 0.2 * mean(indent)
            + (0.15 * mean(valid) if valid else 0)
        )
        / (1 if valid else 0.85)
        * min(1, len(ref) / max(1, len(got)))
    )


def rows(s):
    if s.startswith("<"):
        from bs4 import BeautifulSoup

        return [
            [c.get_text(" ", strip=True) for c in r.find_all(["th", "td"])]
            for r in BeautifulSoup(s, "html.parser").find_all("tr")
        ]
    return [
        line.strip().strip("|").split("|")
        for line in s.splitlines()
        if not re.fullmatch(r"[ :|-]+", line)
    ]


def cells(t):
    if _native is not None:
        out = []
        for block in t:
            md_rows = (
                None if block.startswith("<") else _native_md_table_cells(block)
            )
            if md_rows is not None:
                out.extend(md_rows)
            else:
                out.extend(
                    [
                        compact(re.sub(r"[\$`*]", "", cell))
                        .replace(r"\%", "%")
                        .replace(" ", "")
                        for cell in row
                    ]
                    for row in rows(block)
                )
        return out
    return [
        [
            compact(re.sub(r"[\$`*]", "", cell)).replace(r"\%", "%").replace(" ", "")
            for cell in row
        ]
        for block in t
        for row in rows(block)
    ]


def iou(a, b):
    def area(v):
        return max(0, v[2] - v[0]) * max(0, v[3] - v[1])

    intersect = area(
        [max(a[0], b[0]), max(a[1], b[1]), min(a[2], b[2]), min(a[3], b[3])]
    )
    return intersect / max(1, area(a) + area(b) - intersect)


def prose(s):
    if _native is not None:
        return _native_str(_native.ab_prose, s)
    s = FENCE.sub("\n", s)
    for rx in (TABLE, IMG, DISPLAY):
        s = rx.sub("\n", s)
    s = INLINE.sub(lambda m: m[1] or m[2], s)
    s = re.sub(r"(?m)^#{1,6}\s+|\*\*|`|</?p>", "", s)
    return compact(re.sub(r"(?<=\w)-\n(?=[a-z])", "", s))


def order_score(ref, got):
    if _native is not None:
        rb = ref.encode("utf-8")
        gb = got.encode("utf-8")
        return float(_native.ab_order_score(rb, len(rb), gb, len(gb)))
    words = got.lower().split()
    found = []
    blocks = [prose(part).lower().split() for part in ref.split("\n\n")]
    expected = 0
    total = sum(map(len, blocks))
    for anchor in blocks:
        if not anchor:
            continue
        options = [i for i, w in enumerate(words) if w == anchor[0]]
        if options:
            found.append(
                max(
                    options,
                    key=lambda i: (
                        similarity(words[i : i + len(anchor)], anchor),
                        -abs(i - expected * len(words) / total),
                    ),
                )
            )
        expected += len(anchor)
    if len(found) < 2:
        return float(bool(found))
    return sum(a <= b for i, a in enumerate(found) for b in found[i + 1 :]) / math.comb(
        len(found), 2
    )


def headings(s):
    if _native is not None:
        b = s.encode("utf-8")
        n = _native.ab_headings(b, len(b), ctypes.byref(_out_ptr))
        if n == 0:
            return []
        raw = ctypes.string_at(_out_ptr.value, n).decode("utf-8")
        return [(int(line[0]), line[2:]) for line in raw.splitlines()]
    return [(len(h), compact(t).strip("*")) for h, t in HEADING.findall(s)]


def code_region(ref, got):
    if _native is not None:
        rb = ref.encode("utf-8")
        gb = got.encode("utf-8")
        n = _native.ab_code_region(
            rb,
            len(rb),
            gb,
            len(gb),
            ctypes.byref(_out_ptr),
            ctypes.byref(_out_code_len),
        )
        if n == _NATIVE_UNCHANGED:
            return None
        buf = ctypes.string_at(_out_ptr.value, n)
        cl = _out_code_len.value
        return buf[:cl].decode("utf-8"), buf[cl:].decode("utf-8")
    # The reference headings delimit the exercise even if OCR lost its fences.
    block = FENCE.search(ref)
    if not block or len(FENCE.findall(ref)) != 1:
        return None
    before = HEADING.findall(ref[: block.start()])
    after = HEADING.findall(ref[block.end() :])
    if not before or not after:
        return None

    def title(line):
        return re.sub(r"[^a-z0-9]", "", line.lower())

    lines = got.splitlines()
    lo = next(
        (i + 1 for i, line in enumerate(lines) if title(line) == title(before[-1][1])),
        None,
    )
    if lo is None:
        return None
    hi = next(
        (i for i in range(lo, len(lines)) if title(lines[i]) == title(after[0][1])),
        None,
    )
    if hi is None:
        return None
    code = "\n".join(
        line for line in lines[lo:hi] if not re.match(r"^\s*(?:```|~~~)", line)
    ).strip("\n")
    code = re.sub(r"^(?:python|cpp|rust|text|pseudocode)\n", "", code)
    return code, "\n".join(lines[:lo] + lines[hi:])


def grade(sample, row):
    ref = sample["reference"]
    got = row["md"]
    m = {}
    problems = []
    if row.get("truncated"):
        problems.append("Truncated")
    if not got.strip():
        problems.append("Missing output")
    region = code_region(ref, got)
    if region:
        source, remaining = region
        code_score(FENCE.findall(ref), [("", "", source)], m, problems)
        if not FENCE.search(got):
            problems.append("Missing code fence")
        elif any(
            TOKEN.findall(source) != TOKEN.findall(match[2])
            for match in FENCE.findall(got)
        ):
            problems.append("Split code block")
    else:
        remaining = got
        code_score(FENCE.findall(ref), FENCE.findall(got), m, problems)
    r, g = FENCE.sub("", ref), FENCE.sub("", remaining)
    eqs = formulae(r)
    pred = formulae(g)
    inline_ref = inline(DISPLAY.sub("", r))
    if inline_ref:
        eqs += inline_ref
        pred += inline(DISPLAY.sub("", g))
    equations(eqs, pred, m, problems)
    a, b = prose(ref), prose(remaining)
    if a:
        m["cer"] = error(a, b)
        m["wer"] = error(a.split(), b.split())
        m["text"] = max(0, 1 - (m["cer"] + m["wer"]) / 2)
        counts = collections.Counter(a.split())
        other = collections.Counter(b.split())
        m["missing"] = sum((counts - other).values()) / max(1, counts.total())
        m["extra"] = sum((other - counts).values()) / max(1, counts.total())
        if m["missing"] > 0.12:
            problems.append("Missing text")
        if m["extra"] > 0.15:
            problems.append("Extra text")
        if m["cer"] > 0.05:
            problems.append("Text differs")
        if len(b) > len(a) * 1.15 and _has_repeated_passage(b[:5000]):
            problems.append("Repeated passage")
        m["order"] = order_score(ref, b)
        if m["order"] < 0.9:
            problems.append("Reading order")
    h, j = headings(r), headings(g)
    if h:
        m["hierarchy"] = similarity(
            [l - h[0][0] for l, _ in h], [l - j[0][0] for l, _ in j]
        )
        m["headings"] = similarity([l for l, _ in h], [l for l, _ in j])
        if m["hierarchy"] < 1:
            problems.append("Heading hierarchy")
    if a or h:
        m["layout"] = mean([m[k] for k in ("order", "hierarchy") if k in m])
    assets = []
    if TABLE.search(r):
        x, y = cells(TABLE.findall(r)), cells(TABLE.findall(g))
        m["structure"] = similarity(list(map(len, x)), list(map(len, y)))
        m["cells"] = sum(c == d for u, v in zip(x, y) for c, d in zip(u, v)) / max(
            1, sum(map(len, x)), sum(map(len, y))
        )
        assets.append(0.8 * m["cells"] + 0.2 * m["structure"])
        if m["cells"] < 1 or m["structure"] < 1:
            problems.append("Table cell mismatch")
    elif TABLE.search(g):
        problems.append("Unexpected table")
    if IMG.search(r):
        expected = len(IMG.findall(r))
        actual = len(IMG.findall(g))
        m["detection"] = min(expected, actual) / max(expected, actual)
        lines = got.splitlines()
        boxes = [
            b["box"]
            for b in row.get("boxes", [])
            if IMG.search("\n".join(lines[b["line"] : b["end"]]))
        ]
        if sample.get("figure"):
            m["crop"] = max([iou(sample["figure"], b) for b in boxes] or [0])
            if actual and m["crop"] < 0.70:
                problems.append("Figure crop")
        assets.append(mean([m[k] for k in ("detection", "crop") if k in m]))
        if actual != expected:
            problems.append("Figure count")
    if assets:
        m["assets"] = mean(assets)
    fences = not re.search(r"(?m)^\s*(?:```|~~~)", g)
    delimiters = g.count("$$") % 2 == 0
    if not fences or not delimiters:
        problems.append("Unclosed Markdown")
    m["markdown"] = mean(
        [
            float(fences),
            float(delimiters),
            float(len(FENCE.findall(ref)) == len(FENCE.findall(got))),
            m.get("headings", 1),
        ]
    )
    return {
        "metrics": {k: round(float(v), 5) for k, v in m.items()},
        "issues": list(dict.fromkeys(problems)),
    }


def grade_all(items):
    prepare(items)
    return [grade(a, b) for a, b in items]


def compile_study():
    samples = json.loads((base / "source.json").read_text())
    data = []
    for f in sorted(base.glob("*-[123].json")):
        trial = json.loads(f.read_text())
        if not trial["finished"]:
            continue
        output = {p["page"]: p for p in trial["pages"]}
        trial["failed"] = len(samples) - len(output)
        trial["pages"] = [
            output.get(
                s["page"], {"page": s["page"], "md": "", "ms": 0, "truncated": False}
            )
            for s in samples
        ]
        data.append(trial)
    if not data:
        raise RuntimeError("No complete trials")
    from blake3 import blake3

    if {d["id"] for d in data} != {
        blake3((base / "source.pdf").read_bytes()).hexdigest()[:16]
    }:
        raise ValueError("Source PDF does not match the trial outputs")
    items = [(s, p) for t in data for s, p in zip(samples, t["pages"], strict=True)]
    scores = grade_all(items)
    for (_, p), score in zip(items, scores, strict=True):
        p.update(score)
        if not IMG.search(p["md"]):
            p.pop("boxes", None)
    tmp = base / "study.tmp"
    tmp.write_text(
        json.dumps({"samples": samples, "trials": data}, separators=(",", ":"))
    )
    tmp.replace(base / "study.json")
    print(len(data), "trials,", len(scores), "readings")


if __name__ == "__main__":
    if "--stdin" in sys.argv:
        payload = json.load(sys.stdin)
        print(json.dumps(grade_all([(i["sample"], i["reading"]) for i in payload])))
    else:
        compile_study()
