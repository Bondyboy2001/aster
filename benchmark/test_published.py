import unittest

from published import edge, fenced, fragments, match, math_key, recall, same_tree


class PublishedTests(unittest.TestCase):
    def test_display_and_inline_stay_in_reading_order(self):
        md = r"$x$ then $$y$$ and \(z\) then \[q\]"
        self.assertEqual(list(fragments(md)), ["x", "y", "z", "q"])

    def test_sign_and_omissions(self):
        eq = r"\mathbf{x} + \sigma^2_j"
        self.assertEqual(match(eq, math_key(r"x + \sigma_j^2")), 1)
        self.assertLess(match(eq, math_key(r"x - \sigma_j^2")), 1)
        self.assertEqual(match(eq, ""), 0)

    def test_code_requires_fences_and_indentation(self):
        lines = ["def f():", "    return 1"]
        self.assertEqual(recall(lines, fenced("\n".join(lines))), 0)
        self.assertEqual(
            recall(lines, fenced("```python\ndef f():\nreturn 1\n```")), 0.5
        )

    def test_join_distinguishes_two_legal_else_placements(self):
        ref = [
            "def f(x):",
            "    if x:",
            "        if x > 1:",
            "            return 1",
            "        else:",
            "            return 2",
        ]
        left = "```\n" + "\n".join(ref[:4]) + "\n```"
        self.assertTrue(
            same_tree(ref, left, "```\n        else:\n            return  2\n```")
        )
        self.assertFalse(same_tree(ref, left, "```\n    else:\n        return 2\n```"))
        self.assertFalse(same_tree(ref, left, "```\nelse:\nreturn 2\n```"))

    def test_boundary_requires_nearby_words(self):
        s = "the next line closes the example"
        self.assertTrue(edge(s, s, False))
        self.assertFalse(edge(s, "extra " * 101 + s, False))
