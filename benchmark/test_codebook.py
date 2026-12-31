import unittest

from codebook import grade

code = ["def f(x):", "    y = x + 1", "    return y"]
sample = {"text": "The function adds one.", "code": [code, ["tensor([1, 2])"]]}


def page(listing, fence="```"):
    return f"The function adds one.\n\n{fence}\n{listing}\n{fence}\n\n```\ntensor([1, 2])\n```"


class CodebookTests(unittest.TestCase):
    def test_exact_page(self):
        self.assertEqual(set(grade(sample, page("\n".join(code))).values()), {1})

    def test_margin_note_as_comment_is_not_an_error(self):
        listing = "def f(x):\n    y = x + 1  # Adds one\n    return y"
        self.assertEqual(set(grade(sample, page(listing)).values()), {1})

    def test_spaces_around_symbols_are_not_errors(self):
        listing = "def f(x) :\n    y= x+1\n    return y"
        self.assertEqual(set(grade(sample, page(listing)).values()), {1})

    def test_lost_indentation(self):
        got = grade(sample, page("def f(x):\ny = x + 1\nreturn y"))
        self.assertEqual((got["lines"], got["plain"], got["trees"]), (0.5, 1, 0))

    def test_lost_fence(self):
        got = grade(sample, page("\n".join(code), fence=""))
        self.assertEqual((got["lines"], got["plain"], got["trees"]), (0.25, 1, 0))

    def test_changed_name(self):
        got = grade(sample, page("\n".join(code).replace("return y", "return x")))
        self.assertEqual((got["lines"], got["trees"]), (0.75, 0))

    def test_empty_page(self):
        self.assertEqual(set(grade(sample, "").values()), {0})

    def test_output_is_not_a_listing(self):
        self.assertIsNone(grade({"text": "a", "code": [["[1, 2]"]]}, "")["trees"])


if __name__ == "__main__":
    unittest.main()
