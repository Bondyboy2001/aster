"""Tests for `paddle_server.py` (run by `check.sh` with only the adapter's
core dependencies installed)."""

from types import SimpleNamespace

import pytest

import paddle_server


def obj(label, bbox, content=""):
    return SimpleNamespace(label=label, bbox=bbox, content=content)


def test_grounded_maps_blocks_in_order_and_scales_boxes():
    blocks = [
        obj("doc_title", [100, 50, 900, 120], "Main Title\nLine Two"),
        obj("paragraph_title", [100, 150, 500, 190], "1. Intro"),
        obj("paragraph_title", [100, 200, 500, 240], "## Already Prefixed"),
        obj("text", [100, 250, 900, 350], "Some body text."),
        obj("display_formula", [150, 360, 850, 420], r"\[E = mc^2\]"),
        obj("formula", [150, 430, 850, 480], "a^2 + b^2 = c^2"),
        obj("display_formula", [150, 490, 850, 540], "$$x + y = z$$"),
        obj("inline_formula", [150, 550, 300, 570], "$x_i$"),
        obj("table", [100, 580, 900, 720], "<table><tr><td>1</td></tr></table>"),
        obj("figure_title", [100, 730, 600, 760], "Figure 1: Plot"),
        obj("footnote", [100, 770, 700, 800], "Note here"),
        obj("algorithm", [100, 810, 900, 890], "for x in xs:\n    pass"),
    ]
    out = paddle_server.grounded(blocks, 1000, 2000)
    assert out == [
        "![title](100,25,900,60) # Main Title Line Two",
        "![title](100,75,500,95) ## 1. Intro",
        "![title](100,100,500,120) ## Already Prefixed",
        "![text](100,125,900,175) Some body text.",
        "![formula](150,180,850,210) $$\nE = mc^2\n$$",
        "![formula](150,215,850,240) $$\na^2 + b^2 = c^2\n$$",
        "![formula](150,245,850,270) $$x + y = z$$",
        "![formula](150,275,300,285) $x_i$",
        "![table](100,290,900,360) <table><tr><td>1</td></tr></table>",
        "![caption](100,365,600,380) Figure 1: Plot",
        "![footnote](100,385,700,400) Note here",
        "![code](100,405,900,445) for x in xs:\n    pass",
    ]


def test_grounded_emits_pictures_drops_furniture_and_supports_dicts():
    blocks = [
        {"block_label": "header", "block_bbox": [0, 0, 1000, 40], "block_content": "Chapter 1"},
        {"block_label": "header_image", "block_bbox": [0, 0, 100, 40], "block_content": ""},
        {"block_label": "footer", "block_bbox": [0, 960, 1000, 1000], "block_content": "Page 2"},
        {"block_label": "footer_image", "block_bbox": [0, 960, 100, 1000], "block_content": ""},
        {"block_label": "number", "block_bbox": [480, 960, 520, 990], "block_content": "2"},
        {"block_label": "aside_text", "block_bbox": [10, 200, 40, 600], "block_content": "margin"},
        {"block_label": "image", "block_bbox": [-10, 100, 500, 400], "block_content": ""},
        {"block_label": "chart", "block_bbox": [520, 100, 1100, 400], "block_content": ""},
        {"block_label": "seal", "block_bbox": [700, 500, 900, 700], "block_content": ""},
        {"block_label": "text", "block_bbox": [100, 500, 600, 600], "block_content": "   "},
        {"block_label": "text", "block_bbox": [100, 620, 600, 700], "block_content": "Kept"},
    ]
    out = paddle_server.grounded(blocks, 1000, 1000)
    assert out == [
        "![image](0,100,500,400)",
        "![image](520,100,1000,400)",
        "![image](700,500,900,700)",
        "![text](100,620,600,700) Kept",
    ]


def test_grounded_rejects_invalid_page_dimensions():
    with pytest.raises(ValueError, match="invalid page size"):
        paddle_server.grounded([], 0, 1000)
