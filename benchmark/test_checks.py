import unittest

from checks import passes


def math(tex, md):
    return passes({"type": "math", "tex": tex}, md)


class Checks(unittest.TestCase):
    def test_the_same_formula_written_another_way(self):
        for tex, md in [
            (r"\mathbb{E}[S_n^2]\geq\frac12", r"$$\mathbb {E} \left[ S _ {n} ^ {2} \right] \geqslant \frac {1} {2} \tag {3}$$"),
            (r"a=b", "$$\\begin{aligned}x&=y\\\\a&=b.\\end{aligned}$$"),
            (r"\hat\phi=\operatorname*{argmax}_\phi[x]", r"$\hat{\boldsymbol{\phi}} = \underset{\phi}{\mathrm{argmax}} \left[ \mathbf{x} \right]$"),
            (r"x'_1", r"\(x_{1}^{\prime}\)"),
            (r"\|x\|\le1", r"$\lVert x\rVert\leq 1$"),
            (r"x_1,\ldots,x_n", r"$x_1, \cdots, x_n$"),
            (r"{a^{[k]}}^\top b", r"$a^{[k]^\top} b$"),
        ]:  # fmt: skip
            self.assertTrue(math(tex, md), (tex, md))

    def test_another_formula(self):
        for tex, md in [
            ("S_n^2", "$S_k^2$"),
            ("S_n^2", "$S_n$ and $2$"),
            (r"\mathcal{A}", "$A$"),
            (r"\bigsqcup_{n=1}^\infty M_n", r"$\bigcap_{n=1}^\infty M_n$"),
            (r"\frac{a}{b+c}", r"$\frac{a}{b}+c$"),
            ("a-b", "$a+b$"),
            ("a=b", "$a=b_2$"),
            (r"{a^{[k]}}^\top b", "$a^{[k]'} b$"),
            ("x_1^2", "$x_1^{2T}$"),
            (r"x_T^\top", r"$x_{T^\top}$"),
            ("a=b", r"$a=b\badcommand$"),
            ("a=b", "a=b"),
        ]:
            self.assertFalse(math(tex, md), (tex, md))

    def test_code_keeps_its_lines_and_indentation(self):
        code = "def f():\n    return 1  # one"
        self.assertTrue(passes({"type": "code", "code": code}, "```\nx = 0\n\ndef f():\n    return 1 # one\n```"))
        for md in ("```\ndef f():\nreturn 1 # one\n```", "```\ndef f(): return 1 # one\n```", code):
            self.assertFalse(passes({"type": "code", "code": code}, md), md)

    def test_code_set_out_another_way(self):
        code = "    f<A> = g(\n        x, 'a b'\n    )\n    h()"
        self.assertTrue(passes({"type": "code", "code": code}, "```\nf< A > = g(\n  x,'a b'\n  )\nh()\n```"))
        self.assertFalse(passes({"type": "code", "code": code}, "```\nf<A> = g(\n  x,'ab'\n)\nh()\n```"))
        self.assertFalse(passes({"type": "code", "code": code}, "```\nf<A> = g(\n  x, 'a b'\n)\n  h()\n```"))

    def test_marks_are_not_words(self):
        md = r"See (<https://a.b/c>), num\_tokens, _it_, `<T>::x_` `A[B]()`, a_b &lt;T&gt; and <b>it&#x27;s</b>."
        for text in ("(https://a.b/c)", "num_tokens, it,", "<T>::x_A[B]()", "a_b <T> and it's"):
            self.assertTrue(passes({"type": "text", "text": text}, md), text)

    def test_a_cell_in_its_row_and_column(self):
        check = {"type": "table", "cell": "22%", "row": "WebText2", "column": "Share"}
        self.assertTrue(passes(check, "| Name | Share |\n| --- | --- |\n| WebText2 | 22% |\n"))
        self.assertTrue(passes(check, "<table><tr><th>Name</th><th>Share</th></tr><tr><td>WebText2</td><td>22%</td></tr></table>"))
        self.assertTrue(passes({"type": "table", "cell": "<T>::x", "row": "a"}, "<table><tr><td>a</td><td>&lt;T&gt;::x</td></tr></table>"))
        self.assertFalse(passes(check, "| Name | Share |\n| --- | --- |\n| Books1 | 22% |\n"))
        self.assertFalse(passes(check, "| Name | Share | Size |\n| --- | --- | --- |\n| WebText2 | | 22% |\n"))

    def test_words_and_headings(self):
        md = "## 2.1 The *end*\n\nThis “page” is\nlong [here](#a).\n\n![](fig1.png)"
        for check in (
            {"type": "text", "text": 'This "page" is long here.'},
            {"type": "absent", "text": "Chapter 9"},
            {"type": "order", "first": "The end", "then": "long"},
            {"type": "heading", "text": "2.1 The end"},
            {"type": "figure"},
        ):
            self.assertTrue(passes(check, md), check)
        for check in (
            {"type": "text", "text": "This page was long"},
            {"type": "absent", "text": "The end"},
            {"type": "order", "first": "long", "then": "The end"},
            {"type": "heading", "text": "long here."},
            {"type": "figure", "count": 2},
        ):
            self.assertFalse(passes(check, md), check)
        self.assertFalse(passes({"type": "absent", "text": "Chapter 9"}, ""))


if __name__ == "__main__":
    unittest.main()
