import unittest

from evaluate import base, grade_all, json, split_formula


class GradeTests(unittest.TestCase):
    def test_full_source_round_trip(self):
        samples = json.loads((base / "source.json").read_text())
        readings = []
        for s in samples:
            p = {"md": s["reference"]}
            if s.get("figure"):
                p["boxes"] = [{"line": 0, "end": 100, "box": s["figure"]}]
            readings.append((s, p))
        for i, row in enumerate(grade_all(readings), 1):
            with self.subTest(page=i):
                self.assertEqual(row["issues"], [])
                for k, v in row["metrics"].items():
                    self.assertAlmostEqual(
                        v, 0 if k in ["wer", "cer", "extra", "missing"] else 1, msg=k
                    )

    def test_adversarial_pairs(self):
        cases = [
            (
                "Use $x_i$ here.\n\n$$y=1$$",
                "Use $x_j$ here.\n\n$$y=1$$",
                "Changed mathematical identifier",
            ),
            ("$$x^2+1$$", "$$x^3-1$$", "Changed sign, exponent or number"),
            ("$$x^2$$", "$$x^$$", "Invalid LaTeX"),
            (
                "```python\nif a:\n    b()\n```",
                "```python\nif a:\nb()\n```",
                "Syntax error",
            ),
            (
                "```rust\nfn main(){let x=5;}\n```",
                "```rust\nfn main(){let y=5;}\n```",
                "Identifier changed",
            ),
            (
                "| A | B |\n|---|---|\n| 2 | 3 |",
                "| A | B |\n|---|---|\n| 2 | 5 |",
                "Table cell mismatch",
            ),
            (
                "# Title\n\nOne line\n\nTwo lines",
                "# Title\n\nTwo lines\n\nOne line",
                "Reading order",
            ),
            ("Original text", "Original text and invented information", "Extra text"),
            ("![](fig1.png)", "Invented table", "Figure count"),
        ]
        for (_, _, issue), out in zip(
            cases, grade_all([({"reference": a}, {"md": b}) for a, b, _ in cases])
        ):
            self.assertIn(issue, out["issues"])

    def test_stacked_lines(self):
        lines = ["I= F(1)", "= 2"]
        for eq in (
            r"\begin{aligned}I&= F(1)\\&= 2\end{aligned}",
            r"\begin{array}{l}I= F(1)\\= 2\end{array}",
            r"\begin{array} { r l } I&= F(1)\\&= 2\end{array}",
        ):
            self.assertEqual(split_formula(eq), lines)
        for eq in (
            r"A=\left[\begin{array}{c}1\\2\end{array}\right]",
            r"\begin{array}{c c}1&2\\3&4\end{array}",
            r"\begin{array}{l}\begin{cases}1\\2\end{cases}\end{array}",
        ):
            self.assertEqual(len(split_formula(eq)), 1)

    def test_stacked_mistake(self):
        reference = r"$$\begin{aligned}I&=F(1)\\&=2\end{aligned}$$"
        right, wrong = (
            rf"$$\begin{{array}}{{l}}I=F(1)\\={n}\end{{array}}$$" for n in (2, 3)
        )
        good, bad = grade_all(
            [({"reference": reference}, {"md": md}) for md in (right, wrong)]
        )
        self.assertEqual(good["issues"], [])
        self.assertIn("Changed sign, exponent or number", bad["issues"])
