"""Tests for `mineru_server.py` (run by `check.sh` with only the adapter's
core dependencies installed)."""

import mineru_server


def region(kind, content=None, box=(0.1, 0.2, 0.5, 0.3), **more):
    return {"type": kind, "bbox": list(box), "content": content, **more}


def test_regions_become_blocks_in_order():
    out = mineru_server.grounded(
        [
            region("header", "Page 1"),
            region("title", "One\nTwo"),
            region("equation", "\\[\nx^2 \\tag{1}\n\\]"),
            region("table", "<table><tr><td>1</td></tr></table>"),
            region("image"),
            region("image_caption", "Figure 1"),
            region("code", "def f():\n    return 1"),
            region("text", ""),
        ]
    )
    at = "(100,200,500,300)"
    assert out == [
        f"![title]{at} # One Two",
        f"![formula]{at} $$\nx^2 \\tag{{1}}\n$$",
        f"![table]{at} <table><tr><td>1</td></tr></table>",
        f"![image]{at}",
        f"![caption]{at} Figure 1",
        f"![code]{at} def f():\n    return 1",
    ]


def test_a_paragraph_goes_on_in_the_next_column():
    out = mineru_server.grounded(
        [
            region("text", "The first half"),
            region("image"),
            region("text", "and the second.", merge_prev=True),
            region("text", "Another."),
        ]
    )
    at = "(100,200,500,300)"
    assert out == [
        f"![text]{at} The first half and the second.",
        f"![image]{at}",
        f"![text]{at} Another.",
    ]
