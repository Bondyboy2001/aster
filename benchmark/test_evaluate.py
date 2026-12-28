import unittest

from evaluate import base, grade_all, json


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
