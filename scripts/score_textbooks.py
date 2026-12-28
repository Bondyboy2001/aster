"""Rescore Aster's December textbook sample offline. No OCR calls or writes."""

import json
import re
import statistics
import sys
from pathlib import Path

folder = Path.home() / "Library/Application Support/aster/benchmark"
report = json.loads(
    (Path(sys.argv[1]) if len(sys.argv) > 1 else folder / "report.json").read_text()
)
data = {r["engine"]: {p["page"]: p for p in r["pages"]} for r in report["rows"]}
checks = []


def add(n, group, name, test):
    checks.append((n, group, name, test))


def code(n, fragment):
    add(
        n,
        "code",
        fragment,
        lambda s: (
            fragment.replace(" ", "")
            in re.sub(
                r"\s", "", s.replace("’", "'").replace("‘", "'").replace("\\_", "_")
            )
        ),
    )


for n, frags in {
    50: ["self.transpose()", "self.ndim < 2"],
    64: ["b.searchsorted([0.0, 1.35, 2.0, 3.0])", "(y>8).nonzero()"],
    145: ["a[0]['name'] = 'George'", "a.view(recarray)"],
    147: ["rec.fromarrays([x1,x2,x3]", "formats='S30,i2,f4'"],
    158: ["__doc__", "__name__"],
    160: ["def print_table(ntypes):", "can_cast(row, col)"],
    162: ["i1 = [index_exp[:]]*array.ndim", "i2[axis] = i-1"],
    163: ["index_exp[Ik:Ikp1]", "array[Ik].astype(dtype)"],
    234: ["PyArray_STRIDES", "PyArray_ITEMSIZE"],
    266: ["PyArray_Free", "PyArray_InnerProduct"],
}.items():
    for f in frags:
        code(n, f)
for n in [64, 145, 147, 160, 162, 163]:
    add(
        n,
        "code",
        "Fenced example with multiple lines",
        lambda s: (
            s.count("```") % 2 == 0
            and bool(
                re.search(
                    r"(?ms)^\s*```[^\n]*\n(?:(?!```).)*?(?:>>>|\.\.\.)[^\n]*\n(?:(?!```).)*?(?:>>>|\.\.\.)[^\n]*\n(?:(?!```).)*?^\s*```",
                    s,
                )
            )
        ),
    )
for n, outer, inner in [
    (160, "for row", "for col"),
    (162, "for i in", "i1[axis] = i"),
    (162, "for k", "try:"),
    (163, "except IndexError", "Ikp1 = N"),
]:

    def indent(s, a=outer, b=inner):
        lines = [
            re.sub(r"^\s*(?:>>>|\.\.\.)", "", l)
            for l in s.expandtabs().splitlines()
            if l.strip()
        ]
        return any(
            a in line
            and any(
                b.replace(" ", "") in t.replace(" ", "")
                and len(t) - len(t.lstrip()) > len(line) - len(line.lstrip())
                for t in lines[i + 1 : i + 4]
            )
            for i, line in enumerate(lines)
        )

    add(n, "code", "Indent " + inner, indent)


def norm(s):
    s = re.sub(
        r"\\(?:left|right|bigg?|Bigg?|mathrm|mathbf|mathbb|operatorname|text|cdot|mid(?=\s*\|)|[,;! ])",
        "",
        s,
    )
    return re.sub(
        r"[\s{}&~]",
        "",
        s.replace("\\top", "T")
        .replace("\\mid", "|")
        .replace("−", "-")
        .replace("\\vert", "|")
        .replace("\\dfrac", "\\frac"),
    )


def math(n, name, *parts):
    add(
        n,
        "math",
        name,
        lambda s: (
            "$" in s and all(norm(x) in norm(s).replace("]^T", "]T") for x in parts)
        ),
    )


math(10, "Linear hypothesis", r"h_\theta(x)=\theta_0+\theta_1x_1+\theta_2x_2")
math(12, "Partial derivative", r"\frac{\partial}{\partial\theta_j}J(\theta)")
math(12, "Residual gradient", r"(h_\theta(x)-y)x_j")
math(12, "Batch sum", r"\sum_{i=1}^n", r"x_j^{(i)}")
math(14, "Fitted coefficients", "89.60", "0.1392", "-8.738")
math(14, "Gradient update", r"\theta_j:=\theta_j+\alpha", r"y^{(i)}-h_\theta(x^{(i)})")
math(17, "Final gradient", r"X^TX\theta-X^T\vec{y}")
math(17, "Normal equations", r"X^TX\theta=X^T\vec{y}")
math(17, "Inverse solution", r"(X^TX)^{-1}X^T\vec{y}")
math(38, "Covariance identity", r"Cov(Z)=E[ZZ^T]-(E[Z])(E[Z])^T")
math(38, "Gaussian covariance", r"Cov(X)=\Sigma")
math(112, "Weight derivative", r"\frac{\partial J}{\partial W^{[k+1]}}")
math(112, "Transposed activation", r"a^{[k]T}")
math(112, "Logistic term", r"\exp(-z^{[r]})")
math(146, "Posterior integral", r"\int_\theta", r"p(y|x,\theta)p(\theta|S)d\theta")
math(146, "Expectation integral", r"\int_yyp(y|x,S)dy")
math(229, "Discount interval", r"\gamma\in[0,1)")
math(229, "Reward series", r"R(s_0)+\gamma R(s_1)+\gamma^2 R(s_2)")
math(256, "Observation equation", "y_t=Cs_t+v_t")
math(256, "Transition equation", "s_{t+1}=As_t+Ba_t+w_t")
for n in [10, 158]:
    add(
        n,
        "layout",
        "Structured table",
        lambda s: "<table" in s or bool(re.search(r"\|\s*:?-{2,}", s)),
    )
for n in [14, 38, 170]:
    add(n, "layout", "Embedded figure link", lambda s: "](fig" in s)
for n, name in [
    (50, "Other attributes"),
    (162, "Reduceat"),
    (17, "Probabilistic interpretation"),
    (112, "Vectorization over training examples"),
    (229, "Markov decision processes"),
]:
    add(
        n,
        "layout",
        "Heading · " + name,
        lambda s, h=name: bool(
            re.search(r"^#+ .*" + h, s, re.IGNORECASE | re.MULTILINE)
        ),
    )
assert [sum(x[1] == g for x in checks) for g in ["code", "math", "layout"]] == [
    30,
    20,
    10,
]
numbers = list(dict.fromkeys([162, 17] + [x[0] for x in checks]))
rows = []
for k, v in data.items():
    if set(v) != set(numbers):
        raise ValueError(f"{k} does not have the 20 reference pages")
    scores = {"code": 0, "math": 0, "layout": 0}
    for n, p in v.items():
        p["checks"] = []
    for n, g, name, test in checks:
        if n in v:
            passed = test(v[n]["md"])
            scores[g] += int(passed)
            v[n]["checks"].append(("✓ " if passed else "✗ ") + name)
    if v:
        print(
            k,
            len(v),
            scores,
            round(statistics.median(p["ms"] for p in v.values()) / 1000, 2),
            [n for n in v if v[n]["truncated"]],
        )
    rows.append(dict(engine=k, pages=list(v.values()), **scores))
rows.sort(
    key=lambda r: (
        -(r["code"] / 30 * 0.4 + r["math"] / 20 * 0.4 + r["layout"] / 10 * 0.2)
    )
)
print("Ranking:", ", ".join(r["engine"] for r in rows))
