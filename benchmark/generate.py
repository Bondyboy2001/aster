"""Build a source-aligned exercise book. No model output is used to make references."""

import json
import os
import re
import subprocess
import tempfile
from pathlib import Path

import matplotlib
import numpy as np
import pymupdf as fitz
import sympy as sp
from figures import bounds
from PIL import Image, ImageFilter

matplotlib.use("Agg")
from matplotlib import pyplot as plt

base = (
    Path(
        os.environ.get("ASTER_HOME", Path.home() / "Library/Application Support/aster")
    )
    / "benchmark/v2"
)
base.mkdir(parents=True, exist_ok=True)
if any(base.glob("*-[123].json")):
    raise SystemExit(
        "Existing trials reference this PDF. Use a new ASTER_HOME to generate another set."
    )
samples = []
tex = [
    r"""\documentclass[11pt]{article}
\usepackage[paperwidth=6.7in,paperheight=9in,margin=0.69in]{geometry}
\usepackage{amsmath,amssymb,graphicx,booktabs,multicol,parskip}
\usepackage[T1]{fontenc}
\pagestyle{empty}
\begin{document}"""
]


def plain(t):
    return re.sub(r"([_%&#])", r"\\\1", t)


def page(group, title, *parts, columns=False):
    n = len(samples) + 1
    blocks = ["# " + title]
    tex.append(r"\section*{" + plain(title) + "}")
    if columns:
        tex.append(r"\begin{multicols}{2}")
    for part in parts:
        if part.startswith("~~~"):
            lang, src = part[3:].split("\n", 1)
            tex.append("{\\small\\begin{verbatim}\n" + src + "\n\\end{verbatim}\n}")
            blocks.append("```" + lang + "\n" + src + "\n```")
        elif part.startswith("$$"):
            tex.append(r"\[" + part[2:] + r"\]")
            blocks.append(part + "$$")
        elif part.startswith("## "):
            tex.append(r"\subsection*{" + plain(part[3:]) + "}")
            blocks.append(part)
        elif part.startswith("|"):
            rows = [s.split("|") for s in part[1:].split("\n")]
            tex.append(
                r"\begin{center}\small\begin{tabular}{l"
                + "r" * (len(rows[0]) - 1)
                + r"}\toprule"
            )
            for i, row in enumerate(rows):
                tex.append(
                    " & ".join(map(plain, row)) + r"\\" + (r"\midrule" if not i else "")
                )
            tex.append(r"\bottomrule\end{tabular}\end{center}")
            rows.insert(1, ["---"] * len(rows[0]))
            blocks.append("\n".join("| " + " | ".join(r) + " |" for r in rows))
        elif part == "FIG":
            tex.append(
                r"\begin{center}\includegraphics[width=\linewidth]{plot"
                + str(n)
                + r".png}\end{center}"
            )
            blocks.append("![](fig1.png)")
        else:
            tex.append(plain(part) + "\n")
            blocks.append(part)
    if columns:
        tex.append(r"\end{multicols}")
    tex.append(r"\clearpage")
    samples.append(
        {
            "page": n,
            "category": group,
            "reference": "\n\n".join(blocks),
            "title": title,
            "origin": "Typeset source",
        }
    )


work = tempfile.TemporaryDirectory()
os.chdir(work.name)
tasks = [
    (
        "sum_squares",
        "Sum of squares",
        "square each value and add the results",
        "0",
        "x * x",
        "+",
    ),
    (
        "count_odd",
        "Odd integers",
        "count the entries whose remainder modulo two is nonzero",
        "0",
        "x % 2 != 0",
        "count",
    ),
    (
        "max_value",
        "Largest element",
        "find the largest value, using the first entry to initialise the bound",
        "first",
        "x > acc",
        "set",
    ),
    (
        "positive_sum",
        "Positive contributions",
        "accumulate the strictly positive entries",
        "0",
        "x > 0",
        "sum",
    ),
    (
        "min_value",
        "Smallest element",
        "keep the smallest value seen in the prefix",
        "first",
        "x < acc",
        "set",
    ),
    (
        "count_zero",
        "Zero frequency",
        "count the exact zeros in a sparse row",
        "0",
        "x == 0",
        "count",
    ),
    (
        "product",
        "Running product",
        "multiply all entries using the multiplicative identity",
        "1",
        "x",
        "*",
    ),
    (
        "even_sum",
        "Even terms",
        "add the even entries, including negative multiples of two",
        "0",
        "x % 2 == 0",
        "sum",
    ),
    (
        "nonzero",
        "Nonzero entries",
        "count the nonzero elements in a dense array",
        "0",
        "x != 0",
        "count",
    ),
    (
        "checksum",
        "Parity checksum",
        "combine the bits using exclusive or",
        "0",
        "x",
        "^",
    ),
]
for i, (name, title, goal, init, expr, op) in enumerate(tasks):
    for lang in ["python", "cpp", "rust"]:
        a = "xs[0]" if init == "first" else init
        step = {"count": "acc += 1", "sum": "acc += x", "set": "acc = x"}.get(
            op, f"acc {op}= {expr}"
        )
        cond = op in ["count", "sum", "set"]
        if lang == "python":
            inner = f"if {expr}:\n            {step}" if cond else step
            code = f"def {name}(xs: list[int]) -> int:\n    acc = {a}\n    for x in xs:\n        {inner}\n    return acc"
        else:
            inner = (
                "if (" + expr + ") {\n            " + step + ";\n        }"
                if cond
                else step + ";"
            )
            if lang == "cpp":
                code = f"#include <vector>\n\nint {name}(const std::vector<int>& xs) {{\n    int acc = {a};\n    for (int x : xs) {{\n        {inner}\n    }}\n    return acc;\n}}"
            else:
                code = f"fn {name}(xs: &[i32]) -> i32 {{\n    let mut acc = {a};\n    for &x in xs {{\n        {inner}\n    }}\n    acc\n}}"
        page(
            "Code",
            title + " in " + {"python": "Python", "cpp": "C++", "rust": "Rust"}[lang],
            "Given a nonempty sequence of signed integers, "
            + goal
            + ". Assume that each intermediate result fits in a signed 32-bit integer.",
            "## Implementation",
            "~~~" + lang + "\n" + code,
            "## Trace the loop",
            f"Start with the sequence ({i + 2}, 0, -3, 5, {2 * i + 1}). Record the accumulator after each pass. Which step changes the result if you reverse the input?",
            "Explain why the loop uses constant extra space. Describe the precondition you would need to remove if an empty sequence were allowed.",
        )
x = sp.symbols("x", real=True)


def lx(expr):
    return sp.latex(expr).replace(r"\log", r"\ln")


functions = [
    x**3 - 4 * x + 1,
    (x - 2) ** 4,
    x * sp.exp(x),
    sp.sin(x) ** 2,
    sp.cos(2 * x),
    sp.log(1 + x**2),
    x / (1 + x**2),
    sp.sqrt(1 + x**2),
    sp.exp(-(x**2)),
    x**2 * sp.sin(x),
]
for i, f in enumerate(functions):
    d = sp.diff(f, x)
    dd = sp.diff(d, x)
    b = (i % 3) + 1
    page(
        "Derivations",
        f"Local approximation at x = {b}",
        "Consider the following smooth function. Our aim is to approximate its graph near the specified point without evaluating the original expression repeatedly.",
        "$$f(x)=" + lx(f),
        "## Differentiating twice",
        r"$$\begin{aligned} f^{\prime}(x)&="
        + lx(d)
        + r"\\ f^{\prime\prime}(x)&="
        + lx(dd)
        + r"\end{aligned}",
        "Substitution gives the slope of the tangent. Retain the sign when evaluating this quantity.",
        r"$$f^{\prime}(" + str(b) + ")=" + lx(d.subs(x, b)),
        "## Quadratic model",
        r"$$f(a+h)=f(a)+hf^{\prime}(a)+\frac{h^2}{2}f^{\prime\prime}(a)+O(h^3)",
        "Set a equal to the point of expansion. Estimate the error made when the step size is halved and explain the role of curvature.",
    )
for i in range(10):
    a = i + 2
    b = (-1) ** i * (i + 1)
    c = 2 * i + 5
    p = a * x**2 + b * x + c
    page(
        "Derivations",
        f"Completing the square, example {i + 1}",
        "A strictly convex quadratic has one stationary point. We can obtain the same point by differentiation and by translation of the horizontal axis.",
        "$$q(x)=" + lx(p),
        "## Stationarity",
        r"$$\begin{aligned}q^{\prime}(x)&="
        + lx(sp.diff(p, x))
        + r"\\q^{\prime\prime}(x)&="
        + str(2 * a)
        + r"\end{aligned}",
        "The second derivative is positive on the entire real line. Solving the first equation for a zero gives",
        "$$x_*="
        + lx(-sp.Rational(b, 2 * a))
        + r",\qquad q(x_*)="
        + lx(c - sp.Rational(b * b, 4 * a)),
        "## Translation",
        r"$$q(x)-q(x_*)=" + str(a) + r"(x-x_*)^2\geq 0.",
        "Interpret the coefficient of the square as a measure of curvature. What happens to the minimizer when the constant term increases?",
    )
for i in range(10):
    n = i + 3
    page(
        "Derivations",
        f"Geometric sums of order {n}",
        "Write down the finite sum and multiply both sides by the common ratio. All but two terms will cancel on subtraction.",
        rf"$$S_{{{n}}}(r)=\sum_{{k=0}}^{{{n}}}r^k",
        "## Cancellation",
        rf"$$\begin{{aligned}}rS_{{{n}}}(r)&=\sum_{{k=1}}^{{{n + 1}}}r^k\\(1-r)S_{{{n}}}(r)&=1-r^{{{n + 1}}}\end{{aligned}}",
        "Division is valid whenever the common ratio differs from one.",
        rf"$$S_{{{n}}}(r)=\frac{{1-r^{{{n + 1}}}}}{{1-r}},\quad r\ne 1",
        "## A weighted sum",
        "Differentiate term by term before multiplying by the ratio.",
        rf"$$rS_{{{n}}}^{{\prime}}(r)=\sum_{{k=1}}^{{{n}}}k r^k",
        "Evaluate both expressions at one by taking limits. Compare with direct summation.",
    )
for i in range(10):
    A = sp.Matrix([[i + 1, 1, -1], [0, i + 2, 2], [0, 0, 1]])
    v = sp.Matrix([1, -2, i])
    mat = lambda m: sp.latex(m, mat_delim="", mat_str="bmatrix")
    page(
        "Matrices & integrals",
        f"Triangular system {i + 1}",
        "An upper triangular system can be solved by back substitution. Begin with the bottom row, then eliminate each known component.",
        "$$A=" + mat(A) + r",\qquad b=" + mat(A * v),
        "## Invertibility",
        r"$$\det(A)=\prod_{j=1}^{3}a_{jj}=" + str(A.det()),
        "No diagonal entry vanishes, so the solution exists and is unique.",
        "$$A^{-1}=" + mat(A.inv()),
        "## Verification",
        "$$x=A^{-1}b=" + mat(v),
        "Multiply each row of the original matrix by the solution vector to check the residual. Compare the cost of these checks with computing the inverse.",
    )
for i in range(10):
    f = [
        x**2 + 1,
        sp.sin(x),
        sp.cos(3 * x),
        sp.exp(x),
        x * sp.exp(x),
        x**3 - x,
        x**4,
        1 / (1 + x**2),
        x * sp.cos(x),
        sp.sin(x) ** 2,
    ][i]
    F = sp.integrate(f, x)
    page(
        "Matrices & integrals",
        f"Definite integration {i + 1}",
        "The fundamental theorem of calculus relates the signed area under a continuous curve to the change in an antiderivative.",
        "$$I=\\int_0^1 " + lx(f) + r"\,dx",
        "## Antiderivative",
        "$$F(x)=" + lx(F),
        "Check the sign and the constant factors by differentiating before applying the limits.",
        r"$$\begin{aligned} I&=F(1)-F(0)\\&="
        + lx(sp.simplify(F.subs(x, 1) - F.subs(x, 0)))
        + r"\end{aligned}",
        "## Midpoint approximation",
        r"$$M_n=\frac{1}{n}\sum_{k=1}^n f\left(\frac{2k-1}{2n}\right)",
        "Estimate the integral using four equally spaced panels. How does your estimate change if the number of panels doubles?",
    )
algorithms = [
    (
        "Binary search",
        "Locate a key in a sorted array.",
        "lo, hi := 0, length(A)\nwhile lo < hi do\n    m := floor((lo + hi) / 2)\n    if A[m] < key then\n        lo := m + 1\n    else\n        hi := m\nreturn lo",
    ),
    (
        "Insertion sort",
        "Move each new item through the sorted prefix.",
        "for i := 1 to n - 1 do\n    j := i\n    while j > 0 and A[j-1] > A[j] do\n        swap A[j-1], A[j]\n        j := j - 1\nreturn A",
    ),
    (
        "Greatest common divisor",
        "Find a common divisor by taking successive remainders.",
        "while b != 0 do\n    r := a mod b\n    a := b\n    b := r\nreturn abs(a)",
    ),
    (
        "Level traversal",
        "Visit the vertices reachable from a root in order of distance.",
        "Q := queue(root)\nseen := {root}\nwhile Q is not empty do\n    v := pop_front(Q)\n    for w in neighbours(v) do\n        if w not in seen then\n            add w to seen\n            push_back(Q, w)\nreturn seen",
    ),
    (
        "Merge",
        "Combine two sorted sequences.",
        "C := empty list\nwhile A and B are not empty do\n    if first(A) <= first(B) then\n        append pop_front(A) to C\n    else\n        append pop_front(B) to C\nreturn concatenate(C, A, B)",
    ),
    (
        "Fast powers",
        "Compute a power for a nonnegative integer exponent.",
        "result := 1\nwhile n > 0 do\n    if n mod 2 = 1 then\n        result := result * x\n    x := x * x\n    n := floor(n / 2)\nreturn result",
    ),
    (
        "Prefix totals",
        "Store the sum of every prefix in a new array.",
        "P[0] := 0\nfor i := 0 to n - 1 do\n    P[i+1] := P[i] + A[i]\nreturn P",
    ),
    (
        "Polynomial evaluation",
        "Evaluate a polynomial from its coefficients using nested multiplication.",
        "value := 0\nfor k := n down to 0 do\n    value := value * x + a[k]\nreturn value",
    ),
    (
        "Matrix product",
        "Form the product of two square matrices of equal size.",
        "for i := 1 to n do\n    for j := 1 to n do\n        C[i,j] := 0\n        for k := 1 to n do\n            C[i,j] := C[i,j] + A[i,k] * B[k,j]\nreturn C",
    ),
    (
        "Reverse an array",
        "Reverse a finite sequence in place.",
        "i := 0\nj := length(A) - 1\nwhile i < j do\n    swap A[i], A[j]\n    i := i + 1\n    j := j - 1\nreturn A",
    ),
    (
        "Running mean",
        "Update a sample mean as observations arrive.",
        "m := 0\nn := 0\nfor x in stream do\n    n := n + 1\n    m := m + (x - m) / n\nreturn m",
    ),
    (
        "Selection sort",
        "Place a minimum element at the start of each remaining suffix.",
        "for i := 0 to n - 2 do\n    k := i\n    for j := i + 1 to n - 1 do\n        if A[j] < A[k] then\n            k := j\n    swap A[i], A[k]\nreturn A",
    ),
    (
        "Cycle detection",
        "Determine whether a linked structure contains a cycle.",
        "slow, fast := head, head\nwhile fast and fast.next do\n    slow := slow.next\n    fast := fast.next.next\n    if slow = fast then\n        return true\nreturn false",
    ),
    (
        "Newton iteration",
        "Approximate a positive square root from a positive initial guess.",
        "for i := 1 to limit do\n    y := (x + a / x) / 2\n    if abs(y - x) < tolerance then\n        return y\n    x := y\nreturn x",
    ),
    (
        "Maximum subarray",
        "Find the maximum sum of any nonempty contiguous segment.",
        "best := A[0]\ns := best\nfor i := 1 to n - 1 do\n    s := max(A[i], s + A[i])\n    best := max(best, s)\nreturn best",
    ),
]
for i, (title, intro, src) in enumerate(algorithms):
    page(
        "Pseudocode",
        title,
        intro
        + " The assignment operator distinguishes an update from an equality test. Read each indented group as the body of its enclosing statement.",
        "## Algorithm " + str(i + 1),
        "~~~text\n" + src,
        "## Correctness",
        "State a property that holds at the start of each iteration. Verify it before the first iteration and show that the update preserves it.",
        "## Exercise",
        "Construct the smallest valid input and trace every assignment. Give a separate argument for termination and bound the number of operations in terms of the input size.",
    )


def table(headers, rows):
    return (
        "|" + "|".join(headers) + "\n" + "\n".join("|".join(map(str, r)) for r in rows)
    )


for i in range(15):
    j = i % 5
    count = 6 + i % 4
    rows = []
    rng = np.random.default_rng(94 + i)
    for k in range(count):
        a, b = rng.normal(0, 3, 2)
        u = k + i + 2
        rows.append(
            [
                [f"R{u:02}", f"{a:+.3f}", f"{b:+.3f}", f"{a - b:+.3f}"],
                [u, 2**u, f"{2 ** (-u):.3e}", f"{u / 2**u:.5f}"],
                [f"Site {u}", u * 23, u * 11, u * 12, f"{100 * 11 / 23:.1f}%"],
                [
                    u,
                    f"{a:.2f}",
                    f"{abs(b):.2f}",
                    f"({a - abs(b):.1f}, {a + abs(b):.1f})",
                ],
                [u, u * u, u**3, f"{np.sqrt(u):.4f}", f"{np.log(u):.4f}"],
            ][j]
        )
    headers = [
        ["Row", "Before", "After", "Difference"],
        ["n", "Power", "Reciprocal", "Ratio"],
        ["Group", "Sample", "Pass", "Fail", "Share"],
        ["Trial", "Mean", "Radius", "Interval"],
        ["n", "Square", "Cube", "Root", "Log"],
    ][j]
    page(
        "Tables",
        [
            "Paired measurements",
            "Binary scaling",
            "Outcome counts",
            "Interval estimates",
            "Function values",
        ][j]
        + f", series {i // 5 + 1}",
        "The entries below are a worked numerical example. Preserve the precision of the original calculations until the final step. Rounding earlier can change the last reported digit.",
        "## Numerical results",
        table(headers, rows),
        "## Interpretation",
        "Read the first and last rows together. Which column changes most in absolute terms? Check your conclusion by computing the difference directly.",
        "Explain how negative signs, decimal places and powers of ten affect the comparison. Choose one row and reconstruct it from the definitions.",
    )
for i, (title, intro, src) in enumerate(algorithms):
    n = len(samples) + 1
    fig, ax = plt.subplots(figsize=(5.8, 3.45), layout="tight")
    u = np.linspace(-3, 3, 100)
    k = 1 + i // 5
    if i % 5 == 0:
        ax.plot(u, np.sin(k * u), label="sine")
        ax.plot(u, np.cos(k * u), "--", label="cosine")
        ax.legend()
    if i % 5 == 1:
        ax.bar(list("ABCDE"), [3 * k, 7, 2 * k, 5, k + 2], color="0.4")
    if i % 5 == 2:
        ax.scatter(u, u * k + np.random.default_rng(i).normal(size=100), s=12)
    if i % 5 == 3:
        ax.imshow(
            np.outer(np.sin(k * u), np.cos(u)), cmap="viridis", extent=(-3, 3, -3, 3)
        )
        fig.colorbar(ax.images[0], ax=ax)
    if i % 5 == 4:
        ax.set_axis_off()
        for m in range(5):
            x0 = 0.16 + 0.32 * (m % 3)
            y = 0.76 - 0.5 * (m // 3)
            ax.text(
                x0,
                y,
                ["Input", "Transform", "Output", "Buffer", "Check"][m],
                ha="center",
                bbox={"boxstyle": "round,pad=.6", "fc": "white"},
            )
        for a, b in [
            ((0.22, 0.77), (0.38, 0.77)),
            ((0.58, 0.77), (0.72, 0.77)),
            ((0.16, 0.69), (0.16, 0.37)),
            ((0.24, 0.27), (0.4, 0.27)),
            ((0.49, 0.36), (0.49, 0.69)),
        ]:
            ax.annotate("", b, a, arrowprops={"arrowstyle": "->"})
        ax.text(0.76, 0.28, f"Pass {k}")
    else:
        ax.set_xlabel("Input")
        ax.set_ylabel("Response")
        ax.grid(alpha=0.18)
    fig.savefig(f"plot{n}.png", dpi=160)
    plt.close(fig)
    t = [
        "Periodic signals",
        "Grouped frequencies",
        "Linear association",
        "Spatial variation",
        "Processing stages",
    ][i % 5]
    page(
        "Figures",
        t + f", panel {k}",
        "Read the diagram as a single object. The positions of the labels and the boundaries of the drawing are part of the information presented here.",
        "FIG",
        f"Figure {i + 1}. {t} for the reference configuration.",
        "## Reading the figure",
        [
            "Locate the first crossing of the two curves to the right of zero.",
            "Order the categories by height. Which bars have equal values?",
            "Estimate the slope from the centre of the cloud.",
            "Locate a minimum and a maximum using the colour scale.",
            "Trace the path through the buffer before returning to the main branch.",
        ][i % 5],
        "Describe one conclusion supported by the drawing and one quantity that would require access to the underlying observations.",
    )
for i, (title, intro, src) in enumerate(algorithms):
    page(
        "Mixed layout",
        title + " revisited",
        intro
        + " This exercise separates work done during initialisation from work repeated in a loop.",
        "## A cost model",
        "Let the fixed cost be the time required to set up the data structure. Each subsequent operation has a cost that can depend on its input. The total is",
        r"$$T(n)=c_0+\sum_{j=1}^{n}c_j.",
        "If each operation has constant cost, this expression is linear in the number of operations. A nested loop may require a different choice of index.",
        "## Measurements",
        "The following illustrative counts assume a fixed initial cost and a constant increment per operation.",
        table(["Steps", "Cost"], [[k, 2 + i + k * (i + 1)] for k in [1, 4, 8, 16]]),
        "## Analysis",
        "Recover the initial cost from the first two observations and test the proposed rule against the remaining rows. Explain why a short trace alone cannot establish an asymptotic bound.",
        "Identify the quantity being counted in your implementation. Compare it with the number of memory accesses and explain any discrepancy.",
        columns=True,
    )
for i, (title, intro, src) in enumerate(algorithms[:10]):
    page(
        "Degraded scans",
        f"Exercise {i + 1}. " + title,
        intro
        + " Write down the successive states of the variables and verify that the final value agrees with a direct calculation.",
        "## Procedure",
        "~~~text\n" + src,
        "## Counting operations",
        r"$$C(n)=\sum_{k=1}^{n}\left(2k+1\right)=n^2+2n.",
        "Use this expression as a comparison bound. Does it describe the cost of every input? Give an example that helps distinguish a typical case from an extreme one.",
    )
tex.append(r"\end{document}")
Path("book.tex").write_text("\n".join(tex))
proc = subprocess.run(
    [
        "pdflatex",
        "-no-shell-escape",
        "-interaction=nonstopmode",
        "-halt-on-error",
        "book.tex",
    ],
    check=False,
    stdout=subprocess.PIPE,
)
if proc.returncode:
    raise RuntimeError(proc.stdout[-700:])
print([l for l in proc.stdout.decode(errors="ignore").splitlines() if "Overfull" in l])
doc = fitz.open("book.pdf")
assert len(doc) == len(samples) == 150, len(doc)
output = fitz.open()
for i, s in enumerate(samples):
    p = doc[i]
    if i < 140:
        output.insert_pdf(doc, from_page=i, to_page=i)
        if s["category"] == "Figures":
            s["figure"] = bounds(doc, p)
    else:
        pix = p.get_pixmap(dpi=95 + i % 4 * 14, colorspace=fitz.csGRAY)
        img = (
            Image.frombytes("L", (pix.width, pix.height), pix.samples)
            .rotate(
                (-1) ** i * (0.4 + i % 3 * 0.55),
                fillcolor=255,
                resample=Image.Resampling.BILINEAR,
            )
            .filter(ImageFilter.GaussianBlur(0.35 + i % 3 * 0.12))
        )
        noise = np.random.default_rng(i).normal(0, 7 + i % 5 * 2, img.size[::-1])
        Image.fromarray(
            np.clip(np.array(img) * 0.83 + 22 + noise, 0, 255).astype("uint8")
        ).save("scan.jpg", quality=48 + i % 4 * 8)
        output.new_page(width=p.rect.width, height=p.rect.height).insert_image(
            p.rect, filename="scan.jpg"
        )
output.save(base / "source.pdf", garbage=4, deflate=True, no_new_id=True)
(base / "source.json").write_text(json.dumps(samples, indent=2))
