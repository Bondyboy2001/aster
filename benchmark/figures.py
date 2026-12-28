"""Reference bounds for the ink in a single plot, excluding its white canvas."""

import io

from PIL import Image


def bounds(document, page):
    info = page.get_image_info(xrefs=True)[0]
    pixels = Image.open(
        io.BytesIO(document.extract_image(info["xref"])["image"])
    ).convert("L")
    area = pixels.point(lambda v: 255 if v < 210 else 0).getbbox()
    x, y, right, bottom = info["bbox"]
    scale = (right - x) / pixels.width, (bottom - y) / pixels.height
    return [
        round(
            1000
            * ((x, y)[i % 2] + v * scale[i % 2])
            / (page.rect.width, page.rect.height)[i % 2]
        )
        for i, v in enumerate(area)
    ]
